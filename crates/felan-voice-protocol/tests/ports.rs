use async_trait::async_trait;
use felan_voice_protocol::*;
use futures::future::BoxFuture;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[tokio::test]
async fn cancellation_before_and_after_subscription() {
    let cancellation = Cancellation::new();
    cancellation.cancel();
    cancellation.cancelled().await;
    assert!(cancellation.is_cancelled());
    let cancellation = Cancellation::new();
    let clone = cancellation.clone();
    let waiter = tokio::spawn(async move {
        clone.cancelled().await;
    });
    tokio::task::yield_now().await;
    cancellation.cancel();
    waiter.await.unwrap();
    assert!(cancellation.is_cancelled());
}

#[test]
fn dropping_subscription_removes_listener_once() {
    let removed = Arc::new(AtomicUsize::new(0));
    let counter = removed.clone();
    let subscription = Subscription::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(removed.load(Ordering::SeqCst), 0);
    drop(subscription);
    assert_eq!(removed.load(Ordering::SeqCst), 1);
    drop(Subscription::empty());
}

#[derive(Default)]
struct Peer {
    events: Arc<Mutex<Option<Listener<AudioPeerEvent>>>>,
    muted: Mutex<Vec<bool>>,
}
#[async_trait]
impl AudioPeer for Peer {
    async fn create_offer(&self, options: AudioOfferOptions) -> VoiceResult<String> {
        self.set_input_muted(options.input_muted.unwrap_or(false));
        Ok("offer".into())
    }
    async fn apply_answer(&self, sdp: &str) -> VoiceResult<()> {
        assert_eq!(sdp, "answer");
        if let Some(listener) = self.events.lock().unwrap().clone() {
            listener(AudioPeerEvent::State(AudioPeerState::Connected));
        }
        Ok(())
    }
    fn set_input_muted(&self, muted: bool) {
        self.muted.lock().unwrap().push(muted);
    }
    fn set_speaker_suppressed(&self, _: bool) {}
    fn send(&self, _: &felan_protocol::JsonValue) {}
    fn on_event(&self, listener: Listener<AudioPeerEvent>) -> Subscription {
        *self.events.lock().unwrap() = Some(listener);
        let events = self.events.clone();
        Subscription::new(move || {
            events.lock().unwrap().take();
        })
    }
    async fn close(&self) -> VoiceResult<()> {
        Ok(())
    }
}
struct Factory(Arc<Peer>);
#[async_trait]
impl MediaFactory for Factory {
    async fn create_peer(&self) -> VoiceResult<Arc<dyn AudioPeer>> {
        Ok(self.0.clone())
    }
}
#[tokio::test]
async fn scripted_peer_supports_offer_state_and_unsubscription() {
    let native = Arc::new(Peer::default());
    let factory: Arc<dyn MediaFactory> = Arc::new(Factory(native.clone()));
    let peer = factory.create_peer().await.unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let received = events.clone();
    let subscription = peer.on_event(Arc::new(move |e| {
        received.lock().unwrap().push(e);
    }));
    assert_eq!(
        peer.create_offer(AudioOfferOptions {
            input_muted: Some(true)
        })
        .await
        .unwrap(),
        "offer"
    );
    peer.apply_answer("answer").await.unwrap();
    assert_eq!(
        *events.lock().unwrap(),
        vec![AudioPeerEvent::State(AudioPeerState::Connected)]
    );
    assert_eq!(*native.muted.lock().unwrap(), vec![true]);
    drop(subscription);
    assert!(native.events.lock().unwrap().is_none());
    peer.close().await.unwrap();
}

struct ImmediateClock(Duration);
impl Clock for ImmediateClock {
    fn now(&self) -> Duration {
        self.0
    }
    fn sleep_until(&self, deadline: Duration) -> BoxFuture<'static, ()> {
        assert!(deadline >= self.0);
        Box::pin(async {})
    }
}
#[tokio::test]
async fn scripted_clock_has_one_monotonic_origin() {
    let clock: Arc<dyn Clock> = Arc::new(ImmediateClock(Duration::from_secs(5)));
    clock
        .sleep_until(clock.now() + Duration::from_secs(1))
        .await;
}

#[test]
fn all_ports_are_object_safe() {
    fn accepts(
        _: Option<&dyn VoiceSessions>,
        _: Option<&dyn VoiceBroker>,
        _: Option<&dyn AudioPeer>,
        _: Option<&dyn MediaFactory>,
        _: Option<&dyn KeyMonitor>,
        _: Option<&dyn Clock>,
        _: Option<&dyn VoiceEngineHandle>,
    ) {
    }
    accepts(None, None, None, None, None, None, None);
}

#[tokio::test]
async fn cancellation_keeps_the_first_reason_for_all_waiters() {
    let cancel = Cancellation::new();
    assert_eq!(cancel.reason(), None);
    let waiter = cancel.clone();
    let task = tokio::spawn(async move {
        waiter.cancelled().await;
        waiter.reason()
    });
    cancel.cancel_with_reason("Call ended");
    cancel.cancel_with_reason("Later reason");
    cancel.cancel();
    assert_eq!(task.await.unwrap().as_deref(), Some("Call ended"));
    cancel.cancelled().await;
    assert_eq!(cancel.reason().as_deref(), Some("Call ended"));
    let default = Cancellation::new();
    default.cancel();
    assert_eq!(
        default.reason().as_deref(),
        Some("This operation was aborted")
    );
}
