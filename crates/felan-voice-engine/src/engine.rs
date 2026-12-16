use crate::{
    captions::Captions,
    conversation::{Conversation, ConversationEntry, UpdateOrigin},
    delegation::{self, Exchange},
    gesture::{self, VoiceGesture},
    instructions,
    protocol::{self, ProviderEvent},
    speech::SpeechActivity,
};
use async_trait::async_trait;
use felan_protocol::JsonValue;
use felan_voice_protocol::{ports::*, types::*};
use futures::{FutureExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, OwnedMutexGuard, mpsc, oneshot, watch};

#[async_trait]
pub trait SettingsStore: Send + Sync {
    async fn load(&self) -> VoiceResult<Option<VoiceSettings>>;
    async fn save(&self, update: VoiceSettingsUpdate) -> VoiceResult<()>;
    async fn choices(&self) -> VoiceResult<Option<VoiceChoices>> {
        Ok(None)
    }
}

pub struct EngineOptions {
    pub settings: VoiceSettings,
    pub sessions: Arc<dyn VoiceSessions>,
    pub broker: Arc<dyn VoiceBroker>,
    pub media: Arc<dyn MediaFactory>,
    pub keys: Option<Arc<dyn KeyMonitor>>,
    pub clock: Arc<dyn Clock>,
    pub settings_store: Option<Arc<dyn SettingsStore>>,
}

pub struct SystemClock(Instant);
impl Default for SystemClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}
impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep_until(&self, deadline: Duration) -> BoxFuture<'static, ()> {
        let remaining = deadline.saturating_sub(self.now());
        Box::pin(tokio::time::sleep(remaining))
    }
}

struct Shared {
    status: Mutex<Arc<VoiceStatus>>,
    listeners: Mutex<Vec<(usize, Listener<Arc<VoiceStatus>>)>>,
    sequence: std::sync::atomic::AtomicUsize,
    shutdown_requested: AtomicBool,
    wake: Notify,
    closed: watch::Sender<bool>,
    close_error: Mutex<Option<VoiceError>>,
}
#[derive(Clone)]
struct Sender {
    tx: mpsc::UnboundedSender<Message>,
    shared: Arc<Shared>,
}
impl Sender {
    fn send(&self, event: Message) {
        let _ = self.tx.send(event);
    }
}

pub struct VoiceEngine {
    sender: Sender,
}
impl VoiceEngine {
    pub async fn barrier(&self) {
        let (tx, rx) = oneshot::channel();
        if self.sender.tx.send(Message::Barrier(tx)).is_ok() {
            let _ = rx.await;
        }
    }
}
#[async_trait]
impl VoiceEngineHandle for VoiceEngine {
    fn status(&self) -> Arc<VoiceStatus> {
        self.sender.shared.status.lock().unwrap().clone()
    }
    fn on_status(&self, listener: Listener<Arc<VoiceStatus>>) -> Subscription {
        if *self.sender.shared.closed.borrow() {
            return Subscription::empty();
        }
        let id = self.sender.shared.sequence.fetch_add(1, Ordering::Relaxed);
        self.sender
            .shared
            .listeners
            .lock()
            .unwrap()
            .push((id, listener));
        let shared = self.sender.shared.clone();
        Subscription::new(move || {
            shared
                .listeners
                .lock()
                .unwrap()
                .retain(|(key, _)| *key != id);
        })
    }
    fn dispatch(&self, command: VoiceCommand) {
        if command == VoiceCommand::Shutdown {
            self.sender
                .shared
                .shutdown_requested
                .store(true, Ordering::Release);
            self.sender.shared.wake.notify_one();
        } else {
            self.sender.send(Message::Command(command));
        }
    }
    async fn close(&self) -> VoiceResult<()> {
        let mut closed = self.sender.shared.closed.subscribe();
        if !*closed.borrow() {
            self.dispatch(VoiceCommand::Shutdown);
            let _ = closed.wait_for(|done| *done).await;
        }
        self.sender
            .shared
            .close_error
            .lock()
            .unwrap()
            .clone()
            .map_or(Ok(()), Err)
    }
}

type Lease = OwnedMutexGuard<()>;
struct Connected {
    peer: Arc<dyn AudioPeer>,
    subscription: Subscription,
    lease: Lease,
    settings: VoiceSettings,
}
struct Attempt {
    generation: u64,
    cancel: Cancellation,
    connection_deadline: Duration,
    connected: Option<Connected>,
    speech: SpeechActivity,
    mic_muted: Option<bool>,
    user_spoke: bool,
    inferred_user_turn_end: bool,
    completed: VecDeque<String>,
    early: Vec<ProviderEvent>,
    reply_deadline: Option<Duration>,
    seen: HashSet<String>,
    queue: VecDeque<delegation::Request>,
    routing: bool,
    bindings: Vec<(String, String)>,
}
enum Message {
    Command(VoiceCommand),
    Peer(u64, AudioPeerEvent),
    Connected(u64, VoiceResult<Connected>),
    Sessions,
    SessionsStarted(VoiceResult<()>),
    Announcement(VoiceAnnouncement),
    Progress(VoiceProgress),
    Key(KeyMonitorEvent),
    RouteEffect(u64, delegation::DelegationEffect),
    RouteSnapshot(
        u64,
        Option<&'static str>,
        oneshot::Sender<(String, Vec<VoiceTranscriptLine>)>,
    ),
    Routed(u64, String, String, delegation::Answer),
    Settings(VoiceResult<Option<VoiceSettings>>),
    Choices(VoiceResult<Option<VoiceChoices>>),
    LoadedSettings(u64, Option<VoiceSettings>, oneshot::Sender<()>),
    ClosedPeer,
    ArmKeys,
    SessionsClosed(VoiceResult<()>),
    Barrier(oneshot::Sender<()>),
}

pub fn create_voice_engine(options: EngineOptions) -> Arc<VoiceEngine> {
    let status = Arc::new(VoiceStatus {
        phase: VoiceCallPhase::Off,
        mode: VoiceMode::Idle,
        mic_muted: true,
        settings: Some(options.settings.clone()),
        choices: None,
        focus: options.sessions.focus(),
        sessions: options.sessions.snapshot().to_vec(),
        captions: Vec::new(),
        notice: None,
        error: None,
    });
    let shared = Arc::new(Shared {
        status: Mutex::new(status),
        listeners: Mutex::new(Vec::new()),
        sequence: 0.into(),
        shutdown_requested: false.into(),
        wake: Notify::new(),
        closed: watch::channel(false).0,
        close_error: Mutex::new(None),
    });
    let (tx, rx) = mpsc::unbounded_channel();
    let sender = Sender { tx, shared };
    let engine = Arc::new(VoiceEngine {
        sender: sender.clone(),
    });
    tokio::spawn(Actor::new(options, sender).run(rx));
    engine
}

struct Actor {
    options: EngineOptions,
    sender: Sender,
    jobs: FuturesUnordered<BoxFuture<'static, Message>>,
    subscriptions: Vec<Subscription>,
    sessions_started: watch::Sender<bool>,
    lifecycle: Arc<tokio::sync::Mutex<()>>,
    generation: u64,
    active: Option<Attempt>,
    settings: Option<VoiceSettings>,
    choices: Option<VoiceChoices>,
    conversation: Conversation,
    captions: Captions,
    memory: Vec<Exchange>,
    gesture: VoiceGesture,
    in_call: bool,
    window_focused: bool,
    native_gesture: bool,
    key_notice: Option<String>,
    key_error: Option<String>,
    settings_notice: Option<String>,
    settings_error: Option<String>,
    error: Option<String>,
    hint_deadline: Option<Duration>,
    show_hint: bool,
    warm_deadline: Option<Duration>,
    announcements: VecDeque<(VoiceAnnouncement, u64)>,
    progress: Vec<(VoiceProgress, u64)>,
    recent_progress: VecDeque<String>,
    recent_deliveries: VecDeque<String>,
    voice_work: VecDeque<String>,
    user_turns: u64,
    settings_queue: VecDeque<VoiceSettingsUpdate>,
    saving: bool,
    choices_loading: bool,
    shutting_down: bool,
    lifetime: Cancellation,
    monitor_closed: bool,
    barriers: Vec<oneshot::Sender<()>>,
    publish_pending: bool,
}
impl Actor {
    fn new(options: EngineOptions, sender: Sender) -> Self {
        let settings = Some(options.settings.clone());
        Self {
            options,
            sender,
            jobs: FuturesUnordered::new(),
            subscriptions: Vec::new(),
            sessions_started: watch::channel(false).0,
            lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            generation: 0,
            active: None,
            settings,
            choices: None,
            conversation: Conversation::default(),
            captions: Captions::default(),
            memory: Vec::new(),
            gesture: VoiceGesture::default(),
            in_call: false,
            window_focused: false,
            native_gesture: false,
            key_notice: None,
            key_error: None,
            settings_notice: None,
            settings_error: None,
            error: None,
            hint_deadline: None,
            show_hint: false,
            warm_deadline: None,
            announcements: VecDeque::new(),
            progress: Vec::new(),
            recent_progress: VecDeque::new(),
            recent_deliveries: VecDeque::new(),
            voice_work: VecDeque::new(),
            user_turns: 0,
            settings_queue: VecDeque::new(),
            saving: false,
            choices_loading: false,
            shutting_down: false,
            lifetime: Cancellation::new(),
            monitor_closed: false,
            barriers: Vec::new(),
            publish_pending: false,
        }
    }
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Message>) {
        let sender = self.sender.clone();
        self.subscriptions.push(
            self.options
                .sessions
                .on_change(Arc::new(move |_| sender.send(Message::Sessions))),
        );
        let sender = self.sender.clone();
        self.subscriptions.push(
            self.options
                .sessions
                .on_announcement(Arc::new(move |value| {
                    sender.send(Message::Announcement(value))
                })),
        );
        let sender = self.sender.clone();
        self.subscriptions.push(
            self.options
                .sessions
                .on_progress(Arc::new(move |value| sender.send(Message::Progress(value)))),
        );
        {
            if let Some(keys) = self.options.keys.clone() {
                let sender = self.sender.clone();
                self.subscriptions
                    .push(keys.on_event(Arc::new(move |value| sender.send(Message::Key(value)))));
                if self.monitor_enabled()
                    && let Some(status) = keys.status()
                {
                    self.key_status(status);
                }
            }
        }
        let sessions = self.options.sessions.clone();
        let started = self.sessions_started.clone();
        let lifetime = self.lifetime.clone();
        self.jobs.push(Box::pin(async move { let result = tokio::select! { biased; () = lifetime.cancelled() => Ok(()), result = sessions.start() => result }; started.send_replace(true); Message::SessionsStarted(result) }));
        if self.monitor_enabled() {
            self.jobs.push(Box::pin(async { Message::ArmKeys }));
        }
        self.refresh_choices();
        self.publish_pending = self.monitor_enabled();
        loop {
            let deadline = self.deadline();
            let timer = deadline.map_or_else(
                || Box::pin(futures::future::pending()) as BoxFuture<'static, ()>,
                |deadline| self.options.clock.sleep_until(deadline),
            );
            tokio::select! {
                Some(message) = rx.recv(), if !self.shutting_down => self.message(message),
                Some(message) = self.jobs.next(), if !self.jobs.is_empty() => self.message(message),
                () = self.sender.shared.wake.notified(), if !self.shutting_down => {},
                () = timer, if deadline.is_some() && !self.shutting_down => { self.tick(); },
            }
            let mut quiescent = false;
            for _ in 0..256 {
                if !self.shutting_down
                    && let Ok(message) = rx.try_recv()
                {
                    self.message(message);
                } else if let Some(Some(message)) = self.jobs.next().now_or_never() {
                    self.message(message);
                } else if !self.shutting_down
                    && let Ok(message) = rx.try_recv()
                {
                    self.message(message);
                } else {
                    quiescent = true;
                    break;
                }
            }
            if self
                .sender
                .shared
                .shutdown_requested
                .swap(false, Ordering::AcqRel)
                && !self.shutting_down
            {
                self.command(VoiceCommand::Shutdown);
            }
            if !self.shutting_down {
                if self
                    .deadline()
                    .is_some_and(|deadline| deadline <= self.now())
                {
                    self.tick();
                }
                if quiescent {
                    self.flush();
                }
                if self.publish_pending {
                    self.publish(quiescent);
                    self.publish_pending = !quiescent;
                }
            }
            for barrier in self.barriers.drain(..) {
                let _ = barrier.send(());
            }
            if self.shutting_down && self.jobs.is_empty() {
                break;
            }
            if !quiescent {
                tokio::task::yield_now().await;
            }
        }
        self.subscriptions.clear();
        self.sender.shared.listeners.lock().unwrap().clear();
        self.sender.shared.closed.send_replace(true);
    }
    fn monitor_enabled(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|s| s.key == "right-option")
            && self.options.keys.is_some()
    }
    fn now(&self) -> Duration {
        self.options.clock.now()
    }
    fn current(&self, generation: u64) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| a.generation == generation)
    }
    fn message(&mut self, message: Message) {
        if self.shutting_down {
            match message {
                Message::Connected(_, Ok(connection)) => self.close_peer(connection),
                Message::SessionsClosed(Err(error)) => {
                    *self.sender.shared.close_error.lock().unwrap() = Some(error)
                }
                _ => {}
            }
            return;
        }
        self.publish_pending |= !matches!(
            &message,
            Message::Peer(..)
                | Message::Connected(..)
                | Message::Key(..)
                | Message::Announcement(_)
                | Message::Progress(_)
                | Message::Routed(..)
                | Message::Command(VoiceCommand::CallStart)
                | Message::Barrier(_)
                | Message::ClosedPeer
                | Message::ArmKeys
                | Message::SessionsStarted(Ok(()))
                | Message::RouteSnapshot(..)
                | Message::Choices(Ok(None))
                | Message::Command(VoiceCommand::Window { .. })
        );
        match message {
            Message::Command(command) => self.command(command),
            Message::ArmKeys => {
                if let Some(keys) = &self.options.keys {
                    keys.arm(self.monitor_enabled() && self.window_focused);
                }
            }
            Message::Peer(generation, event) if self.current(generation) => match event {
                AudioPeerEvent::Data(raw) => {
                    if let Some(event) = protocol::provider_event(&raw) {
                        if self.active.as_ref().is_some_and(|a| a.connected.is_some())
                            || matches!(event, ProviderEvent::Error { .. })
                        {
                            self.receive(event);
                        } else if let Some(attempt) = &mut self.active
                            && attempt.early.len() < 32
                        {
                            attempt.early.push(event);
                        }
                    }
                }
                AudioPeerEvent::State(
                    AudioPeerState::Disconnected | AudioPeerState::Failed | AudioPeerState::Closed,
                ) => self.end(Some("Voice connection dropped".into())),
                AudioPeerEvent::Playback(active) => {
                    if let Some(attempt) = &mut self.active {
                        if active {
                            attempt.reply_deadline = None;
                        }
                        attempt.speech.playback(active);
                    }
                    self.speech_changed();
                }
                _ => {}
            },
            Message::Connected(generation, result) => match result {
                Ok(connection) if self.current(generation) && !self.shutting_down => {
                    self.publish_pending = true;
                    let early = if let Some(attempt) = &mut self.active {
                        attempt.connected = Some(connection);
                        std::mem::take(&mut attempt.early)
                    } else {
                        Vec::new()
                    };
                    self.sync_mic();
                    for event in early {
                        if !self.current(generation) {
                            break;
                        }
                        self.receive(event);
                    }
                }
                Ok(connection) => self.close_peer(connection),
                Err(error) if self.current(generation) => self.end(Some(error_message(&error.0))),
                Err(_) => {}
            },
            Message::Sessions => {}
            Message::SessionsStarted(Err(error)) => self.error = Some(error_message(&error.0)),
            Message::Announcement(value) => {
                if !self.recent_deliveries.contains(&value.id)
                    && !self.announcements.iter().any(|(a, _)| a.id == value.id)
                {
                    self.publish_pending = true;
                    if self.announcements.len() >= 32 {
                        self.announcements.pop_front();
                    }
                    self.announcements.push_back((value, self.user_turns));
                }
            }
            Message::Progress(value) => {
                if !self.recent_progress.contains(&value.id) {
                    self.publish_pending = true;
                    remember(&mut self.recent_progress, value.id.clone(), 256);
                    if let Some(item) = self
                        .progress
                        .iter_mut()
                        .find(|(p, _)| p.session == value.session)
                    {
                        *item = (value, self.user_turns);
                    } else {
                        self.progress.push((value, self.user_turns));
                        if self.progress.len() > 256 {
                            self.progress.remove(0);
                        }
                    }
                }
            }
            Message::Key(KeyMonitorEvent::Key(action))
                if self.monitor_enabled() && self.window_focused =>
            {
                self.native_gesture = action != VoiceKeyAction::Cancel;
                self.key(action);
            }
            Message::Key(KeyMonitorEvent::Status(status)) if self.monitor_enabled() => {
                self.key_status(status)
            }
            Message::RouteEffect(generation, effect) if self.current(generation) => match effect {
                delegation::DelegationEffect::Action(text) => {
                    self.captions.action(&text);
                    self.conversation
                        .add(ConversationEntry::Action { text }, None);
                }
                delegation::DelegationEffect::Started { id, session } => {
                    if !self.voice_work.contains(&session) {
                        remember(&mut self.voice_work, session.clone(), 64);
                    }
                    if let Some(a) = &mut self.active {
                        a.bindings.retain(|(s, _)| *s != session);
                        a.bindings.push((session, id));
                    }
                }
            },
            Message::RouteSnapshot(generation, language, reply) if self.current(generation) => {
                let entries = self.conversation.entries();
                let instructions = instructions::router_instructions(
                    self.options.sessions.focus().as_deref(),
                    &self.options.sessions.snapshot(),
                    &entries,
                    language,
                )
                .unwrap_or_default();
                let mut transcript = entries
                    .iter()
                    .rev()
                    .filter_map(|entry| match entry {
                        ConversationEntry::User { text } => Some(VoiceTranscriptLine {
                            speaker: VoiceSpeaker::User,
                            text: text.clone(),
                        }),
                        ConversationEntry::Felan { text } => Some(VoiceTranscriptLine {
                            speaker: VoiceSpeaker::Felan,
                            text: text.clone(),
                        }),
                        _ => None,
                    })
                    .take(6)
                    .collect::<Vec<_>>();
                transcript.reverse();
                let _ = reply.send((instructions, transcript));
            }
            Message::Routed(generation, id, user, answer) if self.current(generation) => {
                self.publish_pending = true;
                let channel = if answer.started_work {
                    "commentary"
                } else {
                    "speakable"
                };
                if self.reply(&answer.text, &id, channel) {
                    self.memory.push(Exchange {
                        user,
                        assistant: answer.text,
                    });
                    if self.memory.len() > 4 {
                        self.memory.remove(0);
                    }
                    self.update_warm();
                }
                if let Some(a) = &mut self.active {
                    a.routing = false;
                }
                self.start_route();
            }
            Message::Settings(result) => {
                self.saving = false;
                match result {
                    Ok(settings) => {
                        let reconnect = self
                            .settings
                            .as_ref()
                            .map(|s| (&s.provider, &s.model, &s.voice, s.language))
                            != settings
                                .as_ref()
                                .map(|s| (&s.provider, &s.model, &s.voice, s.language));
                        self.replace_settings(settings);
                        self.settings_error = None;
                        if reconnect && self.active.is_some() {
                            self.settings_notice =
                                Some("Voice settings saved for the next call.".into());
                        }
                    }
                    Err(error) => self.settings_error = Some(error_message(&error.0)),
                }
                self.save_next();
                self.refresh_choices();
            }
            Message::Choices(result) => {
                self.choices_loading = false;
                if let Ok(choices) = result {
                    self.choices = choices;
                }
            }
            Message::LoadedSettings(generation, settings, done) if self.current(generation) => {
                self.replace_settings(settings);
                self.refresh_choices();
                let _ = done.send(());
            }
            Message::Barrier(done) => {
                self.tick();
                self.barriers.push(done);
            }
            _ => {}
        }
    }
    fn command(&mut self, command: VoiceCommand) {
        match command {
            VoiceCommand::CallStart => self.start_call(),
            VoiceCommand::CallEnd => self.end(None),
            VoiceCommand::Key { action } => {
                self.native_gesture = false;
                self.key(action);
            }
            VoiceCommand::Focus { session } => self.options.sessions.set_focus(session),
            VoiceCommand::Window { focused } => {
                if self.window_focused != focused {
                    self.window_focused = focused;
                    if !focused && self.native_gesture {
                        self.native_gesture = false;
                        self.key(VoiceKeyAction::Cancel);
                    }
                    if let Some(keys) = &self.options.keys {
                        keys.arm(self.monitor_enabled() && focused);
                    }
                }
            }
            VoiceCommand::Settings { settings } => {
                if self.options.settings_store.is_none() {
                    self.settings_error = Some("This voice engine cannot change settings.".into());
                } else {
                    self.settings_queue.push_back(settings);
                    self.save_next();
                }
            }
            VoiceCommand::Shutdown => {
                self.shutting_down = true;
                self.lifetime.cancel();
                self.subscriptions.clear();
                self.key_notice = None;
                self.key_error = None;
                if let Some(keys) = self.options.keys.clone().filter(|_| !self.monitor_closed) {
                    self.jobs.push(Box::pin(async move {
                        let _ = keys.close().await;
                        Message::ClosedPeer
                    }));
                }
                self.end(None);
                self.announcements.clear();
                self.publish(true);
                let sessions = self.options.sessions.clone();
                self.jobs.push(Box::pin(async move {
                    Message::SessionsClosed(sessions.close().await)
                }));
            }
        }
    }
    fn replace_settings(&mut self, settings: Option<VoiceSettings>) {
        let before = self.monitor_enabled();
        self.settings = settings;
        let enabled = self.monitor_enabled();
        if before == enabled {
            return;
        }
        self.key_notice = None;
        self.key_error = None;
        if self.native_gesture {
            self.native_gesture = false;
            self.key(VoiceKeyAction::Cancel);
        }
        if enabled && let Some(status) = self.options.keys.as_ref().and_then(|keys| keys.status()) {
            self.key_status(status);
        }
        if let Some(keys) = self.options.keys.clone() {
            if enabled {
                keys.arm(self.window_focused);
                self.monitor_closed = false;
            } else {
                self.monitor_closed = true;
                self.jobs.push(Box::pin(async move {
                    let _ = keys.close().await;
                    Message::ClosedPeer
                }));
            }
        }
    }
    fn key_status(&mut self, status: KeyMonitorStatus) {
        self.publish_pending = true;
        self.key_notice = None;
        self.key_error = None;
        if let KeyMonitorStatus::Unavailable { reason, message } = status {
            if self.native_gesture {
                self.native_gesture = false;
                self.key(VoiceKeyAction::Cancel);
            }
            match reason { KeyUnavailableReason::Permission => self.key_notice = Some("Right Option needs Accessibility access for your terminal app: System Settings → Privacy & Security → Accessibility.".into()), KeyUnavailableReason::Failed => { let message = protocol::safe_line(&message,400); self.key_error = Some(format!("Right Option monitor failed: {}",if message.is_empty() { "Unknown error" } else { &message })); }, _ => {} }
        }
    }
    fn save_next(&mut self) {
        if self.saving {
            return;
        }
        let Some(update) = self.settings_queue.pop_front() else {
            return;
        };
        let Some(store) = self.options.settings_store.clone() else {
            return;
        };
        self.saving = true;
        let lifetime = self.lifetime.clone();
        self.jobs.push(Box::pin(async move { Message::Settings(tokio::select! { biased; () = lifetime.cancelled() => Err(VoiceError("cancelled".into())), result = async { store.save(update).await?; store.load().await } => result }) }));
    }
    fn refresh_choices(&mut self) {
        if self.choices_loading {
            return;
        }
        if let Some(store) = self.options.settings_store.clone() {
            self.choices_loading = true;
            let lifetime = self.lifetime.clone();
            self.jobs.push(Box::pin(async move { Message::Choices(tokio::select! { biased; () = lifetime.cancelled() => Ok(None), result = store.choices() => result }) }));
        }
    }
    fn key(&mut self, action: VoiceKeyAction) {
        self.publish_pending = true;
        let now = self.now();
        let next = gesture::key_gesture(&self.gesture, action, now, self.in_call);
        self.gesture = next.state;
        self.hint_deadline = None;
        self.show_hint = false;
        if next.toggle_call {
            if self.in_call {
                self.end(None);
            } else {
                self.start_call();
            }
            return;
        }
        if next.interrupt == Some(true) {
            if let Some(a) = &mut self.active {
                a.speech.interrupt(now);
            }
            self.speech_changed();
        }
        if self.active.is_none() && gesture::holding(&self.gesture) {
            self.begin();
        }
        if gesture::holding(&self.gesture)
            && let Some(a) = &mut self.active
        {
            a.user_spoke = true;
        }
        self.sync_mic();
        self.update_warm();
        self.hint_deadline = self
            .gesture
            .pending
            .as_ref()
            .filter(|p| p.kind == gesture::PendingKind::Press)
            .map(|p| p.until);
    }
    fn start_call(&mut self) {
        if self.in_call {
            return;
        }
        self.publish_pending = true;
        self.in_call = true;
        self.gesture = gesture::reset_gesture(&self.gesture);
        self.hint_deadline = None;
        self.show_hint = false;
        if self.active.is_none() {
            self.begin();
        } else {
            self.sync_mic();
        }
        self.update_warm();
    }
    fn begin(&mut self) {
        self.generation += 1;
        let generation = self.generation;
        let cancel = Cancellation::new();
        self.active = Some(Attempt {
            generation,
            cancel: cancel.clone(),
            connection_deadline: self.now() + Duration::from_secs(45),
            connected: None,
            speech: SpeechActivity::default(),
            mic_muted: None,
            user_spoke: false,
            inferred_user_turn_end: false,
            completed: VecDeque::new(),
            early: Vec::new(),
            reply_deadline: None,
            seen: HashSet::new(),
            queue: VecDeque::new(),
            routing: false,
            bindings: Vec::new(),
        });
        self.error = None;
        let settings = self.settings.clone();
        let store = self.options.settings_store.clone();
        let media = self.options.media.clone();
        let broker = self.options.broker.clone();
        let sessions = self.options.sessions.clone();
        let clock = self.options.clock.clone();
        let lifecycle = self.lifecycle.clone();
        let sender = self.sender.clone();
        let entries = self.conversation.entries().to_vec();
        let mut started = self.sessions_started.subscribe();
        self.jobs.push(Box::pin(async move {
            let result = async {
                let current = if let Some(store) = store { tokio::select! { biased; () = cancel.cancelled() => return Err(VoiceError("cancelled".into())), result = store.load() => result? } } else { settings };
                let (loaded, applied) = oneshot::channel();
                sender.send(Message::LoadedSettings(generation,current.clone(),loaded));
                tokio::select! { biased; () = cancel.cancelled() => return Err(VoiceError("cancelled".into())), _ = applied => {} }
                let current = current.ok_or_else(|| VoiceError("Choose a voice model with /voice setup.".into()))?;
                let available_context = Arc::new(Mutex::new(None));
                let captured_context = available_context.clone();
                let focused = async { *captured_context.lock().unwrap() = sessions.focus_context(cancel.clone()).await.ok().flatten(); };
                let focus_wait = async { tokio::join!(focused,async { if !*started.borrow() { let _ = started.wait_for(|done| *done).await; } }); available_context.lock().unwrap().clone() };
                tokio::pin!(focus_wait);
                let prepare = async {
                    let lease = tokio::select! { biased; () = cancel.cancelled() => return Err(VoiceError("cancelled".into())), lease = lifecycle.lock_owned() => lease };
                    if cancel.is_cancelled() { return Err(VoiceError("cancelled".into())); }
                    let peer = media.create_peer().await?;
                    if cancel.is_cancelled() { let _ = peer.close().await; return Err(VoiceError("cancelled".into())); }
                    let subscription = peer.on_event(Arc::new(move |event| sender.send(Message::Peer(generation,event))));
                    let offered = tokio::select! { biased; () = cancel.cancelled() => Err(VoiceError("cancelled".into())), result = peer.create_offer(AudioOfferOptions { input_muted:Some(true) }) => result };
                    match offered {
                        Ok(offer) => Ok((lease,peer,subscription,offer)),
                        Err(error) => { drop(subscription); let _ = peer.close().await; Err(error) }
                    }
                };
                tokio::pin!(prepare);
                let (prepared, context) = tokio::select! {
                    biased;
                    context = &mut focus_wait => (prepare.await,Some(context)),
                    prepared = &mut prepare => (prepared,None),
                };
                let (lease,peer,subscription,offer) = prepared?;
                let negotiation = async {
                    let context = match context {
                        Some(context) => context,
                        None => tokio::select! { context = &mut focus_wait => context, () = clock.sleep_until(clock.now()+Duration::from_secs(5)) => available_context.lock().unwrap().clone() },
                    };
                    let items = instructions::initial_items(&entries);
                    let language = language_label(current.language);
                    let instructions = instructions::call_instructions(instructions::CallInstructions {focus:sessions.focus().as_deref(),sessions:&sessions.snapshot(),conversation:&entries,focus_context:context.as_ref(),language}).map_err(VoiceError)?;
                    let result = broker.connect(VoiceConnectRequest { provider:current.provider.clone(),model:current.model.clone(),offer,instructions,voice:current.voice.clone().filter(|v| !v.is_empty()),initial_items:if items.is_empty() {None} else {Some(items)} },cancel.clone()).await?;
                    peer.apply_answer(&result.answer).await
                };
                let result = tokio::select! { biased; () = cancel.cancelled() => Err(VoiceError("cancelled".into())), result = negotiation => result };
                if let Err(error) = result { drop(subscription); let _ = peer.close().await; return Err(error); }
                Ok(Connected { peer,subscription,lease,settings:current })
            }.await;
            Message::Connected(generation,result)
        }));
    }
    fn sync_mic(&mut self) {
        let muted = !self.in_call && !gesture::holding(&self.gesture);
        if let Some(a) = &mut self.active
            && let Some(connection) = &a.connected
            && a.mic_muted != Some(muted)
        {
            connection.peer.set_input_muted(muted);
            a.mic_muted = Some(muted);
        }
    }
    fn update_warm(&mut self) {
        self.warm_deadline =
            if self.active.is_some() && !self.in_call && !gesture::holding(&self.gesture) {
                Some(self.now() + Duration::from_secs(60))
            } else {
                None
            };
    }
    fn close_peer(&mut self, connection: Connected) {
        self.jobs.push(Box::pin(async move {
            let Connected {
                peer,
                subscription,
                lease,
                ..
            } = connection;
            drop(subscription);
            let _ = peer.close().await;
            drop(lease);
            Message::ClosedPeer
        }));
    }
    fn end(&mut self, failure: Option<String>) {
        self.publish_pending = true;
        let attempt = self.active.take();
        self.progress.clear();
        self.in_call = false;
        self.gesture = gesture::reset_gesture(&self.gesture);
        self.hint_deadline = None;
        self.warm_deadline = None;
        self.show_hint = false;
        self.error = failure;
        self.settings_notice = None;
        self.settings_error = None;
        if let Some(a) = attempt {
            a.cancel.cancel();
            if let Some(connection) = a.connected {
                if a.mic_muted == Some(false) {
                    connection.peer.set_input_muted(true);
                }
                self.close_peer(connection);
            }
            self.finish_caption(VoiceSpeaker::User);
            self.finish_caption(VoiceSpeaker::Felan);
            self.captions.turn_done(VoiceSpeaker::User, None);
            self.captions.turn_done(VoiceSpeaker::Felan, None);
        }
    }
    fn append_context(&self, text: &str, channel: &str, binding: Option<&str>) -> bool {
        let Some(connection) = self.active.as_ref().and_then(|a| a.connected.as_ref()) else {
            return false;
        };
        let mut event = serde_json::Map::new();
        event.insert(
            "type".into(),
            JsonValue::String(
                if binding.is_some() {
                    "delegation.context.append"
                } else {
                    "session.context.append"
                }
                .into(),
            ),
        );
        if let Some(id) = binding {
            event.insert("delegation_item_id".into(), JsonValue::String(id.into()));
        }
        event.insert("channel".into(), JsonValue::String(channel.into()));
        event.insert(
            "content".into(),
            serde_json::json!([{ "type":"input_text", "text":text }]),
        );
        connection.peer.send(&JsonValue::Object(event));
        true
    }
    fn reply(&self, text: &str, id: &str, channel: &str) -> bool {
        let mut remaining = text;
        let mut sent = false;
        while !remaining.is_empty() {
            let chunk = protocol::utf8_prefix(remaining, 500);
            if !self.append_context(chunk, channel, Some(id)) {
                break;
            }
            sent = true;
            remaining = &remaining[chunk.len()..];
        }
        sent
    }
    fn caption_marks(&self, speaker: VoiceSpeaker) -> Vec<(String, bool)> {
        let speaker = caption_speaker(speaker);
        self.captions
            .entries()
            .iter()
            .filter(|c| c.speaker == speaker)
            .map(|c| (c.id.clone(), c.final_))
            .collect()
    }
    fn record_turns(
        &mut self,
        speaker: VoiceSpeaker,
        before: &[(String, bool)],
        final_text: Option<(&str, bool)>,
    ) -> bool {
        let caption_speaker = caption_speaker(speaker);
        if let Some((_, true)) = final_text {
            for (id, _) in before {
                if !self.captions.entries().iter().any(|next| next.id == *id) {
                    self.conversation.remove(id);
                }
            }
        }
        let mut finished = false;
        for caption in self.captions.entries() {
            if caption.speaker != caption_speaker || !caption.final_ {
                continue;
            }
            let previous = before.iter().find(|(id, _)| *id == caption.id);
            if final_text.map_or_else(
                || previous.is_some_and(|(_, final_)| *final_),
                |(text, _)| caption.text != text,
            ) {
                continue;
            }
            self.conversation.add(
                match speaker {
                    VoiceSpeaker::User => ConversationEntry::User {
                        text: caption.text.clone(),
                    },
                    VoiceSpeaker::Felan => ConversationEntry::Felan {
                        text: caption.text.clone(),
                    },
                },
                Some(&caption.id),
            );
            finished |= previous.is_none_or(|(_, final_)| !*final_);
        }
        finished
    }
    fn finish_caption(&mut self, speaker: VoiceSpeaker) -> bool {
        let before = self.caption_marks(speaker);
        self.captions.finish(speaker);
        self.record_turns(speaker, &before, None)
    }
    fn finish_user_turn(&mut self) {
        self.user_turns += 1;
        let now = self.now();
        if let Some(a) = &mut self.active {
            a.reply_deadline = if a.speech.speaking() {
                None
            } else {
                Some(now + Duration::from_secs(5))
            };
        }
    }
    fn speech_changed(&mut self) {
        let Some(a) = &mut self.active else {
            return;
        };
        if let Some(suppressed) = a.speech.take_suppression()
            && let Some(connection) = &a.connected
        {
            connection.peer.set_speaker_suppressed(suppressed);
        }
        self.publish_pending = true;
        let user_done = !a.speech.user_speaking;
        let output_done = !a.speech.speaking();
        if user_done && self.finish_caption(VoiceSpeaker::User) {
            if let Some(a) = &mut self.active {
                a.inferred_user_turn_end = true;
            }
            self.finish_user_turn();
        }
        if output_done {
            self.finish_caption(VoiceSpeaker::Felan);
        }
    }
    fn receive(&mut self, event: ProviderEvent) {
        if self.active.is_none() {
            return;
        }
        let now = self.now();
        match event {
            ProviderEvent::Error { message } => self.end(Some(message)),
            ProviderEvent::Delta {
                speaker,
                text,
                turn_id,
            } => {
                if text.is_empty() {
                    return;
                }
                if speaker == VoiceSpeaker::User {
                    if let Some(a) = &mut self.active {
                        a.user_spoke = true;
                        a.speech.input(false, now);
                    }
                    self.speech_changed();
                }
                let before = self.caption_marks(speaker);
                let new_turn = self.captions.delta(speaker, &text, turn_id.as_deref(), now);
                let finished = self.record_turns(speaker, &before, None);
                if speaker == VoiceSpeaker::User {
                    if finished {
                        self.finish_user_turn();
                    }
                    if let Some(a) = &mut self.active {
                        a.inferred_user_turn_end = false;
                    }
                } else if let Some(a) = &mut self.active {
                    a.reply_deadline = None;
                    a.speech.output(new_turn, false, now);
                    self.speech_changed();
                }
            }
            ProviderEvent::TurnDone {
                speaker,
                text,
                turn_id,
            } => {
                if let Some(id) = turn_id {
                    let key = format!("{speaker:?}:{id}");
                    if let Some(a) = &mut self.active {
                        if a.completed.contains(&key) {
                            return;
                        }
                        remember(&mut a.completed, key, 256);
                    }
                }
                let before = self.caption_marks(speaker);
                let cursor = self.captions.cursor();
                self.captions.turn_done(speaker, text.as_deref());
                let finished = self.record_turns(
                    speaker,
                    &before,
                    text.as_deref()
                        .map(|t| (t, self.captions.cursor() == cursor)),
                );
                if speaker == VoiceSpeaker::User {
                    let inferred = self
                        .active
                        .as_ref()
                        .is_some_and(|a| a.inferred_user_turn_end);
                    if finished || !inferred {
                        self.finish_user_turn();
                    }
                    if let Some(a) = &mut self.active {
                        a.user_spoke = true;
                        a.inferred_user_turn_end = false;
                        a.speech.input_done();
                    }
                } else if let Some(a) = &mut self.active {
                    a.reply_deadline = None;
                    a.speech.output_done();
                }
                self.speech_changed();
            }
            ProviderEvent::SpeechStarted { speaker } => {
                let finished = self.finish_caption(speaker);
                if speaker == VoiceSpeaker::User {
                    if finished {
                        self.finish_user_turn();
                    }
                    if let Some(a) = &mut self.active {
                        a.user_spoke = true;
                        a.inferred_user_turn_end = false;
                        a.speech.input(true, now);
                    }
                } else if let Some(a) = &mut self.active {
                    a.reply_deadline = None;
                    a.speech.output(true, true, now);
                }
                self.speech_changed();
            }
            ProviderEvent::Delegation { id, text } => {
                let mut decline = false;
                let mut overflow = false;
                if let Some(a) = &mut self.active {
                    if a.seen.contains(&id) {
                        return;
                    }
                    decline = !a.user_spoke;
                    overflow = a.seen.len() >= 4096 || (!decline && a.queue.len() >= 8);
                    if !overflow {
                        a.seen.insert(id.clone());
                        if !decline {
                            a.queue.push_back(delegation::Request {
                                id: id.clone(),
                                text,
                                deadline: now + Duration::from_secs(60),
                            });
                        }
                    }
                }
                if overflow {
                    self.end(Some("Too many voice requests; start a new call.".into()));
                } else if decline {
                    self.append_context(
                        instructions::DECLINED_DELEGATION_TEXT,
                        "commentary",
                        Some(&id),
                    );
                } else {
                    self.start_route();
                }
            }
        }
    }
    fn start_route(&mut self) {
        let Some(a) = &mut self.active else {
            return;
        };
        if a.routing || a.connected.is_none() {
            return;
        }
        let Some(request) = a.queue.pop_front() else {
            return;
        };
        a.routing = true;
        let generation = a.generation;
        let provider = a
            .connected
            .as_ref()
            .map(|c| c.settings.provider.clone())
            .unwrap_or_default();
        let language = a
            .connected
            .as_ref()
            .and_then(|c| language_label(c.settings.language));
        let cancel = a.cancel.clone();
        let id = request.id.clone();
        let user = request.text.clone();
        let sender = self.sender.clone();
        let refresh_sender = self.sender.clone();
        let refresh = Arc::new(move || {
            let sender = refresh_sender.clone();
            Box::pin(async move {
                let (reply, result) = oneshot::channel();
                if sender
                    .tx
                    .send(Message::RouteSnapshot(generation, language, reply))
                    .is_err()
                {
                    return Default::default();
                }
                result.await.unwrap_or_default()
            }) as BoxFuture<'static, (String, Vec<VoiceTranscriptLine>)>
        });
        let completed = self.sender.clone();
        let context = delegation::RouteContext {
            broker: self.options.broker.clone(),
            provider,
            sessions: self.options.sessions.clone(),
            clock: self.options.clock.clone(),
            cancel,
            memory: self.memory.clone(),
            refresh,
            effects: Arc::new(move |effect| sender.send(Message::RouteEffect(generation, effect))),
        };
        self.jobs.push(Box::pin(async move {
            let answer = delegation::route_one(request, context).await;
            completed.send(Message::Routed(generation, id, user, answer));
            Message::ClosedPeer
        }));
    }
    fn can_flush(&self) -> bool {
        self.active.as_ref().is_some_and(|a| {
            a.connected.is_some()
                && !gesture::holding(&self.gesture)
                && !a.speech.user_speaking
                && !a.speech.speaking()
                && !a.routing
                && a.reply_deadline.is_none()
        })
    }
    fn flush(&mut self) {
        while let Some((announcement, turn)) = self.announcements.front() {
            if !self.can_flush()
                || (self
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.updates == VoiceUpdateDelivery::AfterYouSpeak)
                    && *turn == self.user_turns)
            {
                break;
            }
            let voice = self.voice_work.contains(&announcement.session);
            let origin = if voice {
                UpdateOrigin::Voice
            } else {
                UpdateOrigin::Ambient
            };
            let channel = if voice || announcement.kind == VoiceAnnouncementKind::Question {
                "speakable"
            } else {
                "commentary"
            };
            let binding = if voice {
                self.active
                    .as_ref()
                    .and_then(|a| a.bindings.iter().find(|(s, _)| *s == announcement.session))
                    .map(|(_, id)| id.as_str())
            } else {
                None
            };
            if !self.append_context(
                &instructions::update_text(announcement, origin),
                channel,
                binding,
            ) {
                break;
            }
            let Some((announcement, _)) = self.announcements.pop_front() else {
                break;
            };
            if voice && announcement.kind != VoiceAnnouncementKind::Question {
                self.voice_work.retain(|s| *s != announcement.session);
                if let Some(a) = &mut self.active {
                    a.bindings.retain(|(s, _)| *s != announcement.session);
                }
            }
            if let Some(a) = &mut self.active {
                a.user_spoke = false;
            }
            self.conversation.add(
                ConversationEntry::Update {
                    update: announcement.kind,
                    origin,
                    title: announcement.title,
                    text: announcement.text,
                },
                None,
            );
            self.options.sessions.delivered(&announcement.id);
            remember(&mut self.recent_deliveries, announcement.id, 256);
        }
        let mut index = 0;
        while index < self.progress.len() {
            let (progress, turn) = &self.progress[index];
            let binding = self
                .active
                .as_ref()
                .and_then(|a| a.bindings.iter().find(|(s, _)| *s == progress.session))
                .map(|(_, id)| id.as_str());
            let Some(binding) = binding else {
                self.progress.remove(index);
                continue;
            };
            if !self.can_flush()
                || (self
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.updates == VoiceUpdateDelivery::AfterYouSpeak)
                    && *turn == self.user_turns)
            {
                break;
            }
            let summaries = self.options.sessions.snapshot();
            let title = summaries
                .iter()
                .find(|s| s.session == progress.session)
                .map_or("the session", |s| s.title.as_str());
            if !self.append_context(
                &instructions::progress_text(title, &progress.text),
                "commentary",
                Some(binding),
            ) {
                break;
            }
            if let Some(a) = &mut self.active {
                a.user_spoke = false;
            }
            self.progress.remove(index);
            index = 0;
        }
    }
    fn deadline(&self) -> Option<Duration> {
        [
            self.warm_deadline,
            self.hint_deadline,
            self.active
                .as_ref()
                .filter(|a| a.connected.is_none())
                .map(|a| a.connection_deadline),
            self.active.as_ref().and_then(|a| a.reply_deadline),
            self.active.as_ref().and_then(|a| a.speech.deadline()),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    fn tick(&mut self) {
        let now = self.now();
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.connected.is_none() && a.connection_deadline <= now)
        {
            self.end(Some("Voice connection timed out".into()));
            return;
        }
        if self.hint_deadline.is_some_and(|d| d <= now) {
            self.hint_deadline = None;
            self.show_hint = true;
            self.publish_pending = true;
        }
        let mut speech_due = false;
        if let Some(a) = &mut self.active {
            if a.reply_deadline.is_some_and(|d| d <= now) {
                a.reply_deadline = None;
                self.publish_pending = true;
            }
            speech_due = a.speech.deadline().is_some_and(|deadline| deadline <= now);
            a.speech.tick(now);
        }
        if speech_due {
            self.speech_changed();
        }
        if self.warm_deadline.is_some_and(|d| d <= now) {
            if self.active.as_ref().is_some_and(|a| a.routing) {
                self.update_warm();
            } else {
                self.end(None);
            }
        }
    }
    fn publish(&self, notify: bool) {
        let speakable_pending = self.announcements.iter().any(|(a, _)| {
            a.kind == VoiceAnnouncementKind::Question || self.voice_work.contains(&a.session)
        });
        let notice = self
            .key_notice
            .clone()
            .or_else(|| self.settings_notice.clone())
            .or_else(|| {
                if self.active.as_ref().is_none_or(|a| a.connected.is_none()) && speakable_pending {
                    Some(PENDING_UPDATES_NOTICE.into())
                } else if self.show_hint {
                    self.settings.as_ref().map(|s| {
                        format!(
                            "Hold {} to talk · double-tap for a call",
                            voice_key_label(&s.key)
                        )
                    })
                } else {
                    None
                }
            });
        let status = Arc::new(VoiceStatus {
            phase: match &self.active {
                None => VoiceCallPhase::Off,
                Some(a) if a.connected.is_none() => VoiceCallPhase::Connecting,
                Some(a) if a.speech.speaking() => VoiceCallPhase::Speaking,
                _ => VoiceCallPhase::Listening,
            },
            mode: if self.in_call {
                VoiceMode::Call
            } else if gesture::holding(&self.gesture) {
                VoiceMode::PushToTalk
            } else {
                VoiceMode::Idle
            },
            mic_muted: self
                .active
                .as_ref()
                .is_none_or(|a| a.mic_muted != Some(false)),
            settings: self.settings.clone(),
            choices: self.choices.clone(),
            focus: self.options.sessions.focus(),
            sessions: self.options.sessions.snapshot().to_vec(),
            captions: self.captions.entries().to_vec(),
            notice,
            error: self
                .error
                .clone()
                .or_else(|| self.key_error.clone())
                .or_else(|| self.settings_error.clone()),
        });
        *self.sender.shared.status.lock().unwrap() = status.clone();
        if !notify {
            return;
        }
        let listeners = self
            .sender
            .shared
            .listeners
            .lock()
            .unwrap()
            .iter()
            .map(|(_, l)| l.clone())
            .collect::<Vec<_>>();
        for listener in listeners {
            listener(status.clone());
        }
    }
}
fn remember(queue: &mut VecDeque<String>, value: String, limit: usize) {
    if queue.len() >= limit {
        queue.pop_front();
    }
    queue.push_back(value);
}
fn error_message(message: &str) -> String {
    let message = protocol::safe_line(message, 400);
    if message.is_empty() {
        "Voice connection failed".into()
    } else {
        message
    }
}
fn language_label(language: Option<VoiceLanguage>) -> Option<&'static str> {
    language.map(|language| match language {
        VoiceLanguage::Ar => "Arabic",
        VoiceLanguage::Bg => "Bulgarian",
        VoiceLanguage::Zh => "Chinese",
        VoiceLanguage::Nl => "Dutch",
        VoiceLanguage::En => "English",
        VoiceLanguage::Fr => "French",
        VoiceLanguage::De => "German",
        VoiceLanguage::Hi => "Hindi",
        VoiceLanguage::It => "Italian",
        VoiceLanguage::Ja => "Japanese",
        VoiceLanguage::Ko => "Korean",
        VoiceLanguage::Pl => "Polish",
        VoiceLanguage::Pt => "Portuguese",
        VoiceLanguage::Ru => "Russian",
        VoiceLanguage::Es => "Spanish",
        VoiceLanguage::Tr => "Turkish",
        VoiceLanguage::Uk => "Ukrainian",
    })
}

fn caption_speaker(speaker: VoiceSpeaker) -> VoiceCaptionSpeaker {
    match speaker {
        VoiceSpeaker::User => VoiceCaptionSpeaker::User,
        VoiceSpeaker::Felan => VoiceCaptionSpeaker::Felan,
    }
}
