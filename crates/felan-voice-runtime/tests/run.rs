#![cfg(unix)]
use async_trait::async_trait;
use felan_protocol::JsonValue as Value;
use felan_voice_engine::{EngineOptions, SettingsStore};
use felan_voice_protocol::*;
use felan_voice_runtime::{
    endpoint::ControlTarget,
    run::{DaemonConnection, Frontend, RunAdapters, RunConfig, run_composed},
    serve_control,
};
use felan_voice_sessions::{Attachment, SessionIo, ToolError};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

type Effects = Arc<Mutex<Vec<Value>>>;
fn record(effects: &Effects, value: Value) {
    effects.lock().unwrap().push(value);
}
fn cases() -> Vec<Value> {
    felan_json::parse(include_str!("cases.json")).unwrap()["cases"]
        .as_array()
        .unwrap()
        .clone()
}
struct Io {
    effects: Effects,
    config: Mutex<Value>,
    models: Value,
}
#[async_trait]
impl SessionIo for Io {
    async fn request(
        &self,
        op: &str,
        params: Value,
        _: Option<&str>,
    ) -> Result<Arc<Value>, ToolError> {
        record(&self.effects, json!(["daemon.request", op, params]));
        let result = match op {
            "config.get" => json!({"values":{"voice":self.config.lock().unwrap().clone()}}),
            "host.voice.models" => json!({"models":self.models}),
            "config.set" => {
                *self.config.lock().unwrap() = params["values"]["voice"].clone();
                json!({})
            }
            _ => panic!("Unexpected daemon request {op}"),
        };
        Ok(Arc::new(json!({"outcome":"accepted","result":result})))
    }
    async fn attach(&self, _: &str) -> Result<Arc<Value>, ToolError> {
        panic!("Unexpected attachment")
    }
    async fn detach(&self, _: &str) -> Result<Arc<Value>, ToolError> {
        panic!("Unexpected detachment")
    }
    fn snapshot(&self, _: &str) -> Option<Attachment> {
        None
    }
}
struct Daemon {
    io: Arc<Io>,
    supported: bool,
    cancel_on_connect: bool,
    cancel: Cancellation,
    closes: AtomicUsize,
}
#[async_trait]
impl DaemonConnection for Daemon {
    fn io(&self) -> Arc<dyn SessionIo> {
        self.io.clone()
    }
    async fn connect(&self) -> VoiceResult<bool> {
        record(&self.io.effects, json!(["daemon.connect"]));
        if self.cancel_on_connect {
            self.cancel.cancel();
            return Err(VoiceError("Client closed".into()));
        }
        Ok(self.supported)
    }
    async fn close(&self) {
        self.closes.fetch_add(1, Ordering::SeqCst);
        record(&self.io.effects, json!(["daemon.close"]));
    }
}
struct NoMedia;
#[async_trait]
impl MediaFactory for NoMedia {
    async fn create_peer(&self) -> VoiceResult<Arc<dyn AudioPeer>> {
        panic!("Real media is forbidden")
    }
}
type StatusListeners = Arc<Mutex<Vec<(usize, Listener<Arc<VoiceStatus>>)>>>;
struct Engine {
    effects: Effects,
    name: &'static str,
    status: Mutex<Arc<VoiceStatus>>,
    listeners: StatusListeners,
    ids: AtomicUsize,
    commands: AtomicUsize,
    changed: Notify,
    close_error: bool,
}
impl Engine {
    fn new(effects: Effects, name: &'static str, close_error: bool) -> Self {
        let status = serde_json::from_value(
            json!({"phase":"off","mode":"idle","micMuted":true,"sessions":[],"captions":[]}),
        )
        .unwrap();
        Self {
            effects,
            name,
            status: Mutex::new(Arc::new(status)),
            listeners: Arc::default(),
            ids: AtomicUsize::new(0),
            commands: AtomicUsize::new(0),
            changed: Notify::new(),
            close_error,
        }
    }
    async fn wait_commands(&self, count: usize) {
        loop {
            let notified = self.changed.notified();
            if self.commands.load(Ordering::SeqCst) >= count {
                return;
            }
            notified.await;
        }
    }
    async fn wait_background(&self) {
        loop {
            let notified = self.changed.notified();
            if self.listeners.lock().unwrap().len() >= 2 {
                return;
            }
            notified.await;
        }
    }
}
#[async_trait]
impl VoiceEngineHandle for Engine {
    fn status(&self) -> Arc<VoiceStatus> {
        self.status.lock().unwrap().clone()
    }
    fn on_status(&self, listener: Listener<Arc<VoiceStatus>>) -> Subscription {
        let id = self.ids.fetch_add(1, Ordering::SeqCst);
        self.listeners.lock().unwrap().push((id, listener));
        self.changed.notify_one();
        let listeners = self.listeners.clone();
        Subscription::new(move || listeners.lock().unwrap().retain(|(key, _)| *key != id))
    }
    fn dispatch(&self, command: VoiceCommand) {
        record(
            &self.effects,
            json!([format!("{}.dispatch", self.name), command]),
        );
        self.commands.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_one();
    }
    async fn close(&self) -> VoiceResult<()> {
        record(&self.effects, json!([format!("{}.close", self.name)]));
        if self.close_error {
            Err(VoiceError("Closing failed".into()))
        } else {
            Ok(())
        }
    }
}
fn comparable(effects: &[Value]) -> Vec<Value> {
    effects
        .iter()
        .filter_map(|effect| {
            let tag = effect[0].as_str().unwrap();
            match tag {
                "daemon.connect" | "daemon.request" | "daemon.close" | "local.close" | "error"
                | "exit" | "settings.loaded" => Some(effect.clone()),
                "engine.create" => Some(json!([tag, effect[1]["settings"]])),
                "loopback.dispatch" => Some(json!(["local.dispatch", effect[1]])),
                "local.dispatch" | "remote.dispatch" => Some(effect.clone()),
                _ => None,
            }
        })
        .collect()
}
async fn replay(case: &Value) -> (Vec<Value>, Vec<Value>) {
    let input = &case["input"];
    let effects: Effects = Arc::default();
    let root = tempfile::Builder::new()
        .prefix("vr-run-")
        .tempdir_in("/tmp")
        .unwrap();
    let agent = if input["options"].get("daemonRuntime").is_some() {
        root.path().join("runtime/client")
    } else {
        root.path().join("agent")
    };
    let target = ControlTarget::new(&agent, "fixture-window");
    let config = input
        .get("config")
        .cloned()
        .unwrap_or_else(|| json!({"model":"openai-codex/gpt-live-1.1-codex"}));
    let mut model = json!({"provider":"openai-codex","id":"gpt-live-1.1-codex","label":"GPT-Live","login":"Codex","billing":"plan","available":true,"voices":["cove"],"defaultVoice":"cove"});
    if input["available"] == false {
        model["available"] = json!(false);
        model["reason"] = json!("Sign in to OpenAI Codex with /login to use GPT-Live.");
    }
    let io = Arc::new(Io {
        effects: effects.clone(),
        config: Mutex::new(config),
        models: json!([model]),
    });
    let cancel = Cancellation::new();
    let daemon = Arc::new(Daemon {
        io: io.clone(),
        supported: input.get("operations").is_none(),
        cancel_on_connect: input["connectSignal"] == true,
        cancel: cancel.clone(),
        closes: AtomicUsize::new(0),
    });
    let is_remote = input["remote"] == true;
    let engine = Arc::new(Engine::new(
        effects.clone(),
        if is_remote { "remote" } else { "local" },
        input["closeError"] == true,
    ));
    let server = if is_remote {
        Some(serve_control(engine.clone(), &target).await.unwrap())
    } else {
        None
    };
    let server = Arc::new(tokio::sync::Mutex::new(server));
    let store: Arc<Mutex<Option<Arc<dyn SettingsStore>>>> = Arc::default();
    let mut adapters = RunAdapters::new(daemon.clone(), Arc::new(NoMedia));
    let created = engine.clone();
    let observed = effects.clone();
    let saved = store.clone();
    adapters.engine = Arc::new(move |options: EngineOptions| {
        record(
            &observed,
            json!(["engine.create",{"settings":options.settings}]),
        );
        *saved.lock().unwrap() = options.settings_store;
        created.clone()
    });
    let count = usize::from(input["options"]["focus"].is_string())
        + usize::from(input["options"]["call"] == true);
    let callbacks = input["callbacks"] == true;
    let lose = input["lose"] == true;
    let frontend: Frontend = {
        let engine = engine.clone();
        let io = io.clone();
        let effects = effects.clone();
        let store = store.clone();
        let server = server.clone();
        Arc::new(move |_handle, _cancel| {
            let engine = engine.clone();
            let io = io.clone();
            let effects = effects.clone();
            let store = store.clone();
            let server = server.clone();
            Box::pin(async move {
                engine.wait_commands(count).await;
                if lose {
                    server.lock().await.take().unwrap().close().await?;
                    futures::future::pending::<()>().await;
                }
                if callbacks {
                    let saved = store.lock().unwrap().clone().unwrap();
                    *io.config.lock().unwrap() =
                        json!({"model":"openai/new-model","key":"f9","updates":"after-you-speak"});
                    record(
                        &effects,
                        json!(["settings.loaded", saved.load().await?.unwrap()]),
                    );
                    *io.config.lock().unwrap() = json!({"model":"openai-codex/gpt-live-1.1-codex","voice":"cove","key":"f9"});
                    saved
                        .save(
                            serde_json::from_value(
                                json!({"language":"bg","updates":"after-you-speak"}),
                            )
                            .unwrap(),
                        )
                        .await?;
                    saved.choices().await?;
                }
                Ok(())
            })
        })
    };
    let log_effects = effects.clone();
    let options = RunConfig {
        target: target.clone(),
        cwd: "/tmp".into(),
        background: input["options"]["background"] == true,
        call: input["options"]["call"] == true,
        focus: input["options"]["focus"].as_str().map(str::to_owned),
        cancel: cancel.clone(),
        idle_timeout: Duration::from_secs(300),
        startup_timeout: Duration::from_secs(10),
        log: Arc::new(move |line| record(&log_effects, json!(["error", line]))),
    };
    let running = run_composed(options, Some(frontend), adapters);
    let signal = input["signal"].as_str().map(str::to_owned);
    let exit = if signal.is_some() {
        let driver = async {
            engine.wait_background().await;
            if signal.as_deref() == Some("shutdown") {
                let client = felan_voice_runtime::connect_control(&target)
                    .await
                    .unwrap()
                    .unwrap();
                client.dispatch(VoiceCommand::Shutdown);
                client.close().await.unwrap();
            } else {
                cancel.cancel();
            }
        };
        tokio::join!(running, driver).0
    } else {
        running.await
    };
    record(&effects, json!(["exit", exit]));
    if let Some(server) = server.lock().await.take() {
        server.close().await.unwrap();
    }
    assert!(
        engine.listeners.lock().unwrap().is_empty(),
        "Leaked subscription in {}",
        case["name"]
    );
    let actual = comparable(&effects.lock().unwrap());
    let expected = comparable(case["expected"]["effects"].as_array().unwrap());
    (actual, expected)
}
#[tokio::test]
async fn recorded_main_lifecycles() {
    let native = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let mut matched = 0;
    let mut failures = vec![];
    for case in cases().iter().filter(|case| case["kind"] == "main") {
        let input = &case["input"];
        if input["race"] == true
            || input["idle"] == true
            || input
                .get("platform")
                .is_some_and(|platform| platform != native)
        {
            continue;
        }
        let (actual, expected) = tokio::time::timeout(Duration::from_secs(20), replay(case))
            .await
            .unwrap_or_else(|_| panic!("Replay timed out: {}", case["name"]));
        if actual == expected {
            matched += 1;
        } else {
            failures.push(format!(
                "{}\nactual: {actual:?}\nexpected: {expected:?}",
                case["name"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{matched} matched; {} mismatched\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert_eq!(matched, 16);
}

#[derive(Default)]
struct ManualClock {
    now: Arc<std::sync::atomic::AtomicU64>,
    sleepers: Arc<AtomicUsize>,
    changes: Arc<tokio::sync::Notify>,
}
struct Sleeping(Arc<AtomicUsize>);
impl Drop for Sleeping {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
impl felan_voice_protocol::Clock for ManualClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.now.load(Ordering::SeqCst))
    }
    fn sleep_until(&self, deadline: Duration) -> futures::future::BoxFuture<'static, ()> {
        self.sleepers.fetch_add(1, Ordering::SeqCst);
        let sleeping = Sleeping(self.sleepers.clone());
        let now = self.now.clone();
        let changes = self.changes.clone();
        Box::pin(async move {
            let _sleeping = sleeping;
            loop {
                let changed = changes.notified();
                if Duration::from_millis(now.load(Ordering::SeqCst)) >= deadline {
                    return;
                }
                changed.await;
            }
        })
    }
}
#[tokio::test]
async fn recorded_idle_clock_resets_for_active_calls_and_attached_clients() {
    let case = cases()
        .into_iter()
        .find(|case| case["kind"] == "main" && case["input"]["idle"] == true)
        .unwrap();
    let root = tempfile::Builder::new()
        .prefix("vr-idle-")
        .tempdir_in("/tmp")
        .unwrap();
    let target = ControlTarget::new(root.path(), "fixture-window");
    let effects: Effects = Arc::default();
    let engine = Arc::new(Engine::new(effects.clone(), "local", false));
    let control = serve_control(engine.clone(), &target).await.unwrap();
    let clock = Arc::new(ManualClock::default());
    let cancel = Cancellation::new();
    let errors = effects.clone();
    let log: felan_voice_runtime::run::Log =
        Arc::new(move |line| record(&errors, json!(["error", line])));
    let waiting = felan_voice_runtime::run::wait_in_background(
        engine.clone(),
        &control,
        &cancel,
        Duration::from_secs(300),
        &log,
        clock.clone(),
    );
    tokio::pin!(waiting);
    assert!(futures::poll!(&mut waiting).is_pending());
    let mut client = None;
    let steps = case["input"]["steps"].as_array().unwrap();
    for (index, step) in steps.iter().enumerate() {
        match step[0].as_str().unwrap() {
            "advance" => {
                clock
                    .now
                    .fetch_add(step[1].as_u64().unwrap(), Ordering::SeqCst);
                clock.changes.notify_waiters();
            }
            "status" => {
                let mut status = serde_json::to_value(&*engine.status()).unwrap();
                for (key, value) in step[1].as_object().unwrap() {
                    status[key] = value.clone();
                }
                let status: VoiceStatus = serde_json::from_value(status).unwrap();
                let status = Arc::new(status);
                *engine.status.lock().unwrap() = status.clone();
                let callbacks: Vec<_> = engine
                    .listeners
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(_, f)| f.clone())
                    .collect();
                for callback in callbacks {
                    callback(status.clone());
                }
            }
            "clients" => {
                let count = step[1].as_u64().unwrap() as usize;
                if count == 1 {
                    client = felan_voice_runtime::connect_control(&target).await.unwrap();
                } else if let Some(client) = client.take() {
                    client.close().await.unwrap();
                }
                let mut changes = control.subscribe_clients();
                tokio::time::timeout(
                    Duration::from_secs(10),
                    changes.wait_for(|actual| *actual == count),
                )
                .await
                .unwrap()
                .unwrap();
            }
            "checkpoint" => {
                let actual = json!(["checkpoint",step[1],{"engineClosed":false,"timers":clock.sleepers.load(Ordering::SeqCst)}]);
                let expected = case["expected"]["effects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|effect| effect[0] == "checkpoint" && effect[1] == step[1])
                    .unwrap();
                assert_eq!(&actual, expected);
            }
            other => panic!("Unknown idle action {other}"),
        }
        let done = futures::poll!(&mut waiting).is_ready();
        assert_eq!(
            done,
            index + 1 == steps.len(),
            "idle action {index}: {step}"
        );
    }
    let expected_errors: Vec<_> = case["expected"]["effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|effect| effect[0] == "error")
        .cloned()
        .collect();
    assert_eq!(*effects.lock().unwrap(), expected_errors);
    assert_eq!(clock.sleepers.load(Ordering::SeqCst), 0);
    control.close().await.unwrap();
}
