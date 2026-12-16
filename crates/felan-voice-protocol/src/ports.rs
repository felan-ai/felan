use crate::types::*;
use async_trait::async_trait;
use futures::future::BoxFuture;
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

pub type VoiceResult<T> = Result<T, VoiceError>;
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct VoiceError(pub String);
pub type Listener<T> = Arc<dyn Fn(T) + Send + Sync>;

#[must_use = "Dropping the subscription removes its listener."]
pub struct Subscription(Option<Box<dyn FnOnce() + Send + Sync>>);
impl Subscription {
    pub fn new(unsubscribe: impl FnOnce() + Send + Sync + 'static) -> Self {
        Self(Some(Box::new(unsubscribe)))
    }
    pub fn empty() -> Self {
        Self(None)
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(unsubscribe) = self.0.take() {
            unsubscribe();
        }
    }
}

#[derive(Clone, Debug)]
pub struct Cancellation(Arc<watch::Sender<Option<Arc<str>>>>);
impl Default for Cancellation {
    fn default() -> Self {
        Self(Arc::new(watch::channel(None).0))
    }
}
impl Cancellation {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.cancel_with_reason("This operation was aborted");
    }
    pub fn cancel_with_reason(&self, reason: impl Into<String>) {
        let reason: Arc<str> = Arc::from(reason.into());
        self.0.send_if_modified(|value| {
            if value.is_some() {
                return false;
            }
            *value = Some(reason);
            true
        });
    }
    pub fn reason(&self) -> Option<Arc<str>> {
        self.0.borrow().clone()
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.borrow().is_some()
    }
    pub async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        let _ = receiver.wait_for(Option::is_some).await;
    }
}

#[async_trait]
pub trait VoiceSessions: Send + Sync {
    fn tools(&self) -> Arc<[VoiceToolDefinition]>;
    /// Tool failures are returned as output text, not as transport errors.
    async fn execute(
        &self,
        call: VoiceToolCall,
        cancel: Cancellation,
        transcript: &[VoiceTranscriptLine],
    ) -> String;
    fn focus(&self) -> Option<String>;
    async fn focus_context(&self, cancel: Cancellation) -> VoiceResult<Option<VoiceFocusContext>>;
    fn set_focus(&self, session: Option<String>);
    fn snapshot(&self) -> Arc<[VoiceSessionSummary]>;
    fn on_change(&self, listener: Listener<()>) -> Subscription;
    fn on_announcement(&self, listener: Listener<VoiceAnnouncement>) -> Subscription;
    fn on_progress(&self, listener: Listener<VoiceProgress>) -> Subscription;
    fn delivered(&self, id: &str);
    async fn start(&self) -> VoiceResult<()>;
    async fn close(&self) -> VoiceResult<()>;
}
#[async_trait]
pub trait VoiceBroker: Send + Sync {
    async fn connect(
        &self,
        request: VoiceConnectRequest,
        cancel: Cancellation,
    ) -> VoiceResult<VoiceConnectResult>;
    async fn route(
        &self,
        request: VoiceRouteRequest,
        cancel: Cancellation,
    ) -> VoiceResult<VoiceRouteResult>;
}
#[async_trait]
pub trait AudioPeer: Send + Sync {
    async fn create_offer(&self, options: AudioOfferOptions) -> VoiceResult<String>;
    async fn apply_answer(&self, sdp: &str) -> VoiceResult<()>;
    fn set_input_muted(&self, muted: bool);
    fn set_speaker_suppressed(&self, suppressed: bool);
    fn send(&self, event: &felan_protocol::JsonValue);
    fn on_event(&self, listener: Listener<AudioPeerEvent>) -> Subscription;
    async fn close(&self) -> VoiceResult<()>;
}
#[async_trait]
pub trait MediaFactory: Send + Sync {
    async fn create_peer(&self) -> VoiceResult<Arc<dyn AudioPeer>>;
}
#[async_trait]
pub trait KeyMonitor: Send + Sync {
    fn status(&self) -> Option<KeyMonitorStatus>;
    fn arm(&self, armed: bool);
    fn on_event(&self, listener: Listener<KeyMonitorEvent>) -> Subscription;
    async fn close(&self) -> VoiceResult<()>;
}
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
    fn sleep_until(&self, deadline: Duration) -> BoxFuture<'static, ()>;
}
#[async_trait]
pub trait VoiceEngineHandle: Send + Sync {
    fn status(&self) -> Arc<VoiceStatus>;
    fn on_status(&self, listener: Listener<Arc<VoiceStatus>>) -> Subscription;
    fn dispatch(&self, command: VoiceCommand);
    async fn close(&self) -> VoiceResult<()>;
}
