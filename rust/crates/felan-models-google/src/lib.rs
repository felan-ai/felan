//! Gemini and Vertex model adapters.
mod auth;
mod endpoint;
mod history;
mod http;
mod request;
mod response;

use felan_models::{
    AssistantMessageEvent, AssistantMessageEventStream,
    AssistantMessageSnapshot as AssistantMessage, Context, EventSender, Model, StopReason,
    StreamFn, StreamOptions, Usage,
};
use serde::Deserialize;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const GENERATIVE_AI: &str = "google-generative-ai";
pub const VERTEX: &str = "google-vertex";

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GoogleOptions {
    #[serde(flatten)]
    pub common: StreamOptions,
    pub thinking: Option<GoogleThinking>,
    pub project: Option<String>,
    pub location: Option<String>,
    pub adc_token_endpoint: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GoogleThinking {
    pub enabled: bool,
    pub level: Option<String>,
    pub budget_tokens: Option<f64>,
}

impl From<StreamOptions> for GoogleOptions {
    fn from(common: StreamOptions) -> Self {
        Self {
            common,
            ..Self::default()
        }
    }
}

#[derive(Clone, Default)]
pub struct GoogleModels {
    #[cfg(test)]
    route: Option<url::Url>,
}

impl StreamFn for GoogleModels {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        self.stream_with_options(model, context, options.into())
    }
}

impl GoogleModels {
    pub fn stream_with_options(
        &self,
        model: &Model,
        context: &Context,
        mut options: GoogleOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        if model.api == GENERATIVE_AI && options.common.api_key.as_deref().is_none_or(str::is_empty)
        {
            return Err(missing_key(model));
        }
        options.common.max_tokens = Some(request::max_tokens(
            model,
            context,
            options.common.max_tokens.unwrap_or(model.max_tokens),
        )?);
        options.thinking = Some(request::simple_thinking(model, &options.common)?);
        options.project = None;
        options.location = None;
        Ok(self.launch(model, context, options))
    }

    pub fn stream_full(
        &self,
        model: &Model,
        context: &Context,
        options: impl Into<GoogleOptions>,
    ) -> AssistantMessageEventStream {
        self.launch(model, context, options.into())
    }

    fn launch(
        &self,
        model: &Model,
        context: &Context,
        options: GoogleOptions,
    ) -> AssistantMessageEventStream {
        let started = Instant::now();
        let mut output = AssistantMessage {
            role: Default::default(),
            content: vec![],
            api: model.api.clone(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            usage: Usage::default(),
            stop_reason: StopReason::Pending,
            timestamp: now_ms(),
            response_id: None,
            response_model: None,
            end_turn: None,
            raw_stop_reason: None,
            provider_thinking_level: None,
            thinking_level: None,
            diagnostics: None,
            deferred: None,
            error_message: None,
            duration_ms: None,
        };
        let params = endpoint::Target::new(model, &options)
            .and_then(|target| request::params(model, context, &options).map(|p| (target, p)));
        let (sender, stream) = AssistantMessageEventStream::channel();
        let model = model.clone();
        #[cfg(test)]
        let route = self.route.clone();
        tokio::spawn(async move {
            let result = async {
                let (target, mut params) = params?;
                if let Some(hook) = &options.common.on_payload
                    && let Some(next) = hook(params.clone(), model.clone()).await?
                {
                    params = next;
                }
                let (url, body) = request::wire(&target, params)?;
                #[cfg(test)]
                let (url, options) = {
                    let mut options = options.clone();
                    let url = if let Some(mut local) = route {
                        options
                            .common
                            .headers
                            .insert("x-felan-test-url".into(), Some(url.to_string()));
                        local.set_path(url.path());
                        local.set_query(url.query());
                        local
                    } else {
                        url
                    };
                    (url, options)
                };
                let reply = http::open(&target, url, body, &model, &options).await?;
                response::read(reply, &model, &options.common, &sender, &mut output).await
            }
            .await;
            finish(&sender, &options.common, output, result, started);
        });
        stream
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn missing_key(model: &Model) -> String {
    format!("No API key for provider: {}", model.provider)
}

fn finish(
    sender: &EventSender,
    options: &StreamOptions,
    mut output: AssistantMessage,
    result: Result<(), String>,
    started: Instant,
) {
    output.duration_ms = Some(started.elapsed().as_millis() as u64);
    if let Err(message) = result {
        output.stop_reason = if options.signal.is_cancelled() {
            StopReason::Aborted
        } else {
            StopReason::Error
        };
        output.error_message = Some(message);
        sender.push(AssistantMessageEvent::Error {
            reason: output.stop_reason,
            error: output.convert_text(),
        });
    } else {
        sender.push(AssistantMessageEvent::Done {
            reason: output.stop_reason,
            message: output.convert_text(),
        });
    }
}

#[cfg(test)]
#[path = "../tests/replay/mod.rs"]
mod matrix;
