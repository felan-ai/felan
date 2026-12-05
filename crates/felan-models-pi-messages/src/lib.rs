//! Pi messages chat adapter for the Radius gateway.
mod http;
mod request;
mod response;
mod sse;

use felan_models::{
    AssistantMessage, AssistantMessageEvent as Event, AssistantMessageEventStream, Context, Model,
    StopReason, StreamFn, StreamOptions,
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Default)]
pub struct PiMessages;

#[derive(Clone, Copy, Debug, Default)]
pub struct PiMessagesOptions {
    pub debug: bool,
}

impl StreamFn for PiMessages {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        Ok(self.stream_full(model, context, options, PiMessagesOptions::default()))
    }
}

impl PiMessages {
    pub fn stream_full(
        &self,
        model: &Model,
        context: &Context,
        mut options: StreamOptions,
        pi: PiMessagesOptions,
    ) -> AssistantMessageEventStream {
        let started = Instant::now();
        let partial = response::empty(model);
        let setup = options
            .api_key
            .take()
            .filter(|key| !key.is_empty())
            .ok_or_else(|| format!("No API key provided for provider \"{}\"", model.provider))
            .and_then(|key| {
                let url = request::endpoint(model, pi.debug)?;
                let payload = request::payload(model, context, &options)?;
                Ok((key, url, payload))
            });
        let model = model.clone();
        let (sender, stream) = AssistantMessageEventStream::channel();
        tokio::spawn(async move {
            let result: Result<AssistantMessage, http::Failure> = async {
                let (key, url, mut payload) = setup?;
                if let Some(hook) = &options.on_payload
                    && let Some(replacement) = hook(payload.clone(), model.clone()).await?
                {
                    payload = replacement;
                }
                let response = http::open(&model, &options, url, &key, payload).await?;
                sse::consume(response, &model, &options, &sender, partial)
                    .await
                    .map_err(Into::into)
            }
            .await;
            let mut message = result.unwrap_or_else(|failure| {
                let mut output = response::empty(&model);
                output.stop_reason = if options.signal.is_cancelled() {
                    StopReason::Aborted
                } else {
                    StopReason::Error
                };
                output.error_message = Some(failure.message);
                if output.stop_reason == StopReason::Error {
                    output.diagnostics = failure.diagnostic.map(|diagnostic| vec![diagnostic]);
                }
                output.convert_text()
            });
            message.duration_ms = Some((started.elapsed().as_secs_f64() * 1_000.).round() as u64);
            let reason = message.stop_reason;
            if matches!(reason, StopReason::Error | StopReason::Aborted) {
                sender.push(Event::Error {
                    reason,
                    error: message,
                });
            } else {
                sender.push(Event::Done { reason, message });
            }
        });
        stream
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
