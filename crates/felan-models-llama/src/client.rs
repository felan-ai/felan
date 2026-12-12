use crate::http::js_number_string;
use crate::http::{self, Error, Result, Transport};
use felan_models::CancellationToken;
use futures::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use std::{sync::Mutex, time::Duration};
use tokio::time::Instant;
use url::form_urlencoded;

pub fn normalize_llama_server_url(value: &str) -> Result<String> {
    http::normalize_url(value)
}

pub fn llama_inference_url(value: &str) -> Result<String> {
    Ok(format!("{}/v1", normalize_llama_server_url(value)?))
}

pub struct LlamaClient<'a> {
    transport: &'a dyn Transport,
    server_url: String,
    api_key: Option<String>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Props {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models_autoload: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_template_caps: Option<ChatTemplateCaps>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct ChatTemplateCaps {
    pub reasoning_effort_levels: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Progress {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Progress {
    fn new(message: &'static str) -> Self {
        Self {
            message: message.into(),
            ratio: None,
            detail: None,
        }
    }
}

impl<'a> LlamaClient<'a> {
    pub fn new(
        transport: &'a dyn Transport,
        server_url: &str,
        api_key: Option<String>,
    ) -> Result<Self> {
        Ok(Self {
            transport,
            server_url: normalize_llama_server_url(server_url)?,
            api_key,
        })
    }

    pub fn server_url(&self) -> &str {
        &self.server_url
    }

    async fn fetch(
        &self,
        path: &str,
        body: Option<String>,
        signal: &CancellationToken,
        deadline: Option<Instant>,
    ) -> Result<http::Response> {
        let request = http::wire_request(&self.server_url, path, self.api_key.as_deref(), body)
            .map_err(|error| Error::message(error.message))?;
        http::within(signal, deadline, self.transport.fetch(request))
            .await?
            .map_err(|error| {
                Error::message(format!(
                    "Could not reach llama.cpp server at {}: {}",
                    self.server_url,
                    error.cause.as_deref().unwrap_or(&error.error.message)
                ))
            })
    }

    async fn request(
        &self,
        path: &str,
        body: Option<String>,
        signal: &CancellationToken,
    ) -> Result<Option<Value>> {
        let deadline = Instant::now() + http::TIMEOUT;
        let response = self.fetch(path, body, signal, Some(deadline)).await?;
        let payload = http::json_body(response.body, signal, deadline).await;
        if !http::ok(response.status) {
            return Err(Error::message(error_message(payload.as_ref(), || {
                format!("llama.cpp returned HTTP {}", response.status)
            })));
        }
        Ok(payload)
    }

    pub async fn list(&self, reload: bool, signal: &CancellationToken) -> Result<Vec<Value>> {
        let payload = self
            .request(
                if reload {
                    "/models?reload=1"
                } else {
                    "/models"
                },
                None,
                signal,
            )
            .await?;
        let Some(Value::Array(data)) =
            payload.and_then(|mut value| value.get_mut("data").map(Value::take))
        else {
            return Err(Error::message(
                "llama.cpp returned an invalid model catalog",
            ));
        };
        if data
            .iter()
            .any(|entry| !entry["id"].is_string() || !entry["status"]["value"].is_string())
        {
            return Err(Error::message(
                "Server is not running in llama.cpp router mode",
            ));
        }
        Ok(data)
    }

    pub async fn props(&self, model: Option<&str>, signal: &CancellationToken) -> Result<Props> {
        let path = model.filter(|model| !model.is_empty()).map(|model| {
            let query = form_urlencoded::Serializer::new(String::new())
                .append_pair("model", model)
                .append_pair("autoload", "false")
                .finish();
            format!("/props?{query}")
        });
        let payload = self
            .request(path.as_deref().unwrap_or("/props"), None, signal)
            .await?
            .unwrap_or(Value::Null);
        Ok(Props {
            models_autoload: payload["models_autoload"].as_bool(),
            chat_template: payload["chat_template"].as_str().map(str::to_owned),
            chat_template_caps: payload["chat_template_caps"]["reasoning_effort_levels"]
                .as_array()
                .map(|levels| ChatTemplateCaps {
                    reasoning_effort_levels: levels
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                }),
        })
    }

    async fn post(&self, path: &str, model: &str, signal: &CancellationToken) -> Result<()> {
        let body = felan_json::to_string(&json!({"model": model}));
        self.request(path, Some(body), signal).await.map(|_| ())
    }

    pub async fn load(&self, model: &str, signal: &CancellationToken) -> Result<()> {
        self.post("/models/load", model, signal).await
    }

    pub async fn unload(&self, model: &str, signal: &CancellationToken) -> Result<()> {
        self.post("/models/unload", model, signal).await
    }

    pub async fn download(&self, model: &str, signal: &CancellationToken) -> Result<()> {
        self.post("/models", model, signal).await
    }

    pub async fn watch(
        &self,
        mut on_event: impl FnMut(Value) + Send,
        signal: &CancellationToken,
    ) -> Result<()> {
        let mut response = self.fetch("/models/sse", None, signal, None).await?;
        let body = response.body.take().filter(|_| http::ok(response.status));
        let Some(mut body) = body else {
            return Err(Error::message(format!(
                "llama.cpp SSE returned HTTP {}",
                response.status
            )));
        };
        let mut decoder = crate::sse::Decoder::default();
        while let Some(chunk) = http::within(signal, None, body.next()).await? {
            decoder.push(&chunk?, &mut on_event);
        }
        Ok(())
    }

    pub async fn unload_and_wait(&self, model: &str, signal: &CancellationToken) -> Result<()> {
        self.unload(model, signal).await?;
        loop {
            let catalog = self.list(false, signal).await?;
            if catalog
                .iter()
                .find(|entry| entry["id"] == model)
                .is_none_or(|entry| entry["status"]["value"] == "unloaded")
            {
                return Ok(());
            }
            poll_after(100, signal).await?;
        }
    }

    pub async fn load_and_wait(
        &self,
        model: &str,
        on_progress: impl Fn(Progress) + Sync,
        signal: &CancellationToken,
    ) -> Result<Value> {
        let state = Mutex::new((false, false));
        let watch = self.watch(
            |event| {
                if event["model"] != model
                    || !matches!(
                        event["event"].as_str(),
                        Some("model_status" | "status_change")
                    )
                {
                    return;
                }
                let data = &event["data"];
                if let Ok(mut state) = state.lock() {
                    state.0 |= data["status"] == "loaded";
                    state.1 |= data["status"] == "unloaded";
                }
                if let Some(progress) = load_progress(data) {
                    on_progress(progress);
                }
            },
            signal,
        );
        let load = async {
            self.load(model, signal).await?;
            on_progress(Progress::new("Loading model"));
            loop {
                let entry = self
                    .list(false, signal)
                    .await?
                    .into_iter()
                    .find(|entry| entry["id"] == model);
                let (event_loaded, event_error) =
                    state.lock().map(|state| *state).unwrap_or_default();
                let status = entry.as_ref().and_then(|entry| entry.get("status"));
                if status.is_some_and(|status| status["value"] == "loaded") {
                    return Ok(entry.unwrap_or_default());
                }
                if event_loaded && entry.is_none() {
                    return Ok(json!({"id": model, "status": {"value": "loaded"}}));
                }
                if event_error || status.is_some_and(|status| truthy(&status["failed"])) {
                    return Err(Error::message(
                        status
                            .and_then(|status| status.get("exit_code"))
                            .map_or_else(
                                || "Model failed to load".into(),
                                |code| format!("Model exited with code {}", js_string(code)),
                            ),
                    ));
                }
                poll_after(250, signal).await?;
            }
        };
        tokio::pin!(load);
        tokio::select! { biased; _ = watch => load.await, result = &mut load => result }
    }

    pub async fn download_and_wait(
        &self,
        model: &str,
        on_progress: impl Fn(Progress) + Sync,
        signal: &CancellationToken,
    ) -> Result<Vec<Value>> {
        let state = Mutex::new(DownloadState::default());
        let watch = self.watch(
            |event| {
                if event["model"] != model {
                    return;
                }
                let data = &event["data"];
                if let Ok(mut state) = state.lock() {
                    match event["event"].as_str() {
                        Some("download_finished") => state.finished = true,
                        Some("download_failed") => {
                            state.failure =
                                Some(error_message(Some(data), || "Download failed".into()))
                        }
                        Some("download_progress") => {
                            state.downloading = true;
                            drop(state);
                            if let Some(progress) = download_progress(data) {
                                on_progress(progress);
                            }
                        }
                        _ => {}
                    }
                }
            },
            signal,
        );
        let download = async {
            self.download(model, signal).await?;
            on_progress(Progress::new("Downloading model"));
            let mut saw_downloading = false;
            let mut saw_poll = false;
            loop {
                if signal.is_cancelled() {
                    return Err(Error::new("AbortError", "This operation was aborted"));
                }
                if let Some(failure) = state.lock().ok().and_then(|state| state.failure.clone()) {
                    return Err(Error::message(failure));
                }
                let catalog = self.list(false, signal).await?;
                let entry = catalog.iter().find(|entry| entry["id"] == model);
                if let Some(entry) = entry.filter(|entry| entry["status"]["value"] == "downloading")
                {
                    saw_downloading = true;
                    if let Some(progress) = download_progress(&entry["status"]["progress"]) {
                        on_progress(progress);
                    }
                } else if state.lock().is_ok_and(|state| {
                    state.finished
                        || entry.is_some() && (state.downloading || saw_downloading || saw_poll)
                }) {
                    return self.list(true, signal).await;
                }
                saw_poll = true;
                poll_after(500, signal).await?;
            }
        };
        tokio::pin!(download);
        tokio::select! { biased; _ = watch => download.await, result = &mut download => result }
    }
}

#[derive(Default)]
struct DownloadState {
    finished: bool,
    downloading: bool,
    failure: Option<String>,
}

async fn poll_after(ms: u64, signal: &CancellationToken) -> Result<()> {
    // The catalog remains authoritative on routers that lose or do not send SSE events.
    http::within(signal, None, tokio::time::sleep(Duration::from_millis(ms))).await
}

fn load_progress(data: &Value) -> Option<Progress> {
    let progress = data
        .get("progress")
        .filter(|p| p.is_object() || p.is_array())?;
    let stage = progress["current"]
        .as_str()
        .or_else(|| progress["stage"].as_str())
        .filter(|s| !s.is_empty());
    let mut ratio = progress["value"]
        .as_f64()
        .map(|value| value.clamp(0.0, 1.0));
    if let Some(stage) = stage
        && let Some(items) = progress["stages"].as_array()
    {
        let mut stages = items.iter().filter_map(Value::as_str);
        let count = stages.clone().count();
        if let Some(index) = stages.position(|item| item == stage) {
            ratio = Some((index as f64 + ratio.unwrap_or(0.0)) / count as f64);
        }
    }
    Some(Progress {
        message: stage.map_or_else(
            || "Loading model".into(),
            |s| format!("Loading {}", s.replace('_', " ")),
        ),
        ratio,
        detail: None,
    })
}

fn download_progress(data: &Value) -> Option<Progress> {
    let files = data
        .get("progress")
        .filter(|p| p.is_object() || p.is_array())
        .unwrap_or(data);
    let values = files.as_array().into_iter().flatten().chain(
        files
            .as_object()
            .into_iter()
            .flat_map(serde_json::Map::values),
    );
    let (done, total) = values
        .filter_map(|v| Some((v["done"].as_f64()?, v["total"].as_f64()?)))
        .fold((0.0, 0.0), |(done, total), (d, t)| (done + d, total + t));
    if total <= 0.0 {
        return None;
    }
    Some(Progress {
        message: "Downloading model".into(),
        ratio: Some(done / total),
        detail: Some(format!("{} / {}", format_bytes(done), format_bytes(total))),
    })
}

pub fn format_bytes(bytes: f64) -> String {
    if bytes < 1024.0 {
        return format!("{} B", js_number_string(bytes));
    }
    let mut value = bytes / 1024.0;
    let mut unit = "KiB";
    for next in ["MiB", "GiB", "TiB"] {
        if value >= 1024.0 {
            value /= 1024.0;
            unit = next;
        } else {
            break;
        }
    }
    let decimals = if value >= 10.0 { 1 } else { 2 };
    if !value.is_finite() || value >= 1e21 {
        return format!("{} {unit}", js_number_string(value));
    }
    let scale = 10_u128.pow(decimals);
    // Round the exact binary value. Scaling in f64 first can create a tie that toFixed never sees.
    let bits = value.to_bits();
    let significand = u128::from((bits & ((1 << 52) - 1)) | (1 << 52));
    let exponent = ((bits >> 52) as i32 & 2047) - 1075;
    let scaled = significand * scale;
    let rounded = if exponent >= 0 {
        scaled << exponent
    } else {
        (scaled + (1 << (-exponent - 1))) >> -exponent
    };
    format!(
        "{}.{:0width$} {unit}",
        rounded / scale,
        rounded % scale,
        width = decimals as usize
    )
}

fn error_message(payload: Option<&Value>, fallback: impl FnOnce() -> String) -> String {
    payload
        .and_then(|p| p["error"]["message"].as_str())
        .filter(|s| !s.is_empty())
        .map_or_else(fallback, str::to_owned)
}

pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|v| v != 0.0),
        Value::String(v) => !v.is_empty(),
        _ => true,
    }
}

pub(crate) fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(v) => v
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
        Value::Number(n) => js_number_string(n.as_f64().unwrap_or_default()),
        _ => felan_json::to_string(value),
    }
}
