use crate::{Error, Result};
use async_trait::async_trait;
use base64::{
    Engine, alphabet,
    engine::{GeneralPurpose, GeneralPurposeConfig},
};
use felan_auth::host::subscription::ModelRuntime as AuthRuntime;
use felan_extension::providers::ModelRuntime;
use felan_models::{
    AssistantMessage, CancellationToken, ContentBlock, Context, InputContent, Message, Model,
    StopReason, StreamOptions, Tool, ToolResultMessage, UserMessage,
};
use felan_protocol::{
    HostVoiceConnectParams, HostVoiceConnectResult, HostVoiceModelsResult, HostVoiceRouteParams,
    HostVoiceRouteResult, VoiceBilling, VoiceModel, VoiceRole, VoiceRouterItem,
    VoiceRouterOutputItem,
};
use futures::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

const PROVIDER: &str = "openai-codex";
const MODEL: &str = "gpt-live-1.1-codex";
const BASE_URL: &str = "https://chatgpt.com/backend-api/codex";
const SIGN_IN: &str = "Sign in to OpenAI Codex with /login to use GPT-Live.";
const INVALID_ANSWER: &str = "GPT-Live returned an invalid answer";
const ROUTER_FAILED: &str = "The voice router could not answer.";
const MAX_SDP_BYTES: usize = 64 * 1024;
const VOICES: &[&str] = &[
    "juniper", "maple", "spruce", "ember", "vale", "breeze", "arbor", "sol", "cove", "marin",
    "aube", "bubbie", "haetsal", "hanul", "himari", "leher", "miko", "neer", "porto", "rindo",
    "rio", "rivage", "selva", "sonna", "tinta", "viola",
];

#[async_trait]
pub trait HostVoice: Send + Sync {
    async fn models(&self, signal: &CancellationToken) -> Result<HostVoiceModelsResult>;
    async fn connect(
        &self,
        params: &HostVoiceConnectParams,
        signal: &CancellationToken,
    ) -> Result<HostVoiceConnectResult>;
    async fn route(
        &self,
        params: &HostVoiceRouteParams,
        signal: &CancellationToken,
    ) -> Result<HostVoiceRouteResult>;
}

pub struct LocalHostVoice {
    models: Arc<dyn ModelRuntime>,
    auth: Arc<dyn AuthRuntime>,
    clients: felan_tls::PerRuntime<std::result::Result<reqwest::Client, String>>,
    connect_timeout: Duration,
}

impl LocalHostVoice {
    pub fn new(models: Arc<dyn ModelRuntime>, auth: Arc<dyn AuthRuntime>) -> Self {
        Self::with_connect_timeout(models, auth, Duration::from_secs(20))
    }

    pub fn with_connect_timeout(
        models: Arc<dyn ModelRuntime>,
        auth: Arc<dyn AuthRuntime>,
        connect_timeout: Duration,
    ) -> Self {
        Self {
            models,
            auth,
            clients: felan_tls::PerRuntime::new(),
            connect_timeout,
        }
    }

    async fn route_with_deadline<F, D>(
        &self,
        params: &HostVoiceRouteParams,
        signal: &CancellationToken,
        deadline: D,
    ) -> Result<HostVoiceRouteResult>
    where
        F: std::future::Future<Output = ()>,
        D: FnOnce(Duration) -> F,
    {
        if params.provider != PROVIDER {
            return Err(failure("Unknown voice provider"));
        }
        let stop = signal.child_token();
        let _cancel = stop.clone().drop_guard();
        tokio::select! { biased;
            _ = signal.cancelled() => Err(failure(ROUTER_FAILED)),
            _ = deadline(Duration::from_secs(45)) => Err(failure(ROUTER_FAILED)),
            result = self.route_inner(params, &stop) => result,
        }
    }

    async fn connect_inner(
        &self,
        params: &HostVoiceConnectParams,
    ) -> Result<HostVoiceConnectResult> {
        let auth = self
            .auth
            .auth(PROVIDER, None)
            .await
            .map_err(|_| failure(SIGN_IN))?
            .ok_or_else(|| failure(SIGN_IN))?;
        let token = auth
            .api_key
            .as_deref()
            .map(js_trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| failure(SIGN_IN))?;
        let account_id = account_id(token).ok_or_else(|| failure(SIGN_IN))?;
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in auth.headers {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| failure("GPT-Live call failed."))?;
            let value = reqwest::header::HeaderValue::from_str(&value)
                .map_err(|_| failure("GPT-Live call failed."))?;
            headers.insert(name, value);
        }
        for (name, value) in [
            ("authorization", format!("Bearer {token}")),
            ("chatgpt-account-id", account_id),
            ("originator", "felan".into()),
            ("openai-alpha", "quicksilver=v2".into()),
            ("content-type", "application/json".into()),
        ] {
            headers.insert(
                reqwest::header::HeaderName::from_static(name),
                reqwest::header::HeaderValue::from_str(&value)
                    .map_err(|_| failure("GPT-Live call failed."))?,
            );
        }
        let client = self
            .clients
            .get_or_init(|| {
                felan_tls::http_client_builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .map_err(|_| "GPT-Live call failed.".into())
            })
            .map_err(failure)?;
        let url = format!(
            "{}/realtime/calls?intent=quicksilver&architecture=avas",
            auth.base_url
                .as_deref()
                .unwrap_or(BASE_URL)
                .trim_end_matches('/')
        );
        let mut response = client
            .post(url)
            .headers(headers)
            .body(felan_json::to_string(&connect_body(params)))
            .send()
            .await
            .map_err(|_| failure("GPT-Live call failed."))?;
        if response.status().as_u16() != 201 {
            return Err(failure(match response.status().as_u16() {
                401 => "Your Codex login expired. Run /login.".into(),
                403 => "GPT-Live access was denied (HTTP 403).".into(),
                429 => "GPT-Live is rate limited. Try again shortly.".into(),
                status => format!("GPT-Live call failed (HTTP {status})."),
            }));
        }
        if response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<f64>().ok())
            .is_some_and(|v| v > MAX_SDP_BYTES as f64)
        {
            return Err(failure(INVALID_ANSWER));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| failure(INVALID_ANSWER))?
        {
            if chunk.len() > MAX_SDP_BYTES - bytes.len() {
                return Err(failure(INVALID_ANSWER));
            }
            bytes.extend_from_slice(&chunk);
        }
        let answer = String::from_utf8(bytes).map_err(|_| failure(INVALID_ANSWER))?;
        if !answer.starts_with("v=0") || answer.contains(token) {
            return Err(failure(INVALID_ANSWER));
        }
        Ok(HostVoiceConnectResult { answer })
    }

    async fn route_inner(
        &self,
        params: &HostVoiceRouteParams,
        signal: &CancellationToken,
    ) -> Result<HostVoiceRouteResult> {
        let available = self
            .models
            .available_models(Some(PROVIDER))
            .await
            .map_err(|_| failure("Could not check the Codex models for the voice router."))?;
        let available: Vec<_> = available
            .into_iter()
            .filter(|m| m.provider == PROVIDER)
            .collect();
        let model = ["gpt-6.1-sol", "gpt-6.2-sol", "gpt-6-sol"]
            .iter()
            .find_map(|id| available.iter().copied().find(|m| m.id == *id))
            .or_else(|| {
                available.iter().copied().find(|m| {
                    m.id.strip_prefix("gpt-")
                        .and_then(|s| s.as_bytes().first())
                        .is_some_and(u8::is_ascii_digit)
                        && !["codex", "mini", "nano"].iter().any(|s| m.id.contains(s))
                })
            })
            .ok_or_else(|| failure("No Codex model is available for the voice router"))?;
        let context = router_context(params, model)?;
        let mut stream = self
            .models
            .stream(
                model,
                &context,
                StreamOptions {
                    signal: signal.clone(),
                    reasoning: Some("low".into()),
                    max_tokens: Some(1024.0),
                    ..Default::default()
                },
            )
            .map_err(|_| failure(ROUTER_FAILED))?;
        while let Some(event) = stream.next().await {
            match event {
                felan_models::AssistantMessageEvent::Done { message, .. } => {
                    return router_result(message);
                }
                felan_models::AssistantMessageEvent::Error { .. } => {
                    return Err(failure(ROUTER_FAILED));
                }
                _ => {}
            }
        }
        Err(failure(ROUTER_FAILED))
    }
}

#[async_trait]
impl HostVoice for LocalHostVoice {
    async fn models(&self, signal: &CancellationToken) -> Result<HostVoiceModelsResult> {
        if signal.is_cancelled() {
            return Err(failure("GPT-Live availability check was cancelled."));
        }
        let available = tokio::select! { biased;
            _ = signal.cancelled() => return Err(failure("GPT-Live availability check was cancelled.")),
            available = self.auth.current_subscription(PROVIDER) => available
                .map_err(|_| failure("GPT-Live availability could not be checked."))?,
        };
        Ok(HostVoiceModelsResult {
            models: vec![VoiceModel {
                provider: PROVIDER.into(),
                id: MODEL.into(),
                label: "GPT-Live".into(),
                login: "Codex · ChatGPT login".into(),
                billing: VoiceBilling::Plan,
                available,
                reason: (!available).then(|| SIGN_IN.into()),
                voices: VOICES.iter().map(|s| (*s).into()).collect(),
                default_voice: Some("cove".into()),
            }],
        })
    }

    async fn connect(
        &self,
        params: &HostVoiceConnectParams,
        signal: &CancellationToken,
    ) -> Result<HostVoiceConnectResult> {
        if params.provider != PROVIDER || params.model != MODEL {
            return Err(failure("Unknown voice model"));
        }
        if params
            .voice
            .as_deref()
            .is_some_and(|v| !VOICES.contains(&v))
        {
            return Err(failure("Unknown GPT-Live voice."));
        }
        tokio::select! { biased;
            _ = signal.cancelled() => Err(failure("GPT-Live call was cancelled.")),
            _ = tokio::time::sleep(self.connect_timeout) => Err(failure("GPT-Live call timed out.")),
            result = self.connect_inner(params) => result,
        }
    }

    async fn route(
        &self,
        params: &HostVoiceRouteParams,
        signal: &CancellationToken,
    ) -> Result<HostVoiceRouteResult> {
        self.route_with_deadline(params, signal, tokio::time::sleep)
            .await
    }
}

fn failure(message: impl Into<String>) -> Error {
    Error::new("unavailable", message)
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn account_id(token: &str) -> Option<String> {
    let parts: Vec<_> = token.split('.').collect();
    if parts.len() != 3
        || parts[1].is_empty()
        || !parts[1]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    {
        return None;
    }
    let decoder = GeneralPurpose::new(
        &alphabet::URL_SAFE,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let bytes = decoder.decode(parts[1]).ok()?;
    let value = felan_json::parse(&String::from_utf8_lossy(&bytes)).ok()?;
    value
        .get("https://api.openai.com/auth")?
        .get("chatgpt_account_id")?
        .as_str()
        .filter(|s| !js_trim(s).is_empty())
        .map(str::to_owned)
}

fn connect_body(params: &HostVoiceConnectParams) -> Value {
    let mut session = json!({"model":MODEL,"instructions":params.instructions});
    if let Some(voice) = params.voice.as_deref().filter(|s| !s.is_empty()) {
        session["audio"] = json!({"output":{"voice":voice}});
    }
    if let Some(items) = params.initial_items.as_ref().filter(|v| !v.is_empty()) {
        session["initial_items"] = Value::Array(items.iter().map(|item| json!({"type":"message","role":item.role,"content":[{"type":if item.role == VoiceRole::User {"input_text"} else {"output_text"},"text":item.text}]})).collect());
    }
    session["delegation"] = json!({"type":"client","ack_filler":true});
    json!({"sdp":params.offer,"session":session})
}

fn assistant(model: &Model, timestamp: i64) -> Result<AssistantMessage> {
    serde_json::from_value(json!({"role":"assistant","content":[],"api":model.api,"provider":PROVIDER,"model":model.id,"stopReason":"stop","timestamp":timestamp,"usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}})).map_err(|_| failure(ROUTER_FAILED))
}

fn router_context(params: &HostVoiceRouteParams, model: &Model) -> Result<Context> {
    let timestamp = (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
    let mut messages = Vec::new();
    let mut calls = HashMap::<&str, (String, String)>::new();
    let mut replay_ids = HashSet::new();
    for item in &params.input {
        match item {
            VoiceRouterItem::Message {
                text,
                role: VoiceRole::User,
            } => messages.push(Message::User(UserMessage {
                role: Default::default(),
                content: InputContent::Text(text.clone()),
                timestamp,
            })),
            VoiceRouterItem::Message {
                text,
                role: VoiceRole::Assistant,
            } => {
                let mut message = assistant(model, timestamp)?;
                if !text.is_empty() {
                    message.content.push(ContentBlock::Text {
                        text: text.clone(),
                        text_signature: None,
                    });
                }
                messages.push(Message::Assistant(Box::new(message)));
            }
            VoiceRouterItem::FunctionCall {
                call_id,
                name,
                arguments,
            } => {
                if calls.contains_key(call_id.as_str()) {
                    return Err(failure(ROUTER_FAILED));
                }
                if !matches!(messages.last(), Some(Message::Assistant(_))) {
                    messages.push(Message::Assistant(Box::new(assistant(model, timestamp)?)));
                }
                let mut id = call_id.split('|').next().unwrap_or_default().to_owned();
                let mut salt = 0;
                while id.is_empty()
                    || id.len() > 64
                    || !id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                    || replay_ids.contains(&id)
                {
                    id = format!(
                        "call_{}",
                        &hex::encode(Sha256::digest(format!("{salt}:{call_id}")))[..48]
                    );
                    salt += 1;
                }
                replay_ids.insert(id.clone());
                calls.insert(call_id, (id.clone(), name.clone()));
                let arguments = felan_json::parse(arguments)
                    .ok()
                    .filter(|v| felan_protocol::assert_json(v, None).is_ok())
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
                if let Some(Message::Assistant(message)) = messages.last_mut() {
                    // Replay IDs cannot retain Pi suffixes that name absent reasoning items.
                    message.content.push(ContentBlock::ToolCall {
                        id,
                        name: name.clone(),
                        arguments,
                        thought_signature: None,
                        namespace: None,
                        arguments_error: None,
                    });
                    message.stop_reason = StopReason::ToolUse;
                }
            }
            VoiceRouterItem::FunctionCallOutput { call_id, output } => {
                let (id, name) = calls
                    .remove(call_id.as_str())
                    .ok_or_else(|| failure(ROUTER_FAILED))?;
                messages.push(Message::ToolResult(Box::new(ToolResultMessage {
                    role: Default::default(),
                    tool_call_id: id,
                    tool_name: name,
                    content: vec![ContentBlock::Text {
                        text: output.clone(),
                        text_signature: None,
                    }],
                    details: None,
                    usage: None,
                    nested_calls: None,
                    is_error: false,
                    timestamp,
                    duration_ms: None,
                })));
            }
        }
    }
    Ok(Context {
        system_prompt: Some(params.instructions.clone()),
        tools: Some(
            params
                .tools
                .iter()
                .map(|t| Tool {
                    name: t.name.clone(),
                    description: t.description.clone(),
                    parameters: Value::Object(t.parameters.clone().into_iter().collect()),
                    constrained_sampling: None,
                })
                .collect(),
        ),
        messages,
    })
}

fn router_result(answer: AssistantMessage) -> Result<HostVoiceRouteResult> {
    if matches!(answer.stop_reason, StopReason::Error | StopReason::Aborted) {
        return Err(failure(ROUTER_FAILED));
    }
    let text: String = answer
        .content
        .iter()
        .filter_map(|p| {
            if let ContentBlock::Text { text, .. } = p {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    let mut output = Vec::new();
    if !text.is_empty() {
        output.push(VoiceRouterOutputItem::Message { text });
    }
    for part in answer.content {
        if output.len() == 16 {
            break;
        }
        if let ContentBlock::ToolCall {
            id,
            name,
            arguments,
            ..
        } = part
        {
            output.push(VoiceRouterOutputItem::FunctionCall {
                call_id: id,
                name,
                arguments: felan_json::to_string(&Value::Object(arguments)),
            });
        }
    }
    if output.is_empty() {
        return Err(failure(ROUTER_FAILED));
    }
    let result = HostVoiceRouteResult { output };
    felan_protocol::parse_named(
        "HostVoiceRouteResultSchema",
        &serde_json::to_value(&result).map_err(|_| failure(ROUTER_FAILED))?,
    )
    .map_err(|_| failure(ROUTER_FAILED))?;
    Ok(result)
}

#[cfg(test)]
#[path = "../tests/host_voice/deadline.rs"]
mod deadline_tests;
