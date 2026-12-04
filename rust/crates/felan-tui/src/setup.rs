use std::{cell::Cell, collections::HashSet, rc::Rc, time::Duration};

use felan_client::Error;
use felan_protocol::{Operation, SetupJob, SetupJobKind, SetupJobState, SetupPrompt};
use felan_tui_dialogs::{
    dialogs::DialogOptions,
    setup_ui::{DependencyInstallOption, LoginOptions, ProviderOptions, TerminalSetupUi},
};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_util::sync::CancellationToken;

use crate::{
    browser::open_in_browser,
    controller::{Result, TuiSessionController, rows, string},
    interactions::{LocalDialogs, choice},
};

pub struct TerminalSetup {
    controller: Rc<TuiSessionController>,
    dialogs: LocalDialogs,
    ui: TerminalSetupUi,
    busy: Cell<bool>,
    signal: CancellationToken,
}

enum SetupAction {
    Answer(String),
    Link(usize),
}

enum SetupEvent {
    Action(Result<Option<SetupAction>>),
    Updated(Result<SetupJob>),
    TimedOut,
}

fn prompt_id(prompt: &SetupPrompt) -> &str {
    match prompt {
        SetupPrompt::Input(prompt) => &prompt.id,
        SetupPrompt::Select(prompt) => &prompt.id,
    }
}

impl TerminalSetup {
    pub fn new(controller: Rc<TuiSessionController>, dialogs: LocalDialogs) -> Self {
        let ui = TerminalSetupUi::new(
            dialogs.theme.clone(),
            dialogs.keys.clone(),
            Box::new(|| true),
        );
        Self {
            controller,
            dialogs,
            ui,
            busy: Cell::new(false),
            signal: CancellationToken::new(),
        }
    }

    pub fn busy(&self) -> bool {
        self.busy.get()
    }
    pub fn dispose(&self) {
        self.signal.cancel();
    }

    pub async fn run(&self, action: &str, provider: &str, automatic: bool) -> Result<bool> {
        if self.busy.replace(true) {
            return Ok(false);
        }
        let result = self.flow(action, provider, automatic).await;
        self.busy.set(false);
        result
    }

    async fn flow(&self, action: &str, provider: &str, automatic: bool) -> Result<bool> {
        if !self
            .controller
            .client
            .capabilities()
            .is_some_and(|hello| hello.operations.iter().any(|op| op == "host.setup.catalog"))
        {
            return Ok(false);
        }
        let reply = self
            .controller
            .request(Operation::HostSetupCatalog, json!({}), None)
            .await?;
        let catalog = &reply["result"];
        let (params, label) = match action {
            "logout" => {
                let credentials = rows(&catalog["credentials"]);
                if credentials.is_empty() {
                    self.controller.set_notice("No stored credentials to remove. /logout only removes credentials saved by /login; environment variables and models.json config are unchanged.");
                    return Ok(false);
                }
                let show_types = credentials
                    .iter()
                    .any(|row| row["type"] != credentials[0]["type"]);
                let mut options = credentials
                    .iter()
                    .map(|row| {
                        let label = format!(
                            "{}{} ✓ configured",
                            string(&row["label"]),
                            if show_types {
                                format!(" [{}]", provider_type(row))
                            } else {
                                String::new()
                            }
                        );
                        choice(string(&row["id"]), &label, None)
                    })
                    .collect::<Vec<_>>();
                options.sort_by_key(|row| row.label.to_lowercase());
                let Some(id) = self
                    .dialogs
                    .run(&self.signal, |dialogs, tui, done| {
                        self.ui.providers(
                            dialogs,
                            tui,
                            ProviderOptions {
                                title: "Select provider to logout:",
                                choices: &options,
                                initial_search: "",
                                aborted: false,
                            },
                            done,
                        )
                    })
                    .await?
                else {
                    return Ok(false);
                };
                (json!({"kind":"logout","provider":id}), String::new())
            }
            "dependencies" => {
                let deps = rows(&catalog["dependencies"])
                    .iter()
                    .filter(|dep| !automatic || dep["needsSetup"] == true)
                    .collect::<Vec<_>>();
                if deps.is_empty() {
                    if !automatic {
                        self.controller
                            .set_notice("No optional dependencies require configuration.");
                    }
                    return Ok(false);
                }
                if automatic && !self.ui.is_idle(&self.dialogs.tui.borrow()) {
                    return Ok(false);
                }
                let options = deps.iter().map(|dep| {
                    let operation = dependency_action(dep);
                    let action = dependency_label(dep);
                    let label = format!("{action}: {}", dependency_name(dep));
                    let name = string(&dep["label"]);
                    let description = match operation {
                        "install" => string(&dep["description"]).into(),
                        "disable" => format!("Disable {name}; installed software is kept."),
                        "enable" => format!("Enable the installed {name} extension."),
                        _ => format!("No changes are available for {name}."),
                    };
                    let reason = dep["reason"].as_str().map_or_else(String::new,|reason|format!(" {reason}"));
                    DependencyInstallOption { id:string(&dep["id"]).into(), label, description:format!("{description}{reason} Checked: {action}. Unchecked: leave unchanged."), checked:automatic && matches!(operation,"install"|"enable") }
                }).collect::<Vec<_>>();
                let Some(selected) = self
                    .dialogs
                    .run(&self.signal, |dialogs, tui, done| {
                        self.ui.checklist(dialogs, tui, options, false, done)
                    })
                    .await?
                else {
                    return Ok(false);
                };
                let chosen = |dep: &Value| selected.iter().any(|id| dep["id"] == *id);
                let summary = deps
                    .iter()
                    .map(|dep| {
                        format!(
                            "{}: {}",
                            if chosen(dep) {
                                dependency_label(dep)
                            } else {
                                "unchanged"
                            },
                            dependency_name(dep)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if !self
                    .dialogs
                    .confirm(
                        "Apply extension changes?",
                        &summary,
                        DialogOptions::default(),
                        &self.signal,
                    )
                    .await?
                {
                    return Ok(false);
                }
                let choices: Vec<_> = deps.iter().map(|dep| json!({"id":dep["id"],"action":if chosen(dep) { dependency_action(dep) } else { "skip" }})).collect();
                (
                    json!({"kind":"dependencies","choices":choices}),
                    String::new(),
                )
            }
            "login" => {
                let Some((provider, method, label)) = self.choose_login(catalog, provider).await?
                else {
                    return Ok(false);
                };
                (
                    json!({"kind":"login","provider":provider,"method":method}),
                    label,
                )
            }
            _ => return Ok(false),
        };
        let reply = self
            .controller
            .perform(Operation::HostSetupStart, params, None)
            .await?;
        let job = serde_json::from_value(reply["result"].clone())?;
        self.monitor(job, &label).await
    }

    async fn monitor(&self, mut job: SetupJob, label: &str) -> Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(10 * 60);
        let mut opened = HashSet::new();
        let mut answered = None::<String>;
        while !self.signal.is_cancelled() {
            match job.state {
                SetupJobState::Completed | SetupJobState::Cancelled | SetupJobState::Failed => {
                    let message = match job.kind {
                        SetupJobKind::Login => format!(
                            "{} {label}. {}",
                            match job.state {
                                SetupJobState::Completed => "Logged in to",
                                SetupJobState::Cancelled => "Login cancelled for",
                                _ => "Failed to login to",
                            },
                            job.message
                        ),
                        SetupJobKind::Dependencies => {
                            format!("Dependency setup {}.\n{}", job.state.as_str(), job.message)
                        }
                        SetupJobKind::Logout => job.message,
                    };
                    self.controller.set_notice(message);
                    return Ok(job.state == SetupJobState::Completed);
                }
                _ => (),
            }
            for link in job.links.as_deref().unwrap_or_default() {
                if job.kind == SetupJobKind::Login
                    && link.auto_open.is_some()
                    && opened.insert(link.url.clone())
                {
                    let _ = open_in_browser(&link.url).await;
                }
            }

            let prompt = job
                .prompt
                .as_ref()
                .filter(|prompt| Some(prompt_id(prompt)) != answered.as_deref());
            let event = {
                let signal = self.signal.child_token();
                let view = self.present_job(&job, prompt, label, &signal);
                tokio::pin!(view);
                tokio::select! {
                    action = &mut view => SetupEvent::Action(action),
                    update = self.read_job_change(&job) => {
                        signal.cancel();
                        let _ = view.await;
                        SetupEvent::Updated(update)
                    }
                    () = sleep_until(deadline) => {
                        signal.cancel();
                        let _ = view.await;
                        SetupEvent::TimedOut
                    }
                }
            };
            if self.signal.is_cancelled() {
                return Ok(false);
            }
            let action = match event {
                SetupEvent::Action(action) => action?,
                SetupEvent::Updated(update) => {
                    job = update?;
                    continue;
                }
                SetupEvent::TimedOut => {
                    self.cancel_job(&job).await;
                    self.controller.set_notice("Setup cancelled or timed out.");
                    return Ok(false);
                }
            };
            match action {
                None => {
                    self.controller.set_notice("Setup cancellation requested.");
                    self.cancel_job(&job).await;
                    return Ok(false);
                }
                Some(SetupAction::Link(index)) => {
                    self.controller
                        .request(
                            Operation::HostSetupOpenLink,
                            json!({"jobId":job.id,"index":index}),
                            None,
                        )
                        .await?;
                }
                Some(SetupAction::Answer(text)) => {
                    let Some(prompt) = prompt else { continue };
                    if text.len() > 64 * 1024 {
                        self.controller
                            .set_notice("Setup response is too long. Enter at most 64 KiB.");
                        continue;
                    }
                    let id = prompt_id(prompt);
                    self.controller
                        .request(
                            Operation::HostSetupAnswer,
                            json!({"jobId":job.id,"promptId":id,"text":text}),
                            None,
                        )
                        .await?;
                    answered = Some(id.into());
                }
            }
        }
        Ok(false)
    }

    async fn read_job_change(&self, job: &SetupJob) -> Result<SetupJob> {
        // The daemon exposes job changes through reads, not notifications.
        loop {
            sleep(Duration::from_millis(500)).await;
            let response = self
                .controller
                .request(Operation::HostSetupRead, json!({"jobId":job.id}), None)
                .await?;
            let updated: SetupJob = serde_json::from_value(response["result"].clone())?;
            if updated.id != job.id || updated.kind != job.kind {
                return Err(Error::new("invalid_request", "Setup job identity changed."));
            }
            if updated.state != job.state
                || updated.prompt != job.prompt
                || updated.links != job.links
                || (job.prompt.is_none() && updated.message != job.message)
            {
                return Ok(updated);
            }
        }
    }

    async fn cancel_job(&self, job: &SetupJob) {
        if !matches!(
            tokio::time::timeout(
                Duration::from_millis(1500),
                self.controller
                    .request(Operation::HostSetupCancel, json!({"jobId":job.id}), None,)
            )
            .await,
            Ok(Ok(_))
        ) {
            self.controller.set_notice("Setup cancellation could not be confirmed. The daemon will also cancel it when this client disconnects.");
        }
    }

    async fn present_job(
        &self,
        job: &SetupJob,
        prompt: Option<&SetupPrompt>,
        label: &str,
        signal: &CancellationToken,
    ) -> Result<Option<SetupAction>> {
        if job.kind == SetupJobKind::Login {
            let mut shown = job.clone();
            if prompt.is_none() {
                shown.prompt = None;
            }
            let value = self
                .dialogs
                .run(signal, |dialogs, tui, done| {
                    self.ui.login(
                        dialogs,
                        tui,
                        LoginOptions {
                            job: &shown,
                            provider: label,
                            aborted: false,
                        },
                        done,
                    )
                })
                .await?;
            return Ok(prompt.and(value).map(SetupAction::Answer));
        }
        if job.state == SetupJobState::Waiting
            && let Some(prompt) = prompt
        {
            let value = match prompt {
                SetupPrompt::Input(prompt) => {
                    self.dialogs
                        .input(
                            &prompt.message,
                            "",
                            DialogOptions {
                                secret: prompt.secret,
                                placeholder: prompt.placeholder.clone(),
                                ..Default::default()
                            },
                            signal,
                        )
                        .await?
                }
                SetupPrompt::Select(prompt) => {
                    let choices = prompt
                        .choices
                        .iter()
                        .map(|row| choice(&row.id, &row.label, row.description.as_deref()))
                        .collect::<Vec<_>>();
                    self.dialogs
                        .select(&prompt.message, &choices, DialogOptions::default(), signal)
                        .await?
                }
            };
            return Ok(value.map(SetupAction::Answer));
        }
        let can_open = self.controller.client.capabilities().is_some_and(|hello| {
            hello
                .operations
                .iter()
                .any(|op| op == "host.setup.open_link")
        });
        let mut shown = job.clone();
        if !can_open {
            shown.links = None;
        }
        let progress = self
            .dialogs
            .run(signal, |dialogs, tui, done| {
                self.ui
                    .progress(dialogs, tui, &shown, false, done)
                    .map(|view| view.id)
            })
            .await?;
        if progress.is_none() {
            return Ok(None);
        }
        let choices = shown
            .links
            .as_deref()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(index, link)| choice(&index.to_string(), &link.label, Some(&link.url)))
            .collect::<Vec<_>>();
        let index = self
            .dialogs
            .select(
                "Open a setup link through the daemon",
                &choices,
                DialogOptions::default(),
                signal,
            )
            .await?;
        Ok(index
            .and_then(|index| index.parse::<usize>().ok())
            .map(SetupAction::Link))
    }

    async fn choose_login(
        &self,
        catalog: &Value,
        requested: &str,
    ) -> Result<Option<(String, String, String)>> {
        let providers = rows(&catalog["providers"]);
        let requested = requested.trim();
        let mut options = Vec::new();
        for provider in providers {
            for method in rows(&provider["methods"]) {
                let value = format!("{}:{}", string(&provider["id"]), string(method));
                let label = string(&provider["label"]);
                options.push((value, provider, string(method), label));
            }
        }
        options.sort_by_key(|(_, _, _, label)| label.to_lowercase());
        let exact: Vec<_> = options
            .iter()
            .filter(|(_, provider, _, label)| {
                !requested.is_empty()
                    && [string(&provider["id"]), *label]
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(requested))
            })
            .collect();
        let selection = |(_, provider, method, label): &(String, &Value, &str, &str)| {
            (
                string(&provider["id"]).into(),
                (*method).into(),
                (*label).into(),
            )
        };
        if let [only] = exact.as_slice() {
            return Ok(Some(selection(only)));
        }
        let specific = exact
            .first()
            .filter(|option| exact.iter().all(|other| other.1["id"] == option.1["id"]));
        let radius = options
            .iter()
            .find(|(_, provider, kind, _)| provider["id"] == "radius" && *kind == "oauth");
        let search = !requested.is_empty() && specific.is_none();
        while !self.signal.is_cancelled() {
            let mut method = None;
            if !search {
                let mut choices = Vec::new();
                if specific.is_none() || exact.iter().any(|option| option.2 == "oauth") {
                    let label = specific
                        .and_then(|option| option.1["oauthLabel"].as_str())
                        .unwrap_or("Sign in with an account");
                    choices.push(choice("oauth", label, None));
                }
                if specific.is_none() || exact.iter().any(|option| option.2 == "api_key") {
                    choices.push(choice("api_key", "Sign in with an API key", None));
                }
                if specific.is_none()
                    && let Some((_, provider, kind, label)) = radius
                {
                    choices.push(choice(
                        "radius",
                        &format!("Sign in with {label}{}", provider_status(provider, kind)),
                        None,
                    ));
                }
                let title = specific.map_or_else(
                    || "Select authentication method:".into(),
                    |option| format!("Select authentication method for {}:", option.3),
                );
                method = self
                    .dialogs
                    .select(&title, &choices, DialogOptions::default(), &self.signal)
                    .await?;
                let Some(kind) = method.as_deref() else {
                    return Ok(None);
                };
                if kind == "radius" {
                    return Ok(radius.map(selection));
                }
                if specific.is_some() {
                    return Ok(exact
                        .iter()
                        .find(|option| option.2 == kind)
                        .map(|option| selection(option)));
                }
            }
            let options: Vec<_> = options
                .iter()
                .filter(|option| method.as_deref().is_none_or(|kind| option.2 == kind))
                .collect();
            if options.is_empty() {
                self.controller.set_notice(match method.as_deref() {
                    Some("oauth") => "No account providers available.",
                    Some("api_key") => "No API key providers available.",
                    _ => "No login providers available.",
                });
                return Ok(None);
            }
            let show_types = options.iter().any(|option| option.2 != options[0].2);
            let choices: Vec<_> = options
                .iter()
                .map(|(value, provider, kind, label)| {
                    let desc = format!(
                        "{} {kind} {}",
                        string(&provider["id"]),
                        string(&provider["apiKeyName"])
                    );
                    let kind_label = if show_types {
                        format!(" [{}]", auth_type(kind, provider["subscription"] == true))
                    } else {
                        String::new()
                    };
                    choice(
                        value,
                        &format!("{label}{kind_label}{}", provider_status(provider, kind)),
                        Some(&desc),
                    )
                })
                .collect();
            let selected = self
                .dialogs
                .run(&self.signal, |dialogs, tui, done| {
                    self.ui.providers(
                        dialogs,
                        tui,
                        ProviderOptions {
                            title: "Select provider to configure:",
                            choices: &choices,
                            initial_search: if search { requested } else { "" },
                            aborted: false,
                        },
                        done,
                    )
                })
                .await?;
            if let Some(selected) = selected {
                return Ok(options
                    .into_iter()
                    .find(|option| option.0 == selected)
                    .map(selection));
            }
            if search {
                return Ok(None);
            }
        }
        Ok(None)
    }
}

fn provider_type(row: &Value) -> &str {
    auth_type(string(&row["type"]), row["subscription"] == true)
}

fn auth_type(kind: &str, subscription: bool) -> &str {
    if kind == "api_key" {
        "API key"
    } else if subscription {
        "subscription"
    } else {
        "account"
    }
}

fn provider_status(provider: &Value, kind: &str) -> String {
    let status = &provider["status"];
    if status.is_null() {
        return " • not configured".into();
    }
    if status["type"] != kind {
        return format!(
            " • {} configured",
            auth_type(string(&status["type"]), provider["subscription"] == true)
        );
    }
    let source = string(&status["source"]);
    if matches!(source, "" | "OAuth" | "stored credential") {
        " ✓ configured".into()
    } else if source.split(", ").all(|name| {
        let mut bytes = name.bytes();
        bytes.next().is_some_and(|c| c.is_ascii_uppercase())
            && bytes.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
    }) {
        format!(" ✓ env: {source}")
    } else {
        format!(" ✓ {source}")
    }
}
fn dependency_action(dep: &Value) -> &str {
    if dep["available"] == false && dep["installable"] == true {
        "install"
    } else if dep["available"] == true && dep["enabled"] == false {
        "enable"
    } else if dep["enabled"] == true {
        "disable"
    } else {
        "skip"
    }
}
fn dependency_label(dep: &Value) -> &str {
    if dependency_action(dep) == "install" && dep["version"].is_string() {
        "update"
    } else {
        dependency_action(dep)
    }
}
fn dependency_name(dep: &Value) -> String {
    format!(
        "{}{}",
        string(&dep["label"]),
        dep["version"]
            .as_str()
            .map_or_else(String::new, |version| format!(" ({version})"))
    )
}
