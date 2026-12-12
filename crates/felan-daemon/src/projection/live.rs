use super::*;
use felan_engine::{AgentSession, SessionEvent};
use std::sync::Mutex;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

impl SessionView {
    pub fn from_engine(engine: &AgentSession, catalog: Arc<Value>) -> Self {
        let (model, thinking) = engine.model_selection();
        let mut view = Self {
            catalog,
            model: model
                .map(|m| json!({"provider":m.provider,"id":m.id}))
                .unwrap_or_default(),
            thinking: json!(thinking),
            idle: engine.is_idle(),
            pending_count: engine.queue_len(),
            ..Default::default()
        };
        engine.read_transcript(|t| view.read_transcript(t));
        view
    }
}
pub type ViewReader = Arc<dyn Fn(&AgentSession) -> Result<SessionView> + Send + Sync>;
struct Bound {
    engine: Arc<AgentSession>,
    store: Arc<Mutex<ControlStore>>,
    view: ViewReader,
    state: Mutex<SessionProjection>,
    timer: watch::Sender<Option<Instant>>,
    out: mpsc::UnboundedSender<Result<Value>>,
}
impl Bound {
    fn apply<T>(&self, f: impl FnOnce(&mut SessionProjection) -> Result<T>) -> Result<T> {
        let mut state = self.state.lock().unwrap();
        let before = state.deadline;
        let r = f(&mut state);
        for frame in state.frames.drain(..) {
            let _ = self.out.send(Ok(frame));
        }
        if state.deadline != before {
            self.timer.send_replace(state.deadline);
        }
        r
    }
    fn event(&self, event: &Value) -> Result<()> {
        self.apply(|p| {
            if p.disposed {
                return Ok(());
            }
            if event["type"] == "queue_update" {
                p.check_native_queue(event)
            }
            let needs_view = matches!(
                s(&event["type"]),
                "message_start" | "tool_execution_start" | "compaction_end" | "agent_settled"
            );
            let v = if needs_view {
                (self.view)(&self.engine)?
            } else {
                SessionView::default()
            };
            p.receive(event, &v, &mut self.store.lock().unwrap())
        })
    }
}
pub struct LiveProjection {
    bound: Arc<Bound>,
    subscription: u64,
    worker: JoinHandle<()>,
}
impl LiveProjection {
    pub fn bind(
        id: &str,
        engine: Arc<AgentSession>,
        store: Arc<Mutex<ControlStore>>,
        view: ViewReader,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Result<Value>>)> {
        let p = SessionProjection::new(id, &view(&engine)?, &mut store.lock().unwrap())?;
        let (timer, mut rx) = watch::channel(p.deadline);
        let (out, frames) = mpsc::unbounded_channel();
        let bound = Arc::new(Bound {
            engine: engine.clone(),
            store,
            view,
            timer,
            out,
            state: Mutex::new(p),
        });
        let weak = Arc::downgrade(&bound);
        let subscription = engine.subscribe_events(Arc::new(move |event| {
            let Some(b) = weak.upgrade() else { return };
            let result = match event {
                SessionEvent::Json(event) => b.event(event),
                SessionEvent::MessageUpdate { message, event } => {
                    b.apply(|p| p.receive_update(message, event, &b.store))
                }
            };
            if let Err(error) = result {
                let _ = b.out.send(Err(error));
            }
        }));
        let weak = Arc::downgrade(&bound);
        let worker = tokio::spawn(async move {
            loop {
                let deadline = *rx.borrow_and_update();
                let Some(deadline) = deadline else {
                    if rx.changed().await.is_err() {
                        break;
                    }
                    continue;
                };
                tokio::select! {
                    biased;
                    changed = rx.changed() => { if changed.is_err() { break; } }
                    _ = tokio::time::sleep_until(deadline.into()) => {
                        let Some(b) = weak.upgrade() else { break; };
                        let result = b.apply(|p| {
                            if p.deadline == Some(deadline) {
                                p.deadline = None;
                                let view = (b.view)(&b.engine)?;
                                // Report catalog errors after the earlier refresh changes, as in a direct refresh.
                                let catalog = SessionProjection::prepare_catalog(&view.catalog);
                                p.refresh_with_catalog(&view, &mut b.store.lock().unwrap(), Some(catalog))?;
                            }
                            Ok(())
                        });
                        if let Err(e) = result { let _ = b.out.send(Err(e)); }
                    }
                }
            }
        });
        Ok((
            Self {
                bound,
                subscription,
                worker,
            },
            frames,
        ))
    }
    pub fn with_state<T>(
        &self,
        apply: impl FnOnce(&mut SessionProjection, &SessionView, &mut ControlStore) -> Result<T>,
    ) -> Result<T> {
        let b = &self.bound;
        b.apply(|p| apply(p, &(b.view)(&b.engine)?, &mut b.store.lock().unwrap()))
    }
    pub(crate) fn clear_history_cache(&self) {
        self.bound.state.lock().unwrap().clear_history_cache();
    }
}
impl Drop for LiveProjection {
    fn drop(&mut self) {
        self.bound.engine.unsubscribe(self.subscription);
        self.bound.state.lock().unwrap().dispose();
        self.worker.abort();
    }
}
