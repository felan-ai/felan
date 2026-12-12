//! The `anthropic-messages` stream adapter for caller-supplied credentials.
mod arguments;
mod headers;
mod history;
mod http;
mod request;
mod response;
mod sessions;
mod sse;
mod tools;

use felan_auth::federation::{FederationCache, FederationConfig};
use felan_models::{
    AssistantMessageEventStream, AssistantMessageSnapshot as AssistantMessage, Context, Model,
    StopReason, StreamFn, StreamOptions,
};
use http::{Failure, Transport};
use response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sessions::Sessions;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AnthropicOptions {
    pub thinking_enabled: Option<bool>,
    pub thinking_budget_tokens: Option<f64>,
    pub thinking_display: Option<String>,
    pub effort: Option<String>,
    pub interleaved_thinking: Option<bool>,
    pub metadata: Option<Value>,
    pub disable_continuation: bool,
    pub claude_code_tool_names: Option<bool>,
}

#[derive(Clone, Default)]
pub struct AnthropicMessages {
    sessions: Arc<Sessions>,
    federation: Arc<FederationCache>,
    client: Arc<felan_tls::PerRuntime<Result<reqwest::Client, String>>>,
    claude_code_tool_names: Option<bool>,
}
#[derive(Clone, Copy)]
struct RequestMode {
    oauth: bool,
    claude_code_tool_names: bool,
}
fn cache_session(o: &StreamOptions) -> Option<&str> {
    if o.cache_retention.as_deref() == Some("none") {
        None
    } else {
        o.session_id.as_deref()
    }
}
fn flag(m: &Model, key: &str, default: bool) -> bool {
    m.compat
        .as_ref()
        .and_then(|c| c.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(default)
}
fn diagnostic(m: &mut AssistantMessage, kind: &str, error: &str, reason: &str) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    m.diagnostics.get_or_insert_default().push(
        json!({"type":kind,"timestamp":now,"error":{"message":error},"details":{"reason":reason}}),
    );
}
fn federation_config(model: &Model, options: &StreamOptions) -> Option<FederationConfig> {
    if model.provider != "anthropic" || headers::has_auth(options) {
        return None;
    }
    FederationConfig::from_env(&model.base_url, |name| {
        options.env.get(name).map(String::as_str)
    })
}

impl StreamFn for AnthropicMessages {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        o: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        if federation_config(model, &o).is_none() {
            headers::check_auth(model, &o)?;
        }
        Ok(self.launch(model, context, o, None))
    }
}
impl AnthropicMessages {
    pub fn with_federation_runtime(runtime: Arc<dyn felan_auth::OAuthRuntime>) -> Self {
        Self {
            federation: Arc::new(FederationCache::with_runtime(runtime)),
            ..Self::default()
        }
    }

    pub fn with_claude_code_tool_names(mut self, enabled: bool) -> Self {
        self.claude_code_tool_names = Some(enabled);
        self
    }

    pub fn stream_full(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
        full: AnthropicOptions,
    ) -> AssistantMessageEventStream {
        self.launch(model, context, options, Some(full))
    }
    pub fn clear_session(&self, session_id: Option<&str>) {
        self.sessions.clear(session_id);
    }
    fn launch(
        &self,
        m: &Model,
        ctx: &Context,
        options: StreamOptions,
        full: Option<AnthropicOptions>,
    ) -> AssistantMessageEventStream {
        let (sender, stream) = AssistantMessageEventStream::channel();
        let (m, ctx, adapter) = (m.clone(), ctx.clone(), self.clone());
        tokio::spawn(async move {
            let oauth = m.provider != "github-copilot"
                && options
                    .api_key
                    .as_ref()
                    .is_some_and(|k| k.contains("sk-ant-oat"));
            let mode = RequestMode {
                oauth,
                claude_code_tool_names: oauth
                    && full
                        .as_ref()
                        .and_then(|f| f.claude_code_tool_names)
                        .or(adapter.claude_code_tool_names)
                        .unwrap_or(true),
            };
            let mut out = Response::new(&m, &ctx, mode.claude_code_tool_names, sender);
            let result = adapter
                .run(&m, &ctx, &options, full.as_ref(), mode, &mut out)
                .await;
            out.finish(result, options.signal.is_cancelled());
        });
        stream
    }
    async fn run(
        &self,
        m: &Model,
        ctx: &Context,
        o: &StreamOptions,
        full: Option<&AnthropicOptions>,
        mode: RequestMode,
        out: &mut Response<'_>,
    ) -> Result<(), String> {
        if m.api != "anthropic-messages" {
            return Err(format!("Unsupported API: {}", m.api));
        }
        let federation = federation_config(m, o);
        if federation.is_none() {
            headers::check_auth(m, o)?;
        }
        if o.signal.is_cancelled() {
            return Err("This operation was aborted".into());
        }
        let client = match &o.http_client {
            Some(client) => client.clone(),
            None => self.client.get_or_init(http::client)?,
        };
        let transport = Transport {
            client,
            options: o,
            model: m,
            headers: headers::headers(m, ctx, o, mode.oauth, federation.is_some())?,
            federation: federation.map(|config| self.federation.session(config)),
        };
        let thread_id = cache_session(o).filter(|_| {
            flag(
                m,
                "supportsMessageThreads",
                m.base_url.contains("api.anthropic.com"),
            ) && !o.disable_continuation
                && !full.is_some_and(|f| f.disable_continuation)
        });
        let mut disable_strict = self.sessions.strict_exceeded(o.session_id.as_deref());
        let (resp, record) = loop {
            if o.signal.is_cancelled() {
                return Err("This operation was aborted".into());
            }
            let built = request::build(m, ctx, o, full, mode, disable_strict)?;
            if let Some(level) = built.provider_thinking_level {
                out.message.provider_thinking_level = Some(level)
            }
            let mut params = built.params;
            if let Some(hook) = &o.on_payload
                && let Some(v) = hook(params.clone(), m.clone()).await?
            {
                params = if v.is_object() { v } else { json!({}) };
                params["stream"] = true.into();
                felan_json::order_keys(&mut params);
            }
            let reply = if let Some(id) = thread_id
                && let Some(body) = self.sessions.prepare(m, id, &params)
            {
                self.send_thread(&transport, id, &params, body, &mut out.message)
                    .await
                    .map(|(r, t)| (r, t.then_some((id, params))))
            } else {
                transport.send(params).await.map(|r| (r, None))
            };
            match reply {
                Ok(ok) => break ok,
                Err(err)
                    if !o.signal.is_cancelled()
                        && !disable_strict
                        && built.has_preferred_strict_tools
                        && err.strict_limit() =>
                {
                    disable_strict = true;
                    self.sessions.mark_strict(o.session_id.as_deref());
                    diagnostic(
                        &mut out.message,
                        "anthropic_strict_tools_fallback",
                        &err.message,
                        "strict_tool_limits_exceeded",
                    );
                }
                Err(err) => return Err(err.message),
            }
        };
        http::notify(o, m, &resp).await?;
        out.start();
        sse::consume(resp, m, o, out).await?;
        if o.signal.is_cancelled() {
            return Err("Request was aborted".into());
        }
        if let Some((id, params)) = record
            && let Some(reply_id) = &out.message.response_id
            && out.message.response_model.is_none()
            && !matches!(
                out.message.stop_reason,
                StopReason::Pending | StopReason::Error | StopReason::Aborted
            )
        {
            let reply = request::reply(
                m,
                &out.message.clone().convert_text(),
                mode.claude_code_tool_names,
            )?;
            self.sessions.record(m, id, &params, reply_id, &reply);
        }
        Ok(())
    }
    async fn send_thread(
        &self,
        transport: &Transport<'_>,
        id: &str,
        params: &Value,
        body: Value,
        message: &mut AssistantMessage,
    ) -> Result<(reqwest::Response, bool), Failure> {
        let err = match transport.send(body).await {
            Ok(resp) => return Ok((resp, true)),
            Err(err) => err,
        };
        if transport.options.signal.is_cancelled() || err.status.is_none() {
            return Err(err);
        }
        let code = err.body["error"]["details"]["error_code"].as_str();
        let create = matches!(
            code,
            Some(
                "thread_not_found"
                    | "thread_already_continued"
                    | "thread_continue_in_flight"
                    | "thread_fingerprint_mismatch"
            )
        );
        if !create
            && code != Some("thread_unsupported_request")
            && !(code.is_none() && err.status == Some(400) && err.message.contains("thread"))
        {
            return Err(err);
        }
        let reason = code
            .map(str::to_owned)
            .unwrap_or_else(|| err.status.unwrap_or_default().to_string());
        diagnostic(message, "anthropic_thread_fallback", &err.message, &reason);
        if create {
            Ok((transport.send(Sessions::create_thread(params)).await?, true))
        } else {
            let resp = transport.send(params.clone()).await?;
            self.sessions.disable_threads(id);
            Ok((resp, false))
        }
    }
}
