use crate::{
    AssistantMessage, AssistantMessageEvent, CancellationToken, Context, JsonObject, Model,
};
use futures::{Stream, future::BoxFuture};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;
use std::{
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
};
use tokio::sync::{mpsc, watch};

pub type PayloadHook =
    Arc<dyn Fn(Value, Model) -> BoxFuture<'static, Result<Option<Value>, String>> + Send + Sync>;
pub type ProviderHeaders = IndexMap<String, Option<String>>;
pub type HeadersHook = Arc<
    dyn Fn(ProviderHeaders, Model) -> BoxFuture<'static, Result<ProviderHeaders, String>>
        + Send
        + Sync,
>;
pub type ResponseHook = Arc<
    dyn Fn(u16, IndexMap<String, String>, Model) -> BoxFuture<'static, Result<(), String>>
        + Send
        + Sync,
>;
pub type ChunkHook =
    Arc<dyn Fn(Value, Model) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
#[derive(Default, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StreamOptions {
    pub api_key: Option<String>,
    pub headers: ProviderHeaders,
    pub env: IndexMap<String, String>,
    pub identity: Value,
    pub session_id: Option<String>,
    pub cache_retention: Option<String>,
    pub max_tokens: Option<f64>,
    pub temperature: Option<f64>,
    pub reasoning: Option<String>,
    pub reasoning_effort: Option<String>,
    pub thinking_budgets: IndexMap<String, f64>,
    pub tool_choice: Option<Value>,
    pub sampling_params: Option<JsonObject>,
    pub transport: Option<String>,
    pub service_tier: Option<String>,
    pub text_verbosity: Option<String>,
    pub metadata: Option<Value>,
    pub disable_continuation: bool,
    pub timeout_ms: Option<u64>,
    pub max_retries: Option<u32>,
    pub max_retry_delay_ms: Option<u64>,
    #[serde(skip)]
    pub signal: CancellationToken,
    #[serde(skip)]
    pub http_client: Option<reqwest::Client>,
    #[serde(skip)]
    pub on_payload: Option<PayloadHook>,
    #[serde(skip)]
    pub on_headers: Option<HeadersHook>,
    #[serde(skip)]
    pub on_response: Option<ResponseHook>,
    #[serde(skip)]
    pub on_provider_stream_event: Option<ChunkHook>,
}

pub trait StreamFn: Send + Sync {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String>;
}

static DEFAULT_STREAM: std::sync::RwLock<Option<Arc<dyn StreamFn>>> = std::sync::RwLock::new(None);

pub fn set_default_stream_fn(stream: Option<Arc<dyn StreamFn>>) {
    *DEFAULT_STREAM
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = stream;
}

pub fn get_default_stream_fn() -> Result<Arc<dyn StreamFn>, String> {
    DEFAULT_STREAM.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone().ok_or_else(||
        "No default stream function configured. Pass streamFn explicitly or call setDefaultStreamFn().".into())
}

pub struct AssistantMessageEventStream {
    terminal: bool,
    events: mpsc::UnboundedReceiver<AssistantMessageEvent>,
    result: watch::Receiver<Option<AssistantMessage>>,
}
pub struct EventSender {
    events: mpsc::UnboundedSender<AssistantMessageEvent>,
    result: watch::Sender<Option<AssistantMessage>>,
}
impl AssistantMessageEventStream {
    pub fn channel() -> (EventSender, Self) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (result, subscriber) = watch::channel(None);
        (
            EventSender { events: tx, result },
            Self {
                terminal: false,
                events: rx,
                result: subscriber,
            },
        )
    }
    pub async fn result(&self) -> Result<AssistantMessage, String> {
        let mut sub = self.result.clone();
        let result = sub
            .wait_for(|v| v.is_some())
            .await
            .map_err(|_| "Model stream closed without a final message")?;
        result
            .clone()
            .ok_or_else(|| "Model stream closed without a final message".into())
    }
}
impl Stream for AssistantMessageEventStream {
    type Item = AssistantMessageEvent;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        if self.terminal {
            return Poll::Ready(None);
        }
        let event = self.events.poll_recv(cx);
        self.terminal = matches!(
            event,
            Poll::Ready(Some(
                AssistantMessageEvent::Done { .. } | AssistantMessageEvent::Error { .. }
            ))
        );
        event
    }
}
impl EventSender {
    pub fn push(&self, event: AssistantMessageEvent) {
        if self.result.borrow().is_some() {
            return;
        }
        match &event {
            AssistantMessageEvent::Done { message, .. }
            | AssistantMessageEvent::Error { error: message, .. } => {
                self.result.send_replace(Some(message.clone()));
            }
            _ => {}
        }
        let _ = self.events.send(event);
    }
}
