use super::*;
use async_trait::async_trait;
use felan_voice_protocol::{Cancellation, Clock, VoiceSessions, VoiceToolCall};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
    time::Duration,
};
use tokio::sync::{Notify, mpsc, oneshot};

struct ProbeIo {
    events: mpsc::UnboundedSender<String>,
    snapshot: Mutex<Arc<Value>>,
    bound: AtomicBool,
    hold_prompt: bool,
    release: Notify,
    fail_list: AtomicBool,
}
impl ProbeIo {
    fn new(active: bool, hold_prompt: bool) -> (Arc<Self>, mpsc::UnboundedReceiver<String>) {
        let (events, received) = mpsc::unbounded_channel();
        let source = felan_json::parse(include_str!("session-cases.json")).unwrap();
        let mut snapshot = source["cases"][0]["initial"]["sessions"][0]["snapshot"].clone();
        if active {
            snapshot["run"] = json!({"id":"working","state":"running"});
        }
        (
            Arc::new(Self {
                events,
                snapshot: Mutex::new(Arc::new(snapshot)),
                bound: AtomicBool::new(false),
                hold_prompt,
                release: Notify::new(),
                fail_list: AtomicBool::new(false),
            }),
            received,
        )
    }
}
#[async_trait]
impl SessionIo for ProbeIo {
    async fn request(
        &self,
        op: &str,
        params: Value,
        _session: Option<&str>,
    ) -> Result<Arc<Value>, ToolError> {
        self.events.send(op.into()).unwrap();
        let result = match op {
            "sessions.list" => {
                if self.fail_list.load(Ordering::SeqCst) {
                    return Err(ToolError::transport());
                }
                let mut entry = (**self.snapshot.lock().unwrap()).clone();
                entry["lastActivity"] = json!(1);
                json!({"entries":[entry]})
            }
            "sessions.create" => json!({"sessionId":"created"}),
            "prompt" => {
                assert!(params["text"].is_string());
                if self.hold_prompt {
                    self.release.notified().await;
                }
                json!({"runId":"new-run"})
            }
            "session.history" => self.snapshot.lock().unwrap()["history"].clone(),
            _ => json!({}),
        };
        Ok(Arc::new(json!({"outcome":"accepted","result":result})))
    }
    async fn attach(&self, session: &str) -> Result<Arc<Value>, ToolError> {
        self.events.send("attach".into()).unwrap();
        assert!(!self.bound.swap(true, Ordering::SeqCst));
        let mut snapshot = (**self.snapshot.lock().unwrap()).clone();
        snapshot["session"] = json!(session);
        snapshot["root"] = json!(session);
        let snapshot = Arc::new(snapshot);
        *self.snapshot.lock().unwrap() = snapshot.clone();
        Ok(Arc::new(
            json!({"outcome":"accepted","result":{"snapshot":snapshot.as_ref()}}),
        ))
    }
    async fn detach(&self, _session: &str) -> Result<Arc<Value>, ToolError> {
        self.events.send("detach".into()).unwrap();
        assert!(self.bound.swap(false, Ordering::SeqCst));
        Ok(Arc::new(json!({"outcome":"accepted","result":{}})))
    }
    fn snapshot(&self, _session: &str) -> Option<Attachment> {
        self.bound.load(Ordering::SeqCst).then(|| Attachment {
            live: true,
            snapshot: Some(self.snapshot.lock().unwrap().clone()),
        })
    }
}
struct ManualClock {
    now: AtomicU64,
    timers: mpsc::UnboundedSender<(Duration, oneshot::Sender<()>)>,
}
impl Clock for ManualClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.now.load(Ordering::SeqCst))
    }
    fn sleep_until(
        &self,
        deadline: Duration,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        let (send, receive) = oneshot::channel();
        self.timers.send((deadline, send)).unwrap();
        Box::pin(async move {
            let _ = receive.await;
        })
    }
}
fn options(io: Arc<ProbeIo>) -> SessionsOptions {
    let mut o = SessionsOptions::new(io, "/fixture");
    o.focus = Some("work".into());
    o
}
fn call(name: &str, args: Value) -> VoiceToolCall {
    VoiceToolCall {
        call_id: "call".into(),
        name: name.into(),
        arguments: felan_protocol::to_string(&args),
    }
}
fn pending<T>(future: Pin<&mut impl Future<Output = T>>) {
    assert!(matches!(
        future.poll(&mut Context::from_waker(Waker::noop())),
        Poll::Pending
    ));
}

#[tokio::test]
async fn scheduler_uses_2500_ms_after_completed_poll_and_stops_on_close() {
    let (io, mut events) = ProbeIo::new(true, false);
    let (timers, mut registered) = mpsc::unbounded_channel();
    let clock = Arc::new(ManualClock {
        now: AtomicU64::new(0),
        timers,
    });
    let mut o = options(io.clone());
    o.clock = clock.clone();
    let voice = Sessions::new(o);
    voice.start().await.unwrap();
    clock.now.store(2499, Ordering::SeqCst);
    assert_eq!(events.recv().await.as_deref(), Some("sessions.list"));
    assert_eq!(events.recv().await.as_deref(), Some("attach"));
    let (deadline, wake) = registered.recv().await.unwrap();
    assert_eq!(deadline, Duration::from_millis(2500));
    clock.now.store(2499, Ordering::SeqCst);
    assert!(events.try_recv().is_err());
    clock.now.store(2500, Ordering::SeqCst);
    wake.send(()).unwrap();
    assert_eq!(events.recv().await.as_deref(), Some("sessions.list"));
    let (next, mut wake) = registered.recv().await.unwrap();
    assert_eq!(next, Duration::from_millis(5000));
    voice.start().await.unwrap();
    assert!(events.try_recv().is_err());
    voice.close().await.unwrap();
    assert_eq!(events.recv().await.as_deref(), Some("detach"));
    wake.closed().await;
    assert!(!io.bound.load(Ordering::SeqCst));
    assert!(events.try_recv().is_err());
}
#[tokio::test]
async fn close_cancels_a_start_queued_behind_a_tool() {
    let (io, mut events) = ProbeIo::new(false, true);
    let voice = Sessions::new(options(io.clone()));
    let runner = voice.clone();
    let tool = tokio::spawn(async move {
        runner
            .execute(
                call("send_message", json!({"text":"Work"})),
                Cancellation::new(),
                &[],
            )
            .await
    });
    assert_eq!(events.recv().await.as_deref(), Some("attach"));
    assert_eq!(events.recv().await.as_deref(), Some("prompt"));
    let mut start = Box::pin(voice.start());
    pending(start.as_mut());
    let mut close = Box::pin(voice.close());
    pending(close.as_mut());
    io.release.notify_one();
    tool.await.unwrap();
    start.await.unwrap();
    close.await.unwrap();
    assert_eq!(events.recv().await.as_deref(), Some("detach"));
    assert!(events.try_recv().is_err());
}
#[tokio::test]
async fn a_tool_and_focus_read_share_one_ordered_lane() {
    let (io, mut events) = ProbeIo::new(false, true);
    let voice = Sessions::new(options(io.clone()));
    let runner = voice.clone();
    let tool = tokio::spawn(async move {
        runner
            .execute(
                call("send_message", json!({"text":"Work"})),
                Cancellation::new(),
                &[],
            )
            .await
    });
    assert_eq!(events.recv().await.as_deref(), Some("attach"));
    assert_eq!(events.recv().await.as_deref(), Some("prompt"));
    let cancel = Cancellation::new();
    let mut read = Box::pin(voice.focus_context(cancel));
    pending(read.as_mut());
    assert!(events.try_recv().is_err());
    io.release.notify_one();
    tool.await.unwrap();
    read.await.unwrap();
    for expected in ["detach", "attach", "session.history", "detach"] {
        assert_eq!(events.recv().await.as_deref(), Some(expected));
    }
    voice.close().await.unwrap();
}
#[tokio::test]
async fn creating_a_session_publishes_focus_before_its_first_prompt_finishes() {
    let (io, mut events) = ProbeIo::new(false, true);
    let voice = Sessions::new(options(io.clone()));
    let runner = voice.clone();
    let tool = tokio::spawn(async move {
        runner
            .execute(
                call("create_session", json!({"text":"Work","cwd":"/fixture"})),
                Cancellation::new(),
                &[],
            )
            .await
    });
    for expected in ["sessions.create", "attach", "prompt"] {
        assert_eq!(events.recv().await.as_deref(), Some(expected));
    }
    assert_eq!(voice.focus().as_deref(), Some("created"));
    io.release.notify_one();
    tool.await.unwrap();
    assert_eq!(events.recv().await.as_deref(), Some("detach"));
    voice.close().await.unwrap();
}
#[tokio::test]
async fn failed_poll_preserves_the_last_successful_snapshot() {
    let (io, _events) = ProbeIo::new(false, false);
    let voice = Sessions::new(options(io.clone()));
    voice.start().await.unwrap();
    let snapshot = voice.snapshot();
    assert_eq!(snapshot.len(), 1);
    io.fail_list.store(true, Ordering::SeqCst);
    assert!(voice.poll(Cancellation::new()).await.is_err());
    assert!(Arc::ptr_eq(&snapshot, &voice.snapshot()));
    voice.close().await.unwrap();
}
#[tokio::test]
async fn observers_cannot_interrupt_operations_and_unsubscribe_on_drop() {
    let (io, _events) = ProbeIo::new(false, false);
    let voice = Sessions::new(options(io));
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let first = voice.on_change(Arc::new(|_| panic!("observer panic")));
    let second = voice.on_change(Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    voice.set_focus(Some("other".into()));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    drop(first);
    drop(second);
    voice.set_focus(None);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    voice.close().await.unwrap();
}
#[tokio::test(start_paused = true)]
async fn tokio_clock_uses_the_controlled_runtime_clock() {
    let clock = sessions::TokioClock::default();
    let sleeper = clock.sleep_until(Duration::from_millis(2500));
    tokio::pin!(sleeper);
    pending(sleeper.as_mut());
    tokio::time::advance(Duration::from_millis(2499)).await;
    pending(sleeper.as_mut());
    tokio::time::advance(Duration::from_millis(1)).await;
    sleeper.await;
    assert_eq!(clock.now(), Duration::from_millis(2500));
}
#[tokio::test]
async fn cancellation_during_progress_stops_the_remaining_observers() {
    let (io, _events) = ProbeIo::new(true, false);
    let source = felan_json::parse(include_str!("session-cases.json")).unwrap();
    *io.snapshot.lock().unwrap() =
        Arc::new(source["cases"][29]["initial"]["sessions"][0]["snapshot"].clone());
    let voice = Sessions::new(options(io));
    let cancel = Cancellation::new();
    let abort = cancel.clone();
    let first = voice.on_progress(Arc::new(move |_| abort.cancel()));
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let second = voice.on_progress(Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    let update = voice.poll(cancel.clone()).await.unwrap();
    assert_eq!(update.progress.len(), 1);
    assert!(cancel.is_cancelled());
    assert_eq!(count.load(Ordering::SeqCst), 0);
    drop((first, second));
    voice.close().await.unwrap();
}
#[tokio::test]
async fn removing_an_observer_during_notification_takes_effect_immediately() {
    let (io, _events) = ProbeIo::new(false, false);
    let voice = Sessions::new(options(io));
    let second = Arc::new(Mutex::new(None));
    let remove = second.clone();
    let first = voice.on_change(Arc::new(move |_| {
        remove.lock().unwrap().take();
    }));
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    *second.lock().unwrap() = Some(voice.on_change(Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    })));
    voice.set_focus(None);
    assert_eq!(count.load(Ordering::SeqCst), 0);
    drop(first);
    voice.close().await.unwrap();
}
