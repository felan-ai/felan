use super::{Router, install};
use crate::{context_ui::plain, registry::Entry};
use felan_extension::{
    ExtensionContext, Registration, Result,
    ui::{ContextUi, Dialog, DialogAnswer, PresentationChange, RequestOptions, UiStatusSeverity},
};
use felan_models::CancellationToken;
use felan_models_llama::{
    Catalog, DEFAULT_HUGGING_FACE_URL, Gate, HuggingFaceClient, LlamaClient, Progress,
    find_hugging_face_token, format_bytes,
};
use felan_store::Ownership;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(15);

pub(super) async fn run(
    ctx: &ExtensionContext,
    router: &Router,
    owner: Arc<dyn Ownership>,
    registration: &Registration,
    signal: &CancellationToken,
    entry: Option<&Entry>,
) -> Result<()> {
    let Some(ui) = ctx.ui.as_deref() else {
        return Ok(());
    };
    if !ctx.has_ui {
        return ui.present(PresentationChange::Notify(
            UiStatusSeverity::Warning,
            "/llama requires an interactive client",
        ));
    }
    let view = Presentation { ui, signal, entry };
    let result = tokio::select! {
        biased;
        _ = signal.cancelled() => return Ok(()),
        result = start(router, owner, registration, &view) => result,
    };
    if !signal.is_cancelled() {
        view.ui.present(PresentationChange::Status("llama", None))?;
    }
    result
}

async fn start(
    router: &Router,
    owner: Arc<dyn Ownership>,
    registration: &Registration,
    view: &Presentation<'_>,
) -> Result<()> {
    let Some(auth) = router.auth().await? else {
        return view.notify(
            UiStatusSeverity::Warning,
            "Configure llama.cpp with /login llama.cpp",
        );
    };
    let client = LlamaClient::new(
        router.http()?,
        &auth.env["LLAMA_BASE_URL"],
        auth.request.api_key.clone(),
    )
    .map_err(|error| error.to_string())?;
    let mut address = Url::parse(client.server_url()).map_err(|_| "Invalid URL".to_owned())?;
    let decoded = |value: &str| {
        url::form_urlencoded::parse(value.replace('+', "%2B").as_bytes())
            .next()
            .map_or_else(String::new, |(value, _)| value.into_owned())
    };
    let secrets = [
        auth.request.api_key.unwrap_or_default(),
        decoded(address.username()),
        decoded(address.password().unwrap_or_default()),
    ];
    let _ = address.set_username("");
    let _ = address.set_password(None);
    let server = address.as_str().trim_end_matches('/');
    Management {
        client,
        server,
        secrets: secrets
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect(),
        router,
        owner,
        registration,
        view,
    }
    .run()
    .await
}

struct Management<'a> {
    client: LlamaClient<'a>,
    server: &'a str,
    secrets: Vec<String>,
    router: &'a Router,
    owner: Arc<dyn Ownership>,
    registration: &'a Registration,
    view: &'a Presentation<'a>,
}

impl Management<'_> {
    fn safe_message(&self, error: &str) -> String {
        let mut text = error.replace(self.client.server_url(), self.server);
        for secret in &self.secrets {
            text = text.replace(secret, "[redacted]");
        }
        text
    }

    async fn list(&self, signal: &CancellationToken) -> Result<Vec<Value>> {
        self.client
            .list(false, signal)
            .await
            .map_err(|error| error.to_string())
    }

    async fn sync(&self, catalog: Option<Vec<Value>>) -> Result<Vec<Value>> {
        let token = self.view.signal.child_token();
        let _cancel = token.clone().drop_guard();
        tokio::time::timeout(TIMEOUT, async {
            let catalog = match catalog {
                Some(catalog) => catalog,
                None => self.list(&token).await?,
            };
            let initial = Catalog::from_list(&catalog, self.client.server_url(), false)
                .map_err(|e| e.to_string())?;
            install(self.registration, self.router, initial)?;
            // Pi Models passes resolved request auth to the online refresh hook.
            let credential =
                self.router.auth().await?.map(
                    |auth| json!({"type":"api_key", "key":auth.request.api_key, "env":auth.env}),
                );
            super::super::models::discovery::refresh_llama(
                &self.router.agent_dir,
                &self.owner,
                self.router.http()?,
                credential.as_ref(),
                &token,
                |catalog| install(self.registration, self.router, catalog),
            )
            .await?;
            Ok(catalog)
        })
        .await
        .map_err(|_| "Model catalog refresh timed out.".to_owned())?
    }

    async fn read(&self) -> Result<Option<Vec<Value>>> {
        loop {
            match self.sync(None).await {
                Ok(catalog) => return Ok(Some(catalog)),
                Err(error) => {
                    let detail = if connectivity_error(&error) {
                        "Could not connect to the server.".into()
                    } else {
                        self.safe_message(&error)
                    };
                    if self
                        .view
                        .select(
                            &format!("{}\n{detail}", self.server),
                            vec!["Retry".into(), "Close".into()],
                        )
                        .await?
                        != Some(0)
                    {
                        return Ok(None);
                    }
                }
            }
        }
    }

    async fn run(mut self) -> Result<()> {
        let mut catalog = self.read().await?;
        while let Some(current) = catalog {
            let options = current
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let id = string(row, "id");
                    let state = status(row);
                    let label = format!("{}: {id} · {state}", index + 1);
                    match row["meta"]["n_ctx"].as_f64().filter(|value| *value != 0.0) {
                        Some(value) => {
                            format!("{label} · {} context", felan_json::to_string(&json!(value)))
                        }
                        None => label,
                    }
                })
                .chain(["Download model".into(), "Close".into()])
                .collect();
            let Some(choice) = self
                .view
                .select(&format!("llama.cpp · {}", self.server), options)
                .await?
            else {
                return Ok(());
            };
            let failure = if choice == current.len() {
                self.download().await
            } else if let Some(model) = current.get(choice) {
                if loaded(model) {
                    self.unload(string(model, "id")).await
                } else if status(model) == "unloaded" {
                    self.load(&current, string(model, "id")).await
                } else {
                    self.view.notify(
                        UiStatusSeverity::Warning,
                        &format!("{} is {}", string(model, "id"), status(model)),
                    )
                }
            } else {
                return Ok(());
            };
            catalog = self.read().await?;
            if let Err(failure) = failure
                && !connectivity_error(&failure)
            {
                self.view
                    .notify(UiStatusSeverity::Error, &self.safe_message(&failure))?;
            }
        }
        Ok(())
    }

    async fn unload(&self, model: &str) -> Result<()> {
        if self
            .view
            .confirm("Unload model?", model, self.view.signal)
            .await?
        {
            self.client
                .unload_and_wait(model, self.view.signal)
                .await
                .map_err(|error| error.to_string())?;
            self.sync(None).await?;
            self.view
                .notify(UiStatusSeverity::Info, &format!("Unloaded {model}"))?;
        }
        Ok(())
    }

    async fn load(&self, catalog: &[Value], target: &str) -> Result<()> {
        let previous: Vec<_> = catalog
            .iter()
            .filter(|row| loaded(row) && row["id"] != target)
            .map(|row| string(row, "id"))
            .collect();
        let replace = if previous.is_empty() {
            false
        } else {
            let n = previous.len();
            let suffix = if n == 1 { " is" } else { "s are" };
            match self
                .view
                .select(
                    &format!("{n} model{suffix} loaded"),
                    vec![
                        "Unload all and load".into(),
                        "Keep loaded and load".into(),
                        "Cancel".into(),
                    ],
                )
                .await?
            {
                Some(0) => true,
                Some(1) => false,
                _ => return Ok(()),
            }
        };
        let operation = async {
            if replace {
                for model in &previous {
                    self.client
                        .unload_and_wait(model, self.view.signal)
                        .await
                        .map_err(|error| error.to_string())?;
                }
            }
            let result = self
                .view
                .progress(
                    "Loading model",
                    target,
                    "Stop loading?",
                    &self.client,
                    false,
                )
                .await?;
            if result.is_none() {
                return Ok(false);
            }
            let refreshed = self.sync(None).await?;
            let action = if refreshed
                .iter()
                .any(|row| row["id"] == target && status(row) == "loaded")
            {
                "Loaded"
            } else {
                "Load started for"
            };
            self.view
                .notify(UiStatusSeverity::Info, &format!("{action} {target}"))?;
            Ok(true)
        }
        .await;
        if replace && !matches!(operation, Ok(true)) {
            let restore = self.restore(&previous).await;
            if let Err(error) = restore {
                if operation.is_ok() {
                    return Err(error);
                }
                self.view.notify(
                    UiStatusSeverity::Warning,
                    &format!(
                        "Could not restore previously loaded models: {}",
                        self.safe_message(&error)
                    ),
                )?;
            }
        }
        operation.map(|_| ())
    }

    async fn restore(&self, previous: &[&str]) -> Result<()> {
        self.view
            .notify(UiStatusSeverity::Info, "Restoring previously loaded models")?;
        for model in previous {
            self.client
                .load_and_wait(model, |_| {}, self.view.signal)
                .await
                .map_err(|error| error.to_string())?;
        }
        self.sync(None).await?;
        Ok(())
    }

    async fn download(&mut self) -> Result<()> {
        let env = super::super::models::environment();
        let token = find_hugging_face_token(
            |key| env.get(key).map(String::as_str),
            &self.router.home_dir,
        )
        .await;
        self.secrets.extend(token.iter().cloned());
        let hf = HuggingFaceClient::new(self.router.http()?, token, DEFAULT_HUGGING_FACE_URL);
        let Some(model) = self.view.download_model(&hf).await? else {
            return Ok(());
        };
        if let Some(catalog) = self
            .view
            .progress(
                "Downloading model",
                &model,
                "Stop download?",
                &self.client,
                true,
            )
            .await?
        {
            self.sync(Some(catalog)).await?;
            self.view
                .notify(UiStatusSeverity::Info, &format!("Downloaded {model}"))?;
        }
        Ok(())
    }
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}
fn status(row: &Value) -> &str {
    string(&row["status"], "value")
}
fn loaded(row: &Value) -> bool {
    matches!(status(row), "loaded" | "sleeping")
}
fn connectivity_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    ["fetch failed", "timeout", "network"]
        .iter()
        .any(|term| error.contains(term))
}
fn label(value: &str) -> String {
    plain(value).chars().take(700).collect()
}

struct Presentation<'a> {
    ui: &'a dyn ContextUi,
    signal: &'a CancellationToken,
    entry: Option<&'a Entry>,
}

impl Presentation<'_> {
    fn notify(&self, level: UiStatusSeverity, text: &str) -> Result<()> {
        self.ui.present(PresentationChange::Notify(level, text))
    }

    fn status(&self, title: &str, detail: &str) -> Result<()> {
        self.ui.present(PresentationChange::Status(
            "llama",
            Some(&label(&format!("{title}: {detail}"))),
        ))
    }

    async fn dialog(
        &self,
        dialog: Dialog,
        signal: &CancellationToken,
    ) -> Result<Option<DialogAnswer>> {
        if let Some(entry) = self.entry {
            entry.flush().await.map_err(|error| error.message)?;
        }
        self.ui
            .dialog(
                dialog,
                RequestOptions {
                    signal: Some(signal.clone()),
                    ..Default::default()
                },
            )
            .await
    }

    async fn select(&self, title: &str, options: Vec<String>) -> Result<Option<usize>> {
        let choices = options
            .into_iter()
            .enumerate()
            .map(|(index, value)| format!("{}. {}", index + 1, label(&value)))
            .collect();
        self.select_with(title, choices, self.signal).await
    }

    async fn select_with(
        &self,
        title: &str,
        choices: Vec<String>,
        signal: &CancellationToken,
    ) -> Result<Option<usize>> {
        if choices.is_empty() {
            return Ok(None);
        }
        let result = self
            .dialog(
                Dialog::Select {
                    title: label(title),
                    choices: choices.clone(),
                },
                signal,
            )
            .await?;
        Ok(match result {
            Some(DialogAnswer::Choice(answer)) => {
                choices.iter().position(|choice| *choice == answer)
            }
            _ => None,
        })
    }

    async fn confirm(
        &self,
        title: &str,
        message: &str,
        signal: &CancellationToken,
    ) -> Result<bool> {
        Ok(matches!(
            self.dialog(
                Dialog::Confirm {
                    title: label(title),
                    message: label(message)
                },
                signal
            )
            .await?,
            Some(DialogAnswer::Confirmed(true))
        ))
    }

    async fn download_model(&self, hf: &HuggingFaceClient<'_>) -> Result<Option<String>> {
        let (repository, mut quantization) = loop {
            let Some(DialogAnswer::Text(query)) = self
                .dialog(
                    Dialog::Input {
                        title: "Search Hugging Face".into(),
                        placeholder: Some("Model name or owner/repository[:quant]".into()),
                    },
                    self.signal,
                )
                .await?
            else {
                return Ok(None);
            };
            let query = query.trim();
            if query.is_empty() {
                return Ok(None);
            }
            if query.encode_utf16().count() > 1024 {
                self.notify(UiStatusSeverity::Warning, "Model search is too long.")?;
                continue;
            }
            self.status("Searching Hugging Face", query)?;
            let results = hf
                .search(query, self.signal)
                .await
                .map_err(|error| error.to_string())?;
            let direct = query.contains('/');
            let choices = results
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    format!(
                        "{}: {} · {} downloads",
                        index + 1,
                        row.id,
                        felan_json::to_string(&json!(row.downloads))
                    )
                })
                .chain(direct.then(|| format!("Use {query}")))
                .chain(["Search again".into()])
                .collect();
            let Some(choice) = self.select("Hugging Face models", choices).await? else {
                return Ok(None);
            };
            if choice == results.len() + usize::from(direct) {
                continue;
            }
            let id = results.get(choice).map_or(query, |row| row.id.as_str());
            let quantization_split = id
                .find('/')
                .and_then(|slash| id[slash + 1..].find(':').map(|colon| slash + 1 + colon));
            break quantization_split.map_or_else(
                || (id.to_owned(), None),
                |index| (id[..index].into(), Some(id[index + 1..].into())),
            );
        };
        self.status("Loading model details", &repository)?;
        let details = hf
            .details(&repository, self.signal)
            .await
            .map_err(|error| error.to_string())?;
        if details.gated != Gate::Public {
            let approval = if details.gated == Gate::Manual {
                "Manual approval is required"
            } else {
                "Accept the access terms"
            };
            let title = format!(
                "Hugging Face access required\n{}\n{approval} at:\nhttps://huggingface.co/{}\nThe llama.cpp server needs HF_TOKEN with access.",
                details.id, details.id
            );
            if self
                .select(&title, vec!["Continue".into(), "Back".into()])
                .await?
                != Some(0)
            {
                return Ok(None);
            }
        }
        if quantization.as_deref().is_none_or(str::is_empty) && !details.quantizations.is_empty() {
            let choices = details
                .quantizations
                .iter()
                .map(|entry| {
                    let mut label = entry.name.clone();
                    if let Some(size) = entry.size {
                        label.push_str(&format!(" · {}", format_bytes(size)));
                    }
                    if entry.name == "Q4_K_M" {
                        label.push_str(" · recommended");
                    }
                    label
                })
                .collect();
            let Some(choice) = self
                .select(&format!("Select quantization\n{}", details.id), choices)
                .await?
            else {
                return Ok(None);
            };
            quantization = details
                .quantizations
                .get(choice)
                .map(|entry| entry.name.clone());
        }
        let model = match quantization.filter(|value| !value.is_empty()) {
            Some(quantization) => format!("{}:{quantization}", details.id),
            None => details.id,
        };
        Ok(Some(model))
    }

    async fn progress(
        &self,
        title: &str,
        model: &str,
        stop: &str,
        client: &LlamaClient<'_>,
        download: bool,
    ) -> Result<Option<Vec<Value>>> {
        let signal = self.signal.child_token();
        let _cancel = signal.clone().drop_guard();
        self.status(title, model)?;
        let progress = Mutex::new("Starting…".to_owned());
        let update = |value: Progress| {
            let percent = value.ratio.map_or_else(String::new, |ratio| {
                format!(" · {:.0}%", (ratio * 100.0).round())
            });
            let _ = self.status(title, &format!("{model} · {}{percent}", value.message));
            *progress.lock().unwrap() = value.message;
        };
        let mut work = std::pin::pin!(async {
            if download {
                client.download_and_wait(model, update, &signal).await
            } else {
                client
                    .load_and_wait(model, update, &signal)
                    .await
                    .map(|_| Vec::new())
            }
        });
        let outcome = loop {
            let message = progress.lock().unwrap().clone();
            let dialog_title = format!("{title}\n{model}\n{message}");
            let dialog = signal.child_token();
            let mut answer =
                std::pin::pin!(self.select_with(&dialog_title, vec!["Stop".into()], &dialog));
            let selected = tokio::select! {
                biased;
                result = &mut work => { dialog.cancel(); let _ = answer.await; break result.map(Some).map_err(|error| error.to_string()); }
                choice = &mut answer => choice?,
            };
            if selected.is_none() {
                signal.cancel();
                break work.await.map(Some).map_err(|error| error.to_string());
            }
            let dialog = signal.child_token();
            let mut answer = std::pin::pin!(self.confirm(stop, model, &dialog));
            let confirmed = tokio::select! {
                biased;
                result = &mut work => { dialog.cancel(); let _ = answer.await; break result.map(Some).map_err(|error| error.to_string()); }
                choice = &mut answer => choice?,
            };
            if confirmed {
                let cancel = async {
                    let result = client.unload(model, self.signal).await;
                    signal.cancel();
                    result
                };
                let (cancelled, _) = tokio::join!(cancel, work);
                break cancelled.map(|_| None).map_err(|error| error.to_string());
            }
        };
        self.ui.present(PresentationChange::Status("llama", None))?;
        outcome
    }
}

#[cfg(test)]
mod tests;
