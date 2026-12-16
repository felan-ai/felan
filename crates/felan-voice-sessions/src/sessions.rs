use crate::{
    SessionIo, cancelled,
    client::Attachments,
    tools::{self, ToolContext},
    watcher::{PollUpdate, SessionWatcher},
};
use async_trait::async_trait;
use felan_voice_protocol::{
    Cancellation, Clock, Listener, Subscription, VoiceAnnouncement, VoiceFocusContext,
    VoiceProgress, VoiceResult, VoiceSessionSummary, VoiceSessions, VoiceToolCall,
    VoiceToolDefinition, VoiceTranscriptLine,
};
use indexmap::IndexMap;
use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const VOICE_INTERACTION_KINDS: [felan_protocol::InteractionKind; 4] = [
    felan_protocol::InteractionKind::Select,
    felan_protocol::InteractionKind::Confirm,
    felan_protocol::InteractionKind::Input,
    felan_protocol::InteractionKind::Form,
];
pub struct TokioClock(tokio::time::Instant);
impl Default for TokioClock {
    fn default() -> Self {
        Self(tokio::time::Instant::now())
    }
}
impl Clock for TokioClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep_until(
        &self,
        deadline: Duration,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>> {
        let at = self.0 + deadline;
        Box::pin(tokio::time::sleep_until(at))
    }
}
pub struct SessionsOptions {
    pub io: Arc<dyn SessionIo>,
    pub cwd: String,
    pub focus: Option<String>,
    pub clock: Arc<dyn Clock>,
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
}
impl SessionsOptions {
    pub fn new(io: Arc<dyn SessionIo>, cwd: impl Into<String>) -> Self {
        Self {
            io,
            cwd: cwd.into(),
            focus: None,
            clock: Arc::new(TokioClock::default()),
            now: Arc::new(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs_f64()
                    * 1000.
            }),
        }
    }
}
struct Listeners<T> {
    next: u64,
    items: IndexMap<u64, Listener<T>>,
}
impl<T> Default for Listeners<T> {
    fn default() -> Self {
        Self {
            next: 0,
            items: IndexMap::new(),
        }
    }
}
struct Observers<T>(Arc<Mutex<Listeners<T>>>);
impl<T> Default for Observers<T> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Listeners::default())))
    }
}
impl<T: Clone + 'static> Observers<T> {
    fn subscribe(&self, listener: Listener<T>) -> Subscription {
        let mut listeners = self.0.lock().unwrap();
        let id = listeners.next;
        listeners.next += 1;
        listeners.items.insert(id, listener);
        let weak = Arc::downgrade(&self.0);
        Subscription::new(move || {
            if let Some(listeners) = weak.upgrade() {
                listeners.lock().unwrap().items.shift_remove(&id);
            }
        })
    }
    fn emit(&self, value: T) {
        self.emit_checked(value, None);
    }
    fn emit_checked(&self, value: T, cancel: Option<&Cancellation>) {
        let mut next = 0;
        loop {
            if cancel.is_some_and(Cancellation::is_cancelled) {
                break;
            }
            let item = self
                .0
                .lock()
                .unwrap()
                .items
                .iter()
                .find(|(id, _)| **id >= next)
                .map(|(id, listener)| (*id, listener.clone()));
            let Some((id, listener)) = item else {
                break;
            };
            next = id + 1;
            let _ = catch_unwind(AssertUnwindSafe(|| listener(value.clone())));
        }
    }
}
#[derive(Default)]
struct Lane {
    attachments: Attachments,
    watcher: SessionWatcher,
    full_framing: HashMap<String, f64>,
    question_reads: HashMap<String, String>,
}
struct State {
    focus: Option<String>,
    summaries: Arc<[VoiceSessionSummary]>,
    lifetime: Option<Cancellation>,
}
struct Inner {
    options: SessionsOptions,
    lane: tokio::sync::Mutex<Lane>,
    state: Mutex<State>,
    changes: Observers<()>,
    announcements: Observers<VoiceAnnouncement>,
    progress: Observers<VoiceProgress>,
    delivered: Mutex<Vec<String>>,
}
#[derive(Clone)]
pub struct Sessions(Arc<Inner>);
impl Sessions {
    pub fn new(options: SessionsOptions) -> Self {
        let focus = options.focus.clone();
        Self(Arc::new(Inner {
            options,
            lane: tokio::sync::Mutex::new(Lane::default()),
            state: Mutex::new(State {
                focus,
                summaries: Arc::new([]),
                lifetime: None,
            }),
            changes: Observers::default(),
            announcements: Observers::default(),
            progress: Observers::default(),
            delivered: Mutex::new(Vec::new()),
        }))
    }
    pub async fn poll(&self, cancel: Cancellation) -> Result<PollUpdate, crate::ToolError> {
        let mut lane = self.0.lane.lock().await;
        self.poll_locked(&mut lane, &cancel).await
    }
    async fn poll_locked(
        &self,
        lane: &mut Lane,
        cancel: &Cancellation,
    ) -> Result<PollUpdate, crate::ToolError> {
        cancelled(cancel)?;
        for id in self.0.delivered.lock().unwrap().drain(..) {
            lane.watcher.delivered(&id);
        }
        let focus = self.focus();
        let update = lane
            .watcher
            .poll(
                self.0.options.io.as_ref(),
                &mut lane.attachments,
                focus.as_deref(),
                cancel,
            )
            .await?;
        cancelled(cancel)?;
        let changed = {
            let mut state = self.0.state.lock().unwrap();
            if state.summaries.as_ref() != update.sessions {
                state.summaries = update.sessions.clone().into();
                true
            } else {
                false
            }
        };
        if changed {
            self.0.changes.emit(());
        }
        for item in &update.progress {
            if cancel.is_cancelled() {
                break;
            }
            self.0.progress.emit_checked(item.clone(), Some(cancel));
        }
        for item in &update.announcements {
            if cancel.is_cancelled() {
                break;
            }
            self.0
                .announcements
                .emit_checked(item.clone(), Some(cancel));
        }
        Ok(update)
    }
    async fn cleanup(&self, lane: &mut Lane) {
        let live = self.0.state.lock().unwrap().lifetime.is_some();
        for id in lane.attachments.ids() {
            if !live || !lane.watcher.keep(self.0.options.io.as_ref(), &id) {
                lane.attachments
                    .detach(self.0.options.io.as_ref(), &id)
                    .await;
            }
        }
    }
    fn schedule(weak: Weak<Inner>, clock: Arc<dyn Clock>, cancel: Cancellation) {
        let mut deadline = clock.now() + Duration::from_millis(2500);
        tokio::spawn(async move {
            loop {
                tokio::select! {biased;_=cancel.cancelled()=>break,()=clock.sleep_until(deadline)=>{}}
                let Some(inner) = weak.upgrade() else { break };
                let sessions = Sessions(inner);
                let _ = sessions.poll(cancel.clone()).await;
                deadline = clock.now() + Duration::from_millis(2500);
            }
        });
    }
}
#[async_trait]
impl VoiceSessions for Sessions {
    fn tools(&self) -> Arc<[VoiceToolDefinition]> {
        tools::tools()
    }
    async fn execute(
        &self,
        call: VoiceToolCall,
        cancel: Cancellation,
        transcript: &[VoiceTranscriptLine],
    ) -> String {
        let mut lane = self.0.lane.lock().await;
        let initial = self.focus();
        let running = self.0.state.lock().unwrap().lifetime.is_some();
        let Lane {
            attachments,
            watcher,
            full_framing,
            question_reads,
        } = &mut *lane;
        let set_focus = |focus| self.set_focus(focus);
        let mut context = ToolContext {
            io: self.0.options.io.as_ref(),
            attachments,
            cwd: &self.0.options.cwd,
            full_framing,
            question_reads,
            now: self.0.options.now.as_ref(),
            transcript,
            focus: initial.clone(),
            focus_changed: Some(&set_focus),
            watcher: running.then_some(watcher),
        };
        let result = tools::execute_tool(&mut context, &call, &cancel).await;
        self.cleanup(&mut lane).await;
        felan_protocol::to_string(&result.unwrap_or_else(|e| e.output(&cancel)))
    }
    fn focus(&self) -> Option<String> {
        self.0.state.lock().unwrap().focus.clone()
    }
    async fn focus_context(&self, cancel: Cancellation) -> VoiceResult<Option<VoiceFocusContext>> {
        let mut lane = self.0.lane.lock().await;
        let result = async {
            cancelled(&cancel)?;
            let Some(focus) = self.focus() else {
                return Ok(None);
            };
            let snapshot = lane
                .attachments
                .attach(self.0.options.io.as_ref(), &focus)
                .await?;
            cancelled(&cancel)?;
            tools::read_focus_context(self.0.options.io.as_ref(), &snapshot, &cancel)
                .await
                .map(Some)
        }
        .await;
        self.cleanup(&mut lane).await;
        Ok(if cancel.is_cancelled() {
            None
        } else {
            result.unwrap_or(None)
        })
    }
    fn set_focus(&self, session: Option<String>) {
        let changed = {
            let mut state = self.0.state.lock().unwrap();
            if state.focus == session {
                false
            } else {
                state.focus = session;
                true
            }
        };
        if changed {
            self.0.changes.emit(());
        }
    }
    fn snapshot(&self) -> Arc<[VoiceSessionSummary]> {
        self.0.state.lock().unwrap().summaries.clone()
    }
    fn on_change(&self, listener: Listener<()>) -> Subscription {
        self.0.changes.subscribe(listener)
    }
    fn on_announcement(&self, listener: Listener<VoiceAnnouncement>) -> Subscription {
        self.0.announcements.subscribe(listener)
    }
    fn on_progress(&self, listener: Listener<VoiceProgress>) -> Subscription {
        self.0.progress.subscribe(listener)
    }
    fn delivered(&self, id: &str) {
        self.0.delivered.lock().unwrap().push(id.into());
    }
    async fn start(&self) -> VoiceResult<()> {
        let (cancel, first) = {
            let mut state = self.0.state.lock().unwrap();
            if let Some(cancel) = &state.lifetime {
                (cancel.clone(), false)
            } else {
                let cancel = Cancellation::new();
                state.lifetime = Some(cancel.clone());
                (cancel, true)
            }
        };
        let mut lane = self.0.lane.lock().await;
        if !first || cancel.is_cancelled() {
            return Ok(());
        }
        lane.watcher.reset((self.0.options.now)());
        let _ = self.poll_locked(&mut lane, &cancel).await;
        if !cancel.is_cancelled() {
            Self::schedule(
                Arc::downgrade(&self.0),
                self.0.options.clock.clone(),
                cancel,
            );
        }
        Ok(())
    }
    async fn close(&self) -> VoiceResult<()> {
        if let Some(cancel) = self.0.state.lock().unwrap().lifetime.take() {
            cancel.cancel();
        }
        let mut lane = self.0.lane.lock().await;
        for id in lane.attachments.ids() {
            lane.attachments
                .detach(self.0.options.io.as_ref(), &id)
                .await;
        }
        Ok(())
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(cancel) = self.state.get_mut().unwrap().lifetime.take() {
            cancel.cancel();
        }
    }
}
