use async_trait::async_trait;
use felan_protocol::JsonValue;
use felan_voice_engine::{EngineOptions, SettingsStore, VoiceEngine, create_voice_engine};
use felan_voice_protocol::*;
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{oneshot, watch};

fn value(input: &impl Serialize) -> JsonValue {
    felan_json::parse(&felan_json::serialize(input).unwrap()).unwrap()
}

struct Feed<T> {
    next: AtomicUsize,
    listeners: Arc<Mutex<BTreeMap<usize, Listener<T>>>>,
}

impl<T: Clone + Send + 'static> Feed<T> {
    fn new() -> Self {
        Self {
            next: AtomicUsize::new(0),
            listeners: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    fn subscribe(&self, listener: Listener<T>) -> Subscription {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.listeners.lock().unwrap().insert(id, listener);
        let listeners = Arc::clone(&self.listeners);
        Subscription::new(move || {
            listeners.lock().unwrap().remove(&id);
        })
    }

    fn emit(&self, event: T) {
        let listeners: Vec<_> = self.listeners.lock().unwrap().values().cloned().collect();
        for listener in listeners {
            listener(event.clone());
        }
    }
}

#[derive(Default)]
struct ManualClock {
    state: Mutex<ClockState>,
}

#[derive(Default)]
struct ClockState {
    now: Duration,
    next: u64,
    sleepers: BTreeMap<(Duration, u64), oneshot::Sender<()>>,
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        self.state.lock().unwrap().now
    }

    fn sleep_until(&self, deadline: Duration) -> BoxFuture<'static, ()> {
        let mut state = self.state.lock().unwrap();
        if deadline <= state.now {
            return Box::pin(async {});
        }
        let (sender, receiver) = oneshot::channel();
        let id = state.next;
        state.next += 1;
        state.sleepers.insert((deadline, id), sender);
        Box::pin(async move {
            let _ = receiver.await;
        })
    }
}

impl ManualClock {
    fn fire_next(&self, until: Duration) -> bool {
        let mut state = self.state.lock().unwrap();
        state.sleepers.retain(|_, sender| !sender.is_closed());
        let Some((&(deadline, id), _)) = state.sleepers.first_key_value() else {
            return false;
        };
        if deadline > until {
            return false;
        }
        state.now = deadline;
        let _ = state.sleepers.remove(&(deadline, id)).unwrap().send(());
        true
    }

    fn finish_advance(&self, until: Duration) {
        self.state.lock().unwrap().now = until;
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Options {
    settings: Option<VoiceSettings>,
    create_hold: Option<String>,
    offer_hold: Option<String>,
    start_hold: Option<String>,
    focus_reply: Option<Reply>,
    #[serde(default)]
    empty_snapshot: bool,
    #[serde(default)]
    choices: bool,
    choices_languages: Option<JsonValue>,
    #[serde(default)]
    extra_tools: Vec<String>,
    #[serde(default)]
    load_replies: Vec<Reply>,
    answer_hold: Option<String>,
    close_hold: Option<String>,
    #[serde(default)]
    monitor: bool,
    #[serde(default)]
    settings_store: bool,
    #[serde(default)]
    connect_replies: Vec<Reply>,
    #[serde(default)]
    route_replies: Vec<Reply>,
    #[serde(default)]
    execute_replies: Vec<Reply>,
}

#[derive(Clone, Deserialize)]
struct Reply {
    hold: Option<String>,
    value: Option<JsonValue>,
    reject: Option<String>,
}

struct Shared {
    effects: Mutex<Vec<JsonValue>>,
    effect_version: watch::Sender<u64>,
    holds: Mutex<HashMap<String, oneshot::Sender<JsonValue>>>,
    replies: Mutex<HashMap<&'static str, VecDeque<Reply>>>,
    signals: Mutex<HashMap<&'static str, Vec<Cancellation>>>,
}

impl Shared {
    fn new(options: &Options) -> Self {
        Self {
            effects: Mutex::new(Vec::new()),
            effect_version: watch::channel(0).0,
            holds: Mutex::new(HashMap::new()),
            replies: Mutex::new(HashMap::from([
                ("connect", options.connect_replies.clone().into()),
                ("route", options.route_replies.clone().into()),
                ("execute", options.execute_replies.clone().into()),
                ("load", options.load_replies.clone().into()),
            ])),
            signals: Mutex::new(HashMap::from([
                ("connect", Vec::new()),
                ("route", Vec::new()),
                ("execute", Vec::new()),
            ])),
        }
    }

    fn log(&self, effect: JsonValue) {
        self.effects.lock().unwrap().push(effect);
        self.effect_version.send_modify(|version| *version += 1);
    }

    async fn wait_effect(&self, name: &str, count: usize) {
        let mut changed = self.effect_version.subscribe();
        loop {
            if self
                .effects
                .lock()
                .unwrap()
                .iter()
                .filter(|effect| effect[0] == name)
                .count()
                >= count
            {
                return;
            }
            changed.changed().await.unwrap();
        }
    }

    fn signal(&self, kind: &'static str, cancel: Cancellation) {
        self.signals
            .lock()
            .unwrap()
            .get_mut(kind)
            .unwrap()
            .push(cancel);
    }

    async fn reply(&self, kind: &'static str, fallback: JsonValue) -> JsonValue {
        let reply = self
            .replies
            .lock()
            .unwrap()
            .get_mut(kind)
            .unwrap()
            .pop_front();
        self.answer(reply, fallback).await
    }

    async fn answer(&self, reply: Option<Reply>, fallback: JsonValue) -> JsonValue {
        if let Some(id) = reply.as_ref().and_then(|reply| reply.hold.as_ref()) {
            let (sender, receiver) = oneshot::channel();
            assert!(
                self.holds
                    .lock()
                    .unwrap()
                    .insert(id.clone(), sender)
                    .is_none()
            );
            receiver.await.unwrap()
        } else {
            reply
                .map(|reply| reply.value.unwrap_or(JsonValue::Null))
                .unwrap_or(fallback)
        }
    }

    fn resolve(&self, id: &str, value: JsonValue) {
        let sender = self
            .holds
            .lock()
            .unwrap()
            .remove(id)
            .unwrap_or_else(|| panic!("Missing barrier {id}"));
        let _ = sender.send(value);
    }
}

struct Sessions {
    shared: Arc<Shared>,
    focus: Mutex<Option<String>>,
    tools: Arc<[VoiceToolDefinition]>,
    summaries: Mutex<Arc<[VoiceSessionSummary]>>,
    options: Options,
    changes: Feed<()>,
    announcements: Feed<VoiceAnnouncement>,
    progress: Feed<VoiceProgress>,
}

impl Sessions {
    fn new(shared: Arc<Shared>) -> Self {
        Self::with_options(shared, Options::default())
    }
    fn with_options(shared: Arc<Shared>, options: Options) -> Self {
        let tools = ["list_sessions", "send_message", "read_session"]
            .into_iter()
            .chain(options.extra_tools.iter().map(String::as_str))
            .map(|name| VoiceToolDefinition {
                type_: VoiceToolType::Function,
                name: name.into(),
                description: name.into(),
                parameters: json!({}),
            })
            .collect::<Vec<_>>()
            .into();
        Self {
            shared,
            focus: Mutex::new(Some("sess-1".into())),
            tools,
            summaries: Mutex::new(if options.empty_snapshot {
                Vec::new().into()
            } else {
                vec![VoiceSessionSummary {
                    session: "sess-1".into(),
                    title: "auth-flow".into(),
                    state: VoiceSessionState::Working,
                    detail: None,
                }]
                .into()
            }),
            options,
            changes: Feed::new(),
            announcements: Feed::new(),
            progress: Feed::new(),
        }
    }
}

#[async_trait]
impl VoiceSessions for Sessions {
    fn tools(&self) -> Arc<[VoiceToolDefinition]> {
        Arc::clone(&self.tools)
    }
    async fn execute(
        &self,
        call: VoiceToolCall,
        cancel: Cancellation,
        transcript: &[VoiceTranscriptLine],
    ) -> String {
        self.shared.signal("execute", cancel);
        self.shared
            .log(json!(["execute", value(&call), value(&transcript)]));
        self.shared
            .reply("execute", json!("{}"))
            .await
            .as_str()
            .unwrap()
            .into()
    }
    fn focus(&self) -> Option<String> {
        self.focus.lock().unwrap().clone()
    }
    async fn focus_context(&self, _: Cancellation) -> VoiceResult<Option<VoiceFocusContext>> {
        self.shared.log(json!(["focusContext"]));
        let reply = self.options.focus_reply.clone();
        if let Some(error) = reply.as_ref().and_then(|reply| reply.reject.as_ref()) {
            return Err(VoiceError(error.clone()));
        }
        let context = self.shared.answer(reply, JsonValue::Null).await;
        Ok(if context.is_null() {
            None
        } else {
            Some(VoiceFocusContext::deserialize(context).unwrap())
        })
    }
    fn set_focus(&self, session: Option<String>) {
        self.shared.log(json!(["setFocus", session]));
        *self.focus.lock().unwrap() = session;
        self.changes.emit(());
    }
    fn snapshot(&self) -> Arc<[VoiceSessionSummary]> {
        Arc::clone(&self.summaries.lock().unwrap())
    }
    fn on_change(&self, listener: Listener<()>) -> Subscription {
        self.changes.subscribe(listener)
    }
    fn on_announcement(&self, listener: Listener<VoiceAnnouncement>) -> Subscription {
        self.announcements.subscribe(listener)
    }
    fn on_progress(&self, listener: Listener<VoiceProgress>) -> Subscription {
        self.progress.subscribe(listener)
    }
    fn delivered(&self, id: &str) {
        self.shared.log(json!(["delivered", id]));
    }
    async fn start(&self) -> VoiceResult<()> {
        self.shared.log(json!(["sessions.start"]));
        self.shared
            .answer(
                self.options.start_hold.as_ref().map(|id| Reply {
                    hold: Some(id.clone()),
                    value: None,
                    reject: None,
                }),
                JsonValue::Null,
            )
            .await;
        Ok(())
    }
    async fn close(&self) -> VoiceResult<()> {
        self.shared.log(json!(["sessions.close"]));
        Ok(())
    }
}

struct Broker(Arc<Shared>);

#[async_trait]
impl VoiceBroker for Broker {
    async fn connect(
        &self,
        request: VoiceConnectRequest,
        cancel: Cancellation,
    ) -> VoiceResult<VoiceConnectResult> {
        self.0.signal("connect", cancel);
        self.0.log(json!(["connect", value(&request)]));
        let error = self
            .0
            .replies
            .lock()
            .unwrap()
            .get("connect")
            .unwrap()
            .front()
            .and_then(|reply| reply.reject.clone());
        if let Some(error) = error {
            self.0
                .replies
                .lock()
                .unwrap()
                .get_mut("connect")
                .unwrap()
                .pop_front();
            return Err(VoiceError(error));
        }
        Ok(VoiceConnectResult::deserialize(
            self.0.reply("connect", json!({"answer": "answer"})).await,
        )
        .unwrap())
    }
    async fn route(
        &self,
        request: VoiceRouteRequest,
        cancel: Cancellation,
    ) -> VoiceResult<VoiceRouteResult> {
        self.0.signal("route", cancel);
        self.0.log(json!(["route", value(&request)]));
        let error = self
            .0
            .replies
            .lock()
            .unwrap()
            .get("route")
            .unwrap()
            .front()
            .and_then(|reply| reply.reject.clone());
        if let Some(error) = error {
            self.0
                .replies
                .lock()
                .unwrap()
                .get_mut("route")
                .unwrap()
                .pop_front();
            return Err(VoiceError(error));
        }
        Ok(VoiceRouteResult::deserialize(
            self.0
                .reply(
                    "route",
                    json!({"output": [{"type": "message", "text": "Done."}]}),
                )
                .await,
        )
        .unwrap())
    }
}

struct Peer {
    offer_hold: Option<String>,
    shared: Arc<Shared>,
    answer_hold: Option<String>,
    close_hold: Option<String>,
    closes: AtomicUsize,
    events: Feed<AudioPeerEvent>,
}

#[async_trait]
impl AudioPeer for Peer {
    async fn create_offer(&self, options: AudioOfferOptions) -> VoiceResult<String> {
        let mut offer = json!({});
        if let Some(muted) = options.input_muted {
            offer["inputMuted"] = json!(muted);
        }
        self.shared.log(json!(["offer", offer]));
        self.shared
            .answer(
                self.offer_hold.as_ref().map(|id| Reply {
                    hold: Some(id.clone()),
                    value: None,
                    reject: None,
                }),
                json!("offer"),
            )
            .await;
        Ok("offer".into())
    }
    async fn apply_answer(&self, answer: &str) -> VoiceResult<()> {
        self.shared.log(json!(["answer", answer]));
        let reply = self.answer_hold.as_ref().map(|id| Reply {
            hold: Some(id.clone()),
            value: None,
            reject: None,
        });
        self.shared.answer(reply, JsonValue::Null).await;
        Ok(())
    }
    fn set_input_muted(&self, muted: bool) {
        self.shared.log(json!(["mute", muted]));
    }
    fn set_speaker_suppressed(&self, suppressed: bool) {
        self.shared.log(json!(["suppress", suppressed]));
    }
    fn send(&self, event: &JsonValue) {
        self.shared.log(json!(["send", event]));
    }
    fn on_event(&self, listener: Listener<AudioPeerEvent>) -> Subscription {
        self.events.subscribe(listener)
    }
    async fn close(&self) -> VoiceResult<()> {
        self.shared.log(json!(["peer.close"]));
        if self.closes.fetch_add(1, Ordering::Relaxed) == 0 {
            let reply = self.close_hold.as_ref().map(|id| Reply {
                hold: Some(id.clone()),
                value: None,
                reject: None,
            });
            self.shared.answer(reply, JsonValue::Null).await;
        }
        Ok(())
    }
}

struct Media(Arc<Peer>, Option<String>);

#[async_trait]
impl MediaFactory for Media {
    async fn create_peer(&self) -> VoiceResult<Arc<dyn AudioPeer>> {
        self.0.shared.log(json!(["peer.create"]));
        if self.0.closes.load(Ordering::Relaxed) == 0 {
            self.0
                .shared
                .answer(
                    self.1.as_ref().map(|id| Reply {
                        hold: Some(id.clone()),
                        value: None,
                        reject: None,
                    }),
                    JsonValue::Null,
                )
                .await;
        }
        Ok(self.0.clone())
    }
}

struct Monitor {
    shared: Arc<Shared>,
    events: Feed<KeyMonitorEvent>,
}

fn monitor_status(status: &JsonValue) -> KeyMonitorStatus {
    if status["available"] == true {
        KeyMonitorStatus::Available
    } else {
        KeyMonitorStatus::Unavailable {
            reason: if status["reason"] == "permission" {
                KeyUnavailableReason::Permission
            } else {
                KeyUnavailableReason::Failed
            },
            message: status["message"].as_str().unwrap().into(),
        }
    }
}

#[async_trait]
impl KeyMonitor for Monitor {
    fn status(&self) -> Option<KeyMonitorStatus> {
        Some(KeyMonitorStatus::Unavailable {
            reason: KeyUnavailableReason::Permission,
            message: "permission denied".into(),
        })
    }
    fn arm(&self, armed: bool) {
        self.shared.log(json!(["keys.arm", armed]));
    }
    fn on_event(&self, listener: Listener<KeyMonitorEvent>) -> Subscription {
        self.events.subscribe(listener)
    }
    async fn close(&self) -> VoiceResult<()> {
        self.shared.log(json!(["keys.close"]));
        Ok(())
    }
}

struct Store {
    shared: Arc<Shared>,
    current: Mutex<VoiceSettings>,
    choices: bool,
    choices_languages: JsonValue,
    choices_calls: AtomicUsize,
}

#[async_trait]
impl SettingsStore for Store {
    async fn load(&self) -> VoiceResult<Option<VoiceSettings>> {
        self.shared.log(json!(["settings.load"]));
        let reply = self
            .shared
            .replies
            .lock()
            .unwrap()
            .get_mut("load")
            .unwrap()
            .pop_front();
        if let Some(error) = reply.as_ref().and_then(|reply| reply.reject.as_ref()) {
            return Err(VoiceError(error.clone()));
        }
        let fallback = value(&*self.current.lock().unwrap());
        let settings = self.shared.answer(reply, fallback).await;
        Ok(if settings.is_null() {
            None
        } else {
            Some(VoiceSettings::deserialize(settings).unwrap())
        })
    }
    async fn choices(&self) -> VoiceResult<Option<VoiceChoices>> {
        if !self.choices {
            return Ok(None);
        }
        let count = self.choices_calls.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(Some(VoiceChoices::deserialize(json!({"models": [{"model": "openai-codex/gpt-live-1.1-codex", "label": format!("GPT-Live {count}"), "available": true, "voices": ["marin"]}], "languages": self.choices_languages})).unwrap()))
    }
    async fn save(&self, update: VoiceSettingsUpdate) -> VoiceResult<()> {
        self.shared.log(json!(["settings.save", value(&update)]));
        match update.language {
            SettingsChange::Clear => return Err(VoiceError("Could not save.".into())),
            SettingsChange::Set(language) => self.current.lock().unwrap().language = Some(language),
            SettingsChange::Unchanged => {}
        }
        if let Some(updates) = update.updates {
            self.current.lock().unwrap().updates = updates;
        }
        Ok(())
    }
}

async fn wait_settings_result(engine: &VoiceEngine, error: bool) {
    let (sender, mut status) = watch::channel(engine.status());
    let _subscription = engine.on_status(Arc::new(move |status| {
        sender.send_replace(status);
    }));
    status
        .wait_for(|status| {
            status.error.is_some() == error
                && (error
                    || status.settings.as_ref().and_then(|s| s.language) == Some(VoiceLanguage::Bg))
        })
        .await
        .unwrap();
}

async fn wait_ready(engine: &VoiceEngine) {
    let (sender, mut status) = watch::channel(engine.status().phase);
    let _subscription = engine.on_status(Arc::new(move |status| {
        sender.send_replace(status.phase);
    }));
    if matches!(
        engine.status().phase,
        VoiceCallPhase::Listening | VoiceCallPhase::Speaking
    ) {
        return;
    }
    status
        .wait_for(|phase| matches!(phase, VoiceCallPhase::Listening | VoiceCallPhase::Speaking))
        .await
        .unwrap();
}

async fn replay(name: &str) {
    let recording = felan_json::parse(include_str!("../fixtures/engine.json")).unwrap();
    let case = recording["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .unwrap();
    let options = case
        .get("options")
        .map(|options| Options::deserialize(options).unwrap())
        .unwrap_or_default();
    let shared = Arc::new(Shared::new(&options));
    let sessions = Arc::new(Sessions::with_options(Arc::clone(&shared), options.clone()));
    let peer = Arc::new(Peer {
        offer_hold: options.offer_hold.clone(),
        shared: Arc::clone(&shared),
        answer_hold: options.answer_hold,
        close_hold: options.close_hold,
        closes: AtomicUsize::new(0),
        events: Feed::new(),
    });
    let clock = Arc::new(ManualClock::default());
    let settings = options.settings.unwrap_or_else(|| VoiceSettings::deserialize(json!({
        "provider": "openai-codex", "model": "gpt-live-1.1-codex", "voice": "marin", "key": "f8", "updates": "immediate"
    })).unwrap());
    let monitor = options.monitor.then(|| {
        Arc::new(Monitor {
            shared: Arc::clone(&shared),
            events: Feed::new(),
        })
    });
    let store = options.settings_store.then(|| {
        Arc::new(Store {
            shared: Arc::clone(&shared),
            current: Mutex::new(settings.clone()),
            choices: options.choices,
            choices_languages: options.choices_languages.clone().unwrap_or(json!([])),
            choices_calls: AtomicUsize::new(0),
        })
    });
    let engine = create_voice_engine(EngineOptions {
        settings,
        sessions: sessions.clone(),
        broker: Arc::new(Broker(Arc::clone(&shared))),
        media: Arc::new(Media(Arc::clone(&peer), options.create_hold.clone())),
        keys: monitor
            .clone()
            .map(|monitor| monitor as Arc<dyn KeyMonitor>),
        clock: clock.clone(),
        settings_store: store.clone().map(|store| store as Arc<dyn SettingsStore>),
    });
    let notifications = Arc::new(Mutex::new(Vec::new()));
    let received = notifications.clone();
    let _statuses = engine.on_status(Arc::new(move |status| {
        received.lock().unwrap().push(value(status.as_ref()))
    }));
    shared.wait_effect("sessions.start", 1).await;
    engine.barrier().await;
    for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        match step["op"].as_str().unwrap() {
            "batch" => {
                for nested in step["steps"].as_array().unwrap() {
                    match nested["op"].as_str().unwrap() {
                        "data" => peer
                            .events
                            .emit(AudioPeerEvent::Data(nested["value"].clone())),
                        "monitorKey" => {
                            monitor.as_ref().unwrap().events.emit(KeyMonitorEvent::Key(
                                VoiceKeyAction::deserialize(&nested["value"]).unwrap(),
                            ))
                        }
                        "progress" => sessions
                            .progress
                            .emit(VoiceProgress::deserialize(&nested["value"]).unwrap()),
                        "command" => {
                            engine.dispatch(VoiceCommand::deserialize(&nested["value"]).unwrap())
                        }
                        op => panic!("Unsupported batch {op}"),
                    }
                }
            }
            "snapshot" => {
                *sessions.summaries.lock().unwrap() =
                    Vec::<VoiceSessionSummary>::deserialize(&step["value"])
                        .unwrap()
                        .into();
                sessions.changes.emit(());
            }
            "command" => engine.dispatch(VoiceCommand::deserialize(&step["value"]).unwrap()),
            "data" => peer
                .events
                .emit(AudioPeerEvent::Data(step["value"].clone())),
            "playback" => peer
                .events
                .emit(AudioPeerEvent::Playback(step["value"].as_bool().unwrap())),
            "state" => peer.events.emit(AudioPeerEvent::State(
                AudioPeerState::deserialize(&step["value"]).unwrap(),
            )),
            "announcement" => sessions
                .announcements
                .emit(VoiceAnnouncement::deserialize(&step["value"]).unwrap()),
            "progress" => sessions
                .progress
                .emit(VoiceProgress::deserialize(&step["value"]).unwrap()),
            "monitorKey" => monitor.as_ref().unwrap().events.emit(KeyMonitorEvent::Key(
                VoiceKeyAction::deserialize(&step["value"]).unwrap(),
            )),
            "monitorStatus" => monitor
                .as_ref()
                .unwrap()
                .events
                .emit(KeyMonitorEvent::Status(monitor_status(&step["value"]))),
            "storeSettings" => {
                *store.as_ref().unwrap().current.lock().unwrap() =
                    VoiceSettings::deserialize(&step["value"]).unwrap();
            }
            "storeKey" => {
                store.as_ref().unwrap().current.lock().unwrap().key =
                    step["value"].as_str().unwrap().into()
            }
            "settingsResult" => {
                wait_settings_result(&engine, step["error"].as_bool().unwrap()).await
            }
            "advance" => {
                let until = clock.now() + Duration::from_millis(step["ms"].as_u64().unwrap());
                while clock.fire_next(until) {
                    engine.barrier().await;
                }
                clock.finish_advance(until);
            }
            "resolve" => shared.resolve(step["id"].as_str().unwrap(), step["value"].clone()),
            "checkpoint" => shared.log(json!([
                "status",
                step["name"],
                value(engine.status().as_ref())
            ])),
            "ready" => wait_ready(&engine).await,
            "wait" => {
                shared
                    .wait_effect(
                        step["effect"].as_str().unwrap(),
                        step["count"].as_u64().unwrap() as usize,
                    )
                    .await
            }
            "cancelled" => {
                let target = step["target"].as_str().unwrap();
                let index = step["index"].as_u64().unwrap() as usize;
                let cancelled = shared.signals.lock().unwrap()[target][index].is_cancelled();
                shared.log(json!(["cancelled", target, index, cancelled]));
            }
            op => panic!("Unknown operation {op} in {name} at step {index}"),
        }
        engine.barrier().await;
    }
    engine.close().await.unwrap();
    assert!(
        shared.holds.lock().unwrap().is_empty(),
        "Unresolved barriers in {name}"
    );
    assert_eq!(
        *notifications.lock().unwrap(),
        *case["statuses"].as_array().unwrap(),
        "{name}, subscriber status sequence"
    );
    let actual = shared.effects.lock().unwrap();
    let expected = case["effects"].as_array().unwrap();
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        assert_eq!(
            felan_json::to_string(actual),
            felan_json::to_string(expected),
            "{name}, effect {index}"
        );
    }
    assert_eq!(
        actual.len(),
        expected.len(),
        "{name}, effect count\nactual: {}",
        felan_json::to_string(&json!(*actual))
    );
}

macro_rules! engine_case {
    ($test:ident, $name:literal) => {
        #[tokio::test]
        async fn $test() {
            replay($name).await;
        }
    };
}

engine_case!(release_during_answer, "release-during-answer");
engine_case!(
    native_held_key_disabled_by_settings_reload,
    "native-held-key-disabled-by-settings-reload"
);
engine_case!(
    settings_saved_during_negotiation,
    "settings-saved-during-negotiation"
);
engine_case!(
    key_focus_permission_and_cancel,
    "key-focus-permission-and-cancel"
);
engine_case!(
    settings_language_next_call_and_save_error,
    "settings-language-next-call-and-save-error"
);
engine_case!(factory_close_serialization, "factory-close-serialization");
engine_case!(warm_reuse_and_expiry, "warm-reuse-and-expiry");
engine_case!(call_history_and_focus, "call-history-and-focus");
engine_case!(
    playback_and_transcript_interruptions,
    "playback-and-transcript-interruptions"
);
engine_case!(
    delegation_tools_and_transcript,
    "delegation-tools-and-transcript"
);
engine_case!(delegation_unknown_tool, "delegation-unknown-tool");
engine_case!(tool_timeout_and_late_result, "tool-timeout-and-late-result");
engine_case!(
    delegation_budget_includes_queue,
    "delegation-budget-includes-queue"
);
engine_case!(
    delegation_serial_dedup_and_memory,
    "delegation-serial-dedup-and-memory"
);
engine_case!(decline_without_user_speech, "decline-without-user-speech");
engine_case!(
    immediate_announcement_gates_and_dedup,
    "immediate-announcement-gates-and-dedup"
);
engine_case!(
    after_you_speak_announcements,
    "after-you-speak-announcements"
);
engine_case!(announcement_reply_fallback, "announcement-reply-fallback");
engine_case!(
    voice_work_binding_progress_and_result,
    "voice-work-binding-progress-and-result"
);
engine_case!(
    connection_drop_and_provider_error,
    "connection-drop-and-provider-error"
);
engine_case!(
    connection_timeout_and_late_answer,
    "connection-timeout-and-late-answer"
);

#[tokio::test]
async fn shutdown_during_command_burst_closes_sessions() {
    let shared = Arc::new(Shared::new(&Options::default()));
    let sessions = Arc::new(Sessions::new(Arc::clone(&shared)));
    let peer = Arc::new(Peer {
        offer_hold: None,
        shared: Arc::clone(&shared),
        answer_hold: None,
        close_hold: None,
        closes: AtomicUsize::new(0),
        events: Feed::new(),
    });
    let engine = create_voice_engine(EngineOptions {
        settings: VoiceSettings {
            provider: "openai-codex".into(),
            model: "gpt-live-1.1-codex".into(),
            voice: Some("marin".into()),
            language: None,
            key: "f8".into(),
            updates: VoiceUpdateDelivery::Immediate,
        },
        sessions,
        broker: Arc::new(Broker(Arc::clone(&shared))),
        media: Arc::new(Media(peer, None)),
        keys: None,
        clock: Arc::new(ManualClock::default()),
        settings_store: None,
    });
    for index in 0..1_024 {
        engine.dispatch(VoiceCommand::Window {
            focused: index % 2 == 0,
        });
    }
    engine.dispatch(VoiceCommand::Shutdown);
    shared.wait_effect("sessions.close", 1).await;
    engine.close().await.unwrap();
    engine.close().await.unwrap();
    assert_eq!(
        shared
            .effects
            .lock()
            .unwrap()
            .iter()
            .filter(|effect| effect[0] == "sessions.close")
            .count(),
        1
    );
}

engine_case!(held_media_factory_release, "held-media-factory-release");

engine_case!(held_media_factory_ended, "held-media-factory-ended");

engine_case!(settings_missing_model, "settings-missing-model");

engine_case!(settings_load_error, "settings-load-error");

engine_case!(settings_held_release, "settings-held-release");

engine_case!(settings_stale_load, "settings-stale-load");

engine_case!(settings_choices_refresh, "settings-choices-refresh");

engine_case!(monitor_disable_enable, "monitor-disable-enable");

engine_case!(broker_connect_error, "broker-connect-error");

engine_case!(setup_cancel_late_answer, "setup-cancel-late-answer");

engine_case!(double_tap_call_toggle, "double-tap-call-toggle");

engine_case!(double_press_call_toggle, "double-press-call-toggle");

engine_case!(focus_context_offer_pending, "focus-context-offer-pending");

engine_case!(focus_context_error, "focus-context-error");

engine_case!(focus_context_timeout, "focus-context-timeout");

engine_case!(
    session_start_timeout_retains_context,
    "session-start-timeout-retains-context"
);

engine_case!(session_first_sample, "session-first-sample");

engine_case!(
    status_batch_and_caption_bound,
    "status-batch-and-caption-bound"
);

engine_case!(caption_folding_reconnect, "caption-folding-reconnect");

engine_case!(
    caption_pause_whitespace_fold,
    "caption-pause-whitespace-fold"
);

engine_case!(
    caption_final_ids_and_boundaries,
    "caption-final-ids-and-boundaries"
);

engine_case!(
    caption_unmatched_interrupted,
    "caption-unmatched-interrupted"
);

engine_case!(delegation_before_transcript, "delegation-before-transcript");

engine_case!(delegation_no_focus, "delegation-no-focus");

engine_case!(delegation_unicode_chunks, "delegation-unicode-chunks");

engine_case!(delegation_router_failure, "delegation-router-failure");

engine_case!(delegation_six_steps, "delegation-six-steps");

engine_case!(warm_delegation_timeout, "warm-delegation-timeout");

engine_case!(delegation_four_exchanges, "delegation-four-exchanges");

engine_case!(delegation_obsolete_events, "delegation-obsolete-events");

engine_case!(delegation_cancel_queue, "delegation-cancel-queue");

engine_case!(drop_tool_retains_memory, "drop-tool-retains-memory");

engine_case!(decline_after_update, "decline-after-update");

engine_case!(bounded_update_after_user, "bounded-update-after-user");

engine_case!(
    bounded_update_after_assistant,
    "bounded-update-after-assistant"
);

engine_case!(announcement_silent_gap, "announcement-silent-gap");

engine_case!(announcement_pending_router, "announcement-pending-router");

engine_case!(
    late_final_does_not_release_update,
    "late-final-does-not-release-update"
);

engine_case!(
    settings_full_reload_next_connect,
    "settings-full-reload-next-connect"
);

engine_case!(
    after_you_speak_settings_reload,
    "after-you-speak-settings-reload"
);

engine_case!(top_level_provider_error, "top-level-provider-error");

engine_case!(read_question_caption, "read-question-caption");

engine_case!(caption_delta_before_created, "caption-delta-before-created");

engine_case!(work_commentary_send_message, "work-commentary-send_message");

engine_case!(
    work_commentary_create_session,
    "work-commentary-create_session"
);

engine_case!(
    work_commentary_answer_question,
    "work-commentary-answer_question"
);

engine_case!(work_unbound_result_0, "work-unbound-result-0");

engine_case!(work_unbound_result_1, "work-unbound-result-1");

engine_case!(work_unbound_result_2, "work-unbound-result-2");

engine_case!(work_unbound_result_3, "work-unbound-result-3");

engine_case!(ambient_update_finished, "ambient-update-finished");

engine_case!(ambient_update_failed, "ambient-update-failed");

engine_case!(ambient_update_question, "ambient-update-question");

engine_case!(tool_last_six_lines, "tool-last-six-lines");

engine_case!(work_failure, "work-failure");

engine_case!(work_timeout, "work-timeout");

engine_case!(work_steps, "work-steps");

engine_case!(work_unicode, "work-unicode");

engine_case!(work_failed_result, "work-failed-result");

engine_case!(work_new_binding, "work-new-binding");

engine_case!(work_reconnect, "work-reconnect");

engine_case!(work_progress, "work-progress");

engine_case!(work_fallback_title, "work-fallback-title");

engine_case!(work_gate_key, "work-gate-key");

engine_case!(work_gate_user, "work-gate-user");

engine_case!(work_gate_reply, "work-gate-reply");

engine_case!(work_gate_router, "work-gate-router");

engine_case!(work_gate_deferred, "work-gate-deferred");

engine_case!(event_queue_burst, "event-queue-burst");
engine_case!(settings_queue_burst, "settings-queue-burst");

engine_case!(
    native_chords_cancel_and_blur,
    "native-chords-cancel-and-blur"
);
