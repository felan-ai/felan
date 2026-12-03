//! OpenAI, Azure and Codex Responses adapters for the Felan model stream.
mod endpoint;
mod history;
mod http;
mod request;
mod response;
mod tools;
mod websocket;

use endpoint::{AZURE, CODEX, OPENAI};
use felan_models::{
    AssistantMessageEventStream, Context, Model, StreamFn, StreamOptions,
    http::apply_request_headers,
};
use serde::Deserialize;
use std::ops::{Deref, DerefMut};
use websocket::WebSockets;

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ResponsesOptions {
    #[serde(flatten)]
    pub common: StreamOptions,
    pub transport: Option<String>,
    pub websocket_connect_timeout_ms: Option<u64>,
    pub reasoning_summary: Option<String>,
    pub service_tier: Option<String>,
    pub text_verbosity: Option<String>,
    pub azure_base_url: Option<String>,
    pub azure_resource_name: Option<String>,
    pub azure_api_version: Option<String>,
    pub azure_deployment_name: Option<String>,
}
impl Deref for ResponsesOptions {
    type Target = StreamOptions;
    fn deref(&self) -> &StreamOptions {
        &self.common
    }
}
impl DerefMut for ResponsesOptions {
    fn deref_mut(&mut self) -> &mut StreamOptions {
        &mut self.common
    }
}
impl From<StreamOptions> for ResponsesOptions {
    fn from(common: StreamOptions) -> Self {
        Self {
            common,
            ..Self::default()
        }
    }
}
impl ResponsesOptions {
    fn transport(&self) -> Option<&str> {
        self.transport
            .as_deref()
            .or(self.common.transport.as_deref())
    }

    fn service_tier(&self, simple: bool) -> Option<&str> {
        self.service_tier
            .as_deref()
            .filter(|_| !simple)
            .or(self.common.service_tier.as_deref())
    }

    fn text_verbosity(&self, simple: bool) -> Option<&str> {
        self.text_verbosity
            .as_deref()
            .filter(|_| !simple)
            .or(self.common.text_verbosity.as_deref())
    }
}
#[derive(Clone, Default)]
pub struct OpenAiResponses {
    sockets: WebSockets,
}
impl StreamFn for OpenAiResponses {
    fn stream(
        &self,
        model: &Model,
        ctx: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        self.stream_with_options(model, ctx, options.into())
    }
}
impl OpenAiResponses {
    pub fn close_sessions(&self, session_id: Option<&str>) {
        self.sockets.close(session_id);
    }
    pub fn stream_with_options(
        &self,
        m: &Model,
        ctx: &Context,
        o: ResponsesOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        endpoint::credential(m, &o)?;
        Ok(self.launch(m, ctx, o, true))
    }
    pub fn stream_full(
        &self,
        m: &Model,
        ctx: &Context,
        o: impl Into<ResponsesOptions>,
    ) -> AssistantMessageEventStream {
        self.launch(m, ctx, o.into(), false)
    }
    fn launch(
        &self,
        m: &Model,
        ctx: &Context,
        mut o: ResponsesOptions,
        simple: bool,
    ) -> AssistantMessageEventStream {
        let (sender, events) = AssistantMessageEventStream::channel();
        let m = m.clone();
        let ctx = ctx.clone();
        let sockets = self.sockets.clone();
        tokio::spawn(async move {
            if simple {
                o.azure_base_url = None;
                o.azure_resource_name = None;
                o.azure_api_version = None;
                o.azure_deployment_name = None;
            }
            let mut out = response::Response::new(
                &m,
                &sender,
                request::configuration_effort(&m, &o, simple),
                o.service_tier(simple),
            );
            let result = async {
                if !matches!(m.api.as_str(), AZURE | OPENAI | CODEX) {
                    return Err(format!("Unsupported Responses API: {}", m.api));
                }
                let key = endpoint::credential(&m, &o)?;
                let account = (m.api == CODEX)
                    .then(|| endpoint::account_id(key))
                    .transpose()?;
                let url = endpoint::url(&m, &o)?;
                let headers =
                    endpoint::headers(&m, &ctx, &o, &url, key, account.as_deref(), false)?;
                let req =
                    request::build_request(&m, &ctx, &o, simple, &endpoint::deployment(&m, &o))?;
                out.grammar = req.grammar;
                let mut body = if let Some(hook) = &o.on_payload {
                    hook(req.body.clone(), m.clone()).await?.unwrap_or(req.body)
                } else {
                    req.body
                };
                felan_json::order_keys(&mut body);
                let mut ws_done = false;
                if let Some(account) = &account
                    && o.transport() != Some("sse")
                {
                    let headers = endpoint::headers(&m, &ctx, &o, &url, key, Some(account), true)?;
                    let headers = apply_request_headers(&m, &o, headers).await?;
                    let mut url = url.clone();
                    let scheme = match url.scheme() {
                        "https" | "wss" => "wss",
                        "http" | "ws" => "ws",
                        _ => return Err("Invalid WebSocket URL".into()),
                    };
                    url.set_scheme(scheme)
                        .map_err(|_| "Invalid WebSocket URL")?;
                    ws_done = sockets
                        .try_stream(
                            websocket::Request {
                                url: url.as_str(),
                                headers,
                                model: &m,
                                options: &o,
                                body: &body,
                                account,
                            },
                            &mut out,
                        )
                        .await?;
                }
                if !ws_done {
                    http::stream(&m, &o, url, headers, &body, &mut out).await?;
                }
                out.validate()?;
                if o.signal.is_cancelled() {
                    return Err("Request was aborted".into());
                }
                out.done()
            }
            .await;
            if let Err(e) = result {
                out.error(e, o.signal.is_cancelled());
            }
        });
        events
    }
}
