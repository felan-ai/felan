//! Mistral Chat Completions adapter for Pi's `mistral-conversations` API.
mod history;
mod http;
mod request;
mod response;
mod sse;

use felan_models::{
    AssistantMessageEvent as Event, AssistantMessageEventStream, AssistantMessageSnapshot, Context,
    Model, StopReason, StreamFn, StreamOptions,
};
use serde_json::Value;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Default)]
pub struct MistralConversations;

#[derive(Clone, Debug, Default)]
pub struct MistralOptions {
    pub prompt_mode: Option<String>,
    pub reasoning_effort: Option<String>,
}

impl StreamFn for MistralConversations {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        api_key(model, &options)?;
        Ok(run(model, context, options, None))
    }
}

impl MistralConversations {
    pub fn stream_full(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
        mistral: MistralOptions,
    ) -> AssistantMessageEventStream {
        run(model, context, options, Some(mistral))
    }
}

fn api_key<'a>(model: &Model, options: &'a StreamOptions) -> Result<&'a str, String> {
    options
        .api_key
        .as_deref()
        .filter(|key| !key.is_empty())
        .ok_or_else(|| format!("No API key for provider: {}", model.provider))
}

fn run(
    model: &Model,
    context: &Context,
    options: StreamOptions,
    full: Option<MistralOptions>,
) -> AssistantMessageEventStream {
    let started = Instant::now();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let (sender, stream) = AssistantMessageEventStream::channel();
    let mut output = AssistantMessageSnapshot {
        role: Default::default(),
        content: Vec::new(),
        api: model.api.clone(),
        provider: model.provider.clone(),
        model: model.id.clone(),
        usage: Default::default(),
        stop_reason: StopReason::Pending,
        timestamp,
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
    let payload =
        api_key(model, &options).and_then(|_| request::build(model, context, &options, full));
    let model = model.clone();
    tokio::spawn(async move {
        let result = async {
            let mut payload = payload?;
            if let Some(hook) = &options.on_payload
                && let Some(replacement) = hook(payload.clone(), model.clone()).await?
            {
                payload = replacement;
            }
            let http = http::open(&model, &options, api_key(&model, &options)?, payload).await?;
            let mut reply = response::Reply::new(&mut output, &model, &sender);
            sse::consume(http, &model, &options, &mut reply).await?;
            reply.finish();
            if options.signal.is_cancelled() {
                return Err("Request was aborted".into());
            }
            match output.stop_reason {
                StopReason::Pending => Err("Mistral stream ended without a finish reason".into()),
                StopReason::Error | StopReason::Aborted => Err(output
                    .error_message
                    .take()
                    .unwrap_or_else(|| "An unknown error occurred".into())),
                _ => Ok(()),
            }
        }
        .await;
        output.duration_ms = Some((started.elapsed().as_secs_f64() * 1_000.).round() as u64);
        if let Err(message) = result {
            output.stop_reason = if options.signal.is_cancelled() {
                StopReason::Aborted
            } else {
                StopReason::Error
            };
            output.error_message = Some(message);
            sender.push(Event::Error {
                reason: output.stop_reason,
                error: output.convert_text(),
            });
        } else {
            sender.push(Event::Done {
                reason: output.stop_reason,
                message: output.convert_text(),
            });
        }
    });
    stream
}

fn trim(text: &str) -> &str {
    text.trim_matches(|c| matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'))
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.),
        Value::String(v) => !v.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}
