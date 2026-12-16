use crate::{
    VoiceError, VoiceResult,
    broker::DaemonVoiceBroker,
    control::{ControlServer, RemoteVoiceEngine, connect_control, serve_control},
    endpoint::ControlTarget,
    error,
    keys::RestartableKeys,
    ownership::ALREADY_RUNNING,
    settings::DaemonSettingsStore,
};
use async_trait::async_trait;
use felan_client::{SessionClient, SessionClientOptions};
use felan_voice_engine::{EngineOptions, SettingsStore, create_voice_engine};
use felan_voice_media::driver::{HelperCommand, ProcessMediaFactory};
use felan_voice_protocol::*;
use felan_voice_sessions::{
    ClientIo, SessionIo, Sessions, SessionsOptions, TokioClock, VOICE_INTERACTION_KINDS,
};
use futures::future::BoxFuture;
use std::{sync::Arc, time::Duration};

pub type Frontend = Arc<
    dyn Fn(Arc<RemoteVoiceEngine>, Cancellation) -> BoxFuture<'static, VoiceResult<()>>
        + Send
        + Sync,
>;
pub type Log = Arc<dyn Fn(String) + Send + Sync>;
pub type EngineFactory = Arc<dyn Fn(EngineOptions) -> Arc<dyn VoiceEngineHandle> + Send + Sync>;
pub struct RunVoiceOptions {
    pub target: ControlTarget,
    pub client: SessionClientOptions,
    pub helper: HelperCommand,
    pub cwd: String,
    pub background: bool,
    pub call: bool,
    pub focus: Option<String>,
    pub cancel: Cancellation,
    pub idle_timeout: Duration,
    pub startup_timeout: Duration,
    pub log: Log,
}
impl RunVoiceOptions {
    pub fn new(
        target: ControlTarget,
        client: SessionClientOptions,
        helper: HelperCommand,
        cwd: impl Into<String>,
    ) -> Self {
        Self {
            target,
            client,
            helper,
            cwd: cwd.into(),
            background: false,
            call: false,
            focus: None,
            cancel: Cancellation::new(),
            idle_timeout: Duration::from_secs(300),
            startup_timeout: Duration::from_secs(10),
            log: Arc::new(|line| eprintln!("{line}")),
        }
    }
}
#[async_trait]
pub trait DaemonConnection: Send + Sync {
    fn io(&self) -> Arc<dyn SessionIo>;
    async fn connect(&self) -> VoiceResult<bool>;
    async fn close(&self);
}
struct ClientConnection(Arc<ClientIo>);
#[async_trait]
impl DaemonConnection for ClientConnection {
    fn io(&self) -> Arc<dyn SessionIo> {
        self.0.clone()
    }
    async fn connect(&self) -> VoiceResult<bool> {
        let hello = self.0.0.connect().await.map_err(error)?;
        Ok(hello.operations.iter().any(|op| op == "host.voice.connect"))
    }
    async fn close(&self) {
        self.0.0.close().await;
    }
}
pub struct RunAdapters {
    pub daemon: Arc<dyn DaemonConnection>,
    pub media: Arc<dyn MediaFactory>,
    pub keys: Option<Arc<dyn KeyMonitor>>,
    pub clock: Arc<dyn Clock>,
    pub engine: EngineFactory,
}
impl RunAdapters {
    pub fn new(daemon: Arc<dyn DaemonConnection>, media: Arc<dyn MediaFactory>) -> Self {
        Self {
            daemon,
            media,
            keys: None,
            clock: Arc::new(TokioClock::default()),
            engine: Arc::new(|options| create_voice_engine(options)),
        }
    }
}
struct AvailableMedia {
    factory: ProcessMediaFactory,
    available: bool,
}
#[async_trait]
impl MediaFactory for AvailableMedia {
    async fn create_peer(&self) -> VoiceResult<Arc<dyn AudioPeer>> {
        if !self.available {
            return Err(VoiceError(format!(
                "The voice helper is not available for {}-{}.",
                if cfg!(target_os = "macos") {
                    "darwin"
                } else {
                    std::env::consts::OS
                },
                std::env::consts::ARCH
            )));
        }
        self.factory.create_peer().await
    }
}
pub async fn run_voice(mut options: RunVoiceOptions, frontend: Option<Frontend>) -> i32 {
    options.client.kind = felan_protocol::ClientKind::Headless;
    options.client.interaction_kinds = VOICE_INTERACTION_KINDS.to_vec();
    let config = RunConfig {
        target: options.target.clone(),
        cwd: options.cwd.clone(),
        background: options.background,
        call: options.call,
        focus: options.focus.clone(),
        cancel: options.cancel.clone(),
        idle_timeout: options.idle_timeout,
        startup_timeout: options.startup_timeout,
        log: options.log.clone(),
    };
    let client = match SessionClient::new(options.client) {
        Ok(client) => client,
        Err(e) => {
            log(&options.log, &e.to_string());
            return 1;
        }
    };
    let daemon = Arc::new(ClientConnection(Arc::new(ClientIo(client))));
    let available = felan_voice_media::native_helper_available()
        || options.helper.binary_override.is_some()
        || options
            .helper
            .env
            .get(std::ffi::OsStr::new("FELAN_VOICE_HELPER"))
            .is_some_and(|s| !s.is_empty())
        || std::env::var_os("FELAN_VOICE_HELPER").is_some_and(|s| !s.is_empty());
    let media = Arc::new(AvailableMedia {
        factory: ProcessMediaFactory::new(options.helper.clone()),
        available,
    });
    let keys = Arc::new(RestartableKeys::new(options.helper.clone(), false));
    let mut adapters = RunAdapters::new(daemon, media);
    adapters.keys = Some(keys.clone());
    let engine_factory = adapters.engine.clone();
    adapters.engine = Arc::new(move |engine_options| {
        keys.set_enabled(engine_options.settings.key == "right-option");
        let engine = engine_factory(engine_options);
        let keys = keys.clone();
        let subscription = engine.on_status(Arc::new(move |status| {
            keys.set_enabled(
                status
                    .settings
                    .as_ref()
                    .is_some_and(|s| s.key == "right-option"),
            )
        }));
        Arc::new(SubscribedEngine {
            engine,
            _subscription: subscription,
        })
    });
    let mut signals = match Signals::new(options.cancel.clone()) {
        Ok(signals) => signals,
        Err(e) => {
            adapters.daemon.close().await;
            log(&options.log, &e.0);
            return 1;
        }
    };
    let result = run_composed(config, frontend, adapters).await;
    signals.close().await;
    result
}

struct SubscribedEngine {
    engine: Arc<dyn VoiceEngineHandle>,
    _subscription: Subscription,
}
#[async_trait]
impl VoiceEngineHandle for SubscribedEngine {
    fn status(&self) -> Arc<VoiceStatus> {
        self.engine.status()
    }
    fn on_status(&self, listener: Listener<Arc<VoiceStatus>>) -> Subscription {
        self.engine.on_status(listener)
    }
    fn dispatch(&self, command: VoiceCommand) {
        self.engine.dispatch(command);
    }
    async fn close(&self) -> VoiceResult<()> {
        self.engine.close().await
    }
}
pub struct RunConfig {
    pub target: ControlTarget,
    pub cwd: String,
    pub background: bool,
    pub call: bool,
    pub focus: Option<String>,
    pub cancel: Cancellation,
    pub idle_timeout: Duration,
    pub startup_timeout: Duration,
    pub log: Log,
}

struct OwnerEngine {
    engine: Arc<dyn VoiceEngineHandle>,
    cancel: Cancellation,
}
#[async_trait]
impl VoiceEngineHandle for OwnerEngine {
    fn status(&self) -> Arc<VoiceStatus> {
        self.engine.status()
    }
    fn on_status(&self, listener: Listener<Arc<VoiceStatus>>) -> Subscription {
        self.engine.on_status(listener)
    }
    fn dispatch(&self, command: VoiceCommand) {
        if command == VoiceCommand::Shutdown {
            self.cancel.cancel();
        } else if !self.cancel.is_cancelled() {
            self.engine.dispatch(command);
        }
    }
    async fn close(&self) -> VoiceResult<()> {
        self.engine.close().await
    }
}
pub async fn run_composed(
    options: RunConfig,
    frontend: Option<Frontend>,
    adapters: RunAdapters,
) -> i32 {
    run_composed_for_platform(options, frontend, adapters, std::env::consts::OS).await
}
pub async fn run_composed_for_platform(
    options: RunConfig,
    frontend: Option<Frontend>,
    adapters: RunAdapters,
    platform: &str,
) -> i32 {
    let mut engine: Option<Arc<dyn VoiceEngineHandle>> = None;
    let mut remote: Option<Arc<RemoteVoiceEngine>> = None;
    let mut control: Option<ControlServer> = None;
    let cancel = options.cancel.clone();
    let mut daemon_closed = false;
    let mut early_failure = false;
    let work = async {
        let connected = adapters.daemon.connect().await;
        if cancel.is_cancelled() {
            return Ok(());
        }
        if !connected? {
            log(
                &options.log,
                "This Felan daemon has no voice support. Update Felan.",
            );
            early_failure = true;
            return Ok(());
        }
        let io = adapters.daemon.io();
        let store = Arc::new(DaemonSettingsStore::new_for(io.clone(), platform));
        let loaded = store.load().await;
        if cancel.is_cancelled() {
            return Ok(());
        }
        let settings = match loaded {
            Ok(Some(settings)) => settings,
            result => {
                let error = result.err().unwrap_or_else(|| {
                    VoiceError("No voice model is available. Check /login.".into())
                });
                log(&options.log, &error.0);
                early_failure = true;
                return Ok(());
            }
        };
        remote = connect_control(&options.target).await?;
        if cancel.is_cancelled() {
            return Ok(());
        }
        if let Some(handle) = &remote {
            engine = Some(handle.clone());
        } else {
            let sessions = Arc::new(Sessions::new(SessionsOptions::new(
                io.clone(),
                &options.cwd,
            )));
            let local = (adapters.engine)(EngineOptions {
                settings,
                sessions,
                broker: Arc::new(DaemonVoiceBroker::new(io)),
                media: adapters.media.clone(),
                keys: adapters.keys.clone(),
                clock: adapters.clock.clone(),
                settings_store: Some(store),
            });
            engine = Some(local.clone());
            let owner = Arc::new(OwnerEngine {
                engine: local.clone(),
                cancel: cancel.clone(),
            });
            match serve_control(owner, &options.target).await {
                Ok(server) => control = Some(server),
                Err(e) if e.0 == ALREADY_RUNNING => {
                    local.close().await?;
                    engine = None;
                    remote = connect_after_race(&options.target, options.startup_timeout, &cancel)
                        .await?;
                    let handle = remote.as_ref().ok_or(e)?;
                    engine = Some(handle.clone());
                }
                Err(e) => return Err(e),
            }
        }
        if control.is_none() {
            if options.background {
                return Ok(());
            }
            adapters.daemon.close().await;
            daemon_closed = true;
        }
        let engine = engine.as_ref().unwrap();
        if let Some(control) = control.as_ref().filter(|_| options.background) {
            start(&**engine, &options);
            wait_in_background(
                engine.clone(),
                control,
                &cancel,
                options.idle_timeout,
                &options.log,
                adapters.clock.clone(),
            )
            .await;
        } else {
            if remote.is_none() {
                remote = connect_control(&options.target).await?;
            }
            let handle = remote
                .as_ref()
                .ok_or_else(|| {
                    VoiceError("Could not connect to the voice control listener.".into())
                })?
                .clone();
            let frontend = frontend
                .ok_or_else(|| VoiceError("A foreground voice frontend is required.".into()))?;
            start(&*handle, &options);
            tokio::select! { biased;
                () = cancel.cancelled() => {},
                () = handle.lost.cancelled() => { log(&options.log, "The voice engine stopped."); cancel.cancel(); },
                result = frontend(handle.clone(), cancel.clone()) => result?,
            }
        }
        Ok::<(), VoiceError>(())
    };
    let result =
        tokio::select! { biased; () = cancel.cancelled() => Ok(()), result = work => result };
    let mut failure = result.err();
    if let Some(remote) = remote
        && let Err(e) = remote.close().await
    {
        failure = Some(e);
    }
    if let Some(engine) = engine
        && let Err(e) = engine.close().await
    {
        failure = Some(e);
    }
    if let Some(control) = control
        && let Err(e) = control.close().await
    {
        failure = Some(e);
    }
    if !daemon_closed {
        adapters.daemon.close().await;
    }
    if let Some(e) = failure {
        log(&options.log, &e.0);
        1
    } else {
        i32::from(early_failure)
    }
}
fn log(log: &Log, text: &str) {
    log(felan_client::ui::ui_text(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "));
}
fn start(engine: &dyn VoiceEngineHandle, options: &RunConfig) {
    if let Some(session) = &options.focus {
        engine.dispatch(VoiceCommand::Focus {
            session: Some(session.clone()),
        });
    }
    if options.call {
        engine.dispatch(VoiceCommand::CallStart);
    }
}
async fn connect_after_race(
    target: &ControlTarget,
    timeout: Duration,
    cancel: &Cancellation,
) -> VoiceResult<Option<Arc<RemoteVoiceEngine>>> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if cancel.is_cancelled() || tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        let mut target = target.clone();
        target.handshake_timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
        if let Some(engine) = connect_control(&target).await? {
            return Ok(Some(engine));
        }
        tokio::select! { () = cancel.cancelled() => return Ok(None), () = tokio::time::sleep_until(deadline.min(tokio::time::Instant::now() + Duration::from_millis(50))) => {} }
    }
}
pub async fn wait_in_background(
    engine: Arc<dyn VoiceEngineHandle>,
    control: &ControlServer,
    cancel: &Cancellation,
    idle_timeout: Duration,
    log_error: &Log,
    clock: Arc<dyn Clock>,
) {
    if cancel.is_cancelled() {
        return;
    }
    let notify = Arc::new(tokio::sync::Notify::new());
    let state = Arc::new(std::sync::Mutex::new(IdleState {
        off: engine.status().phase == VoiceCallPhase::Off,
        clients: control.clients(),
        deadline: None,
        previous_error: None,
        status_seen: false,
        clients_seen: false,
    }));
    type IdleCheck = Arc<dyn Fn(Option<Arc<VoiceStatus>>, Option<usize>, bool) + Send + Sync>;
    let check: IdleCheck = {
        let state = state.clone();
        let notify = notify.clone();
        let clock = clock.clone();
        let log_error = log_error.clone();
        Arc::new(move |status, clients, initial| {
            let mut state = state.lock().unwrap();
            let mut error = None;
            if let Some(status) = status
                && (!initial || !state.status_seen)
            {
                state.status_seen = true;
                state.off = status.phase == VoiceCallPhase::Off;
                if status.error != state.previous_error {
                    error = status.error.clone().filter(|error| !error.is_empty());
                    state.previous_error = status.error.clone();
                }
            }
            if let Some(clients) = clients
                && (!initial || !state.clients_seen)
            {
                state.clients_seen = true;
                state.clients = clients;
            }
            if state.off && state.clients == 0 {
                state
                    .deadline
                    .get_or_insert_with(|| clock.now() + idle_timeout);
            } else {
                state.deadline = None;
            }
            drop(state);
            if let Some(error) = error {
                log(&log_error, &error);
            }
            notify.notify_one();
        })
    };
    let changed = check.clone();
    let _subscription =
        engine.on_status(Arc::new(move |status| changed(Some(status), None, false)));
    let changed = check.clone();
    let _clients = control.on_clients(Arc::new(move |clients| changed(None, Some(clients), false)));
    check(Some(engine.status()), Some(control.clients()), true);
    loop {
        let deadline = state.lock().unwrap().deadline;
        let timer = async {
            if let Some(deadline) = deadline {
                clock.sleep_until(deadline).await;
            } else {
                futures::future::pending::<()>().await;
            }
        };
        tokio::select! { biased;
            () = cancel.cancelled() => return,
            () = notify.notified() => {},
            () = timer => {
                let state = state.lock().unwrap();
                if state.deadline == deadline && state.off && state.clients == 0 { return; }
            }
        }
    }
}
struct IdleState {
    off: bool,
    clients: usize,
    deadline: Option<Duration>,
    previous_error: Option<String>,
    status_seen: bool,
    clients_seen: bool,
}

struct Signals {
    stop: Cancellation,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Signals {
    fn new(cancel: Cancellation) -> VoiceResult<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        let mut interrupt = signal(SignalKind::interrupt()).map_err(error)?;
        let mut terminate = signal(SignalKind::terminate()).map_err(error)?;
        let stop = Cancellation::new();
        let done = stop.clone();
        let task = tokio::spawn(async move {
            tokio::select! { _ = interrupt.recv() => cancel.cancel(), _ = terminate.recv() => cancel.cancel(), () = done.cancelled() => {} }
        });
        Ok(Self {
            stop,
            task: Some(task),
        })
    }
    async fn close(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
