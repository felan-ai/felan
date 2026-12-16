use async_trait::async_trait;
use felan_voice_media::driver::{HelperCommand, ProcessKeyMonitor};
use felan_voice_protocol::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::{mpsc, oneshot};

type KeyFactory = Arc<
    dyn Fn() -> futures::future::BoxFuture<'static, VoiceResult<Arc<dyn KeyMonitor>>> + Send + Sync,
>;
type KeyListeners = Arc<Mutex<Vec<(usize, Listener<KeyMonitorEvent>)>>>;
enum Command {
    Arm(bool),
    Enable(bool),
    Close(oneshot::Sender<VoiceResult<()>>),
}
pub struct RestartableKeys {
    tx: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<Option<KeyMonitorStatus>>>,
    listeners: KeyListeners,
    next: AtomicUsize,
    enabled: AtomicBool,
}
impl RestartableKeys {
    pub fn new(command: HelperCommand, enabled: bool) -> Self {
        Self::with_factory(
            Arc::new(move || {
                let command = command.clone();
                Box::pin(async move {
                    Ok(Arc::new(ProcessKeyMonitor::start(command).await?) as Arc<dyn KeyMonitor>)
                })
            }),
            enabled,
        )
    }
    fn with_factory(factory: KeyFactory, enabled: bool) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let status = Arc::new(Mutex::new(None));
        let current = status.clone();
        let listeners: KeyListeners = Arc::new(Mutex::new(Vec::new()));
        let callbacks = listeners.clone();
        tokio::spawn(async move {
            let mut monitor: Option<Arc<dyn KeyMonitor>> = None;
            let mut subscription = None;
            let mut enabled = enabled;
            let mut armed = false;
            while let Some(action) = rx.recv().await {
                match action {
                    Command::Close(done) => {
                        subscription.take();
                        let result = if let Some(keys) = monitor.take() {
                            keys.close().await
                        } else {
                            Ok(())
                        };
                        *current.lock().unwrap() = None;
                        let _ = done.send(result);
                        continue;
                    }
                    Command::Enable(value) => enabled = value,
                    Command::Arm(value) => armed = value,
                }
                if !enabled {
                    subscription.take();
                    if let Some(keys) = monitor.take() {
                        let _ = keys.close().await;
                    }
                    *current.lock().unwrap() = None;
                    continue;
                }
                if monitor.is_none() {
                    match factory().await {
                        Ok(keys) => {
                            let state = current.clone();
                            let listeners = callbacks.clone();
                            subscription = Some(keys.on_event(Arc::new(move |event| {
                                publish(&state, &listeners, event)
                            })));
                            if let Some(status) = keys.status() {
                                publish(&current, &callbacks, KeyMonitorEvent::Status(status));
                            }
                            monitor = Some(keys);
                        }
                        Err(error) => {
                            publish(
                                &current,
                                &callbacks,
                                KeyMonitorEvent::Status(KeyMonitorStatus::Unavailable {
                                    reason: KeyUnavailableReason::Failed,
                                    message: error.0,
                                }),
                            );
                            continue;
                        }
                    }
                }
                if let Some(keys) = &monitor {
                    keys.arm(armed);
                }
            }
            drop(subscription);
            if let Some(keys) = monitor {
                let _ = keys.close().await;
            }
        });
        Self {
            tx,
            status,
            listeners,
            next: AtomicUsize::new(0),
            enabled: AtomicBool::new(enabled),
        }
    }
    pub fn set_enabled(&self, enabled: bool) {
        if self.enabled.swap(enabled, Ordering::AcqRel) != enabled {
            let _ = self.tx.send(Command::Enable(enabled));
        }
    }
}
fn publish(
    status: &Mutex<Option<KeyMonitorStatus>>,
    listeners: &KeyListeners,
    event: KeyMonitorEvent,
) {
    if let KeyMonitorEvent::Status(value) = &event {
        *status.lock().unwrap() = Some(value.clone());
    }
    let listeners: Vec<_> = listeners
        .lock()
        .unwrap()
        .iter()
        .map(|(_, f)| f.clone())
        .collect();
    for listener in listeners {
        let event = event.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(event)));
    }
}
#[async_trait]
impl KeyMonitor for RestartableKeys {
    fn status(&self) -> Option<KeyMonitorStatus> {
        self.status.lock().unwrap().clone()
    }
    fn arm(&self, armed: bool) {
        let _ = self.tx.send(Command::Arm(armed));
    }
    fn on_event(&self, listener: Listener<KeyMonitorEvent>) -> Subscription {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.listeners.lock().unwrap().push((id, listener));
        let listeners = self.listeners.clone();
        Subscription::new(move || listeners.lock().unwrap().retain(|(key, _)| *key != id))
    }
    async fn close(&self) -> VoiceResult<()> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(Command::Close(tx)).is_err() {
            return Ok(());
        }
        rx.await.unwrap_or(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct FakeKeys {
        effects: mpsc::UnboundedSender<String>,
        id: usize,
    }
    #[async_trait]
    impl KeyMonitor for FakeKeys {
        fn status(&self) -> Option<KeyMonitorStatus> {
            Some(KeyMonitorStatus::Available)
        }
        fn arm(&self, armed: bool) {
            let _ = self.effects.send(format!("arm {} {armed}", self.id));
        }
        fn on_event(&self, _: Listener<KeyMonitorEvent>) -> Subscription {
            Subscription::empty()
        }
        async fn close(&self) -> VoiceResult<()> {
            let _ = self.effects.send(format!("close {}", self.id));
            Ok(())
        }
    }
    async fn effect(rx: &mut mpsc::UnboundedReceiver<String>, expected: &str) {
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
                .await
                .unwrap()
                .as_deref(),
            Some(expected)
        );
    }
    #[tokio::test]
    async fn closed_key_monitor_restarts_and_disabled_focus_does_not_start_it() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let next = Arc::new(AtomicUsize::new(0));
        let keys = RestartableKeys::with_factory(
            Arc::new(move || {
                let id = next.fetch_add(1, Ordering::Relaxed);
                let tx = tx.clone();
                Box::pin(async move {
                    tx.send(format!("start {id}")).unwrap();
                    Ok(Arc::new(FakeKeys { effects: tx, id }) as Arc<dyn KeyMonitor>)
                })
            }),
            false,
        );
        keys.arm(false);
        keys.close().await.unwrap();
        assert!(rx.try_recv().is_err());
        keys.set_enabled(true);
        effect(&mut rx, "start 0").await;
        effect(&mut rx, "arm 0 false").await;
        keys.arm(true);
        effect(&mut rx, "arm 0 true").await;
        keys.close().await.unwrap();
        effect(&mut rx, "close 0").await;
        keys.arm(false);
        effect(&mut rx, "start 1").await;
        effect(&mut rx, "arm 1 false").await;
        keys.set_enabled(false);
        effect(&mut rx, "close 1").await;
        keys.arm(true);
        keys.arm(false);
        keys.close().await.unwrap();
        assert!(rx.try_recv().is_err());
        keys.set_enabled(true);
        effect(&mut rx, "start 2").await;
        effect(&mut rx, "arm 2 false").await;
        keys.close().await.unwrap();
        effect(&mut rx, "close 2").await;
    }
}
