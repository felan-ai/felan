use super::*;
use felan_ext_memory::{
    MemoryExtension, checkpoint::create_session_checkpoint,
    local::coordinator::LocalMemoryAttachment,
};
use felan_extension::{
    Binding, ExtensionContext, HostActions, MessageOptions, Runner,
    hooks::{CustomMessage, SessionShutdown, SessionStart, ShutdownReason, StartReason},
    services::{
        Execution, ExecutionInput, HOST_WORKERS_SERVICE, MODELS_SERVICE, RUNTIME_LIFETIME_SERVICE,
        RuntimeLifecycle, RuntimeLifetime, SESSIONS_SERVICE, SessionsEvent, SessionsService,
    },
    ui::{
        Audience, ElementHandle, ExtensionUi, PresentOptions, RequestOptions, UiForm,
        UiRequestResult, UiStatus, UiStatusSeverity,
    },
};
use felan_protocol::UiActionSource;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::sync::Notify;

#[path = "control/runtime.rs"]
mod runtime;
use runtime::{ReadGate, RuntimeProbe};

fn control_fixture() -> Value {
    felan_json::parse(include_str!("../control.json")).unwrap()
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorded_control_cases_match_live_typescript() {
    let oracle = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/control-oracle.mjs");
    match Command::new("node").arg(oracle).status() {
        Ok(status) => assert!(status.success() || status.code() == Some(77)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: Node is absent")
        }
        Err(error) => panic!("Node: {error}"),
    }
}

#[tokio::test]
async fn control_commands_stay_detached_during_an_active_run() {
    let scratch = Scratch::new();
    let data = fixture();
    let case = data["journalCases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "control-active")
        .unwrap();
    let agent_dir = scratch.path.join("agent");
    let coordinator = LocalMemoryCoordinator::shared(agent_dir.clone()).unwrap();
    let hold = Arc::new(WorkerHold::default());
    let recorded = Arc::new(Mutex::new(json!({"requests":[]})));
    let model = Arc::new(ScriptedModel {
        model: serde_json::from_value(data["model"].clone()).unwrap(),
        result: recorded.clone(),
        journal_case: Some(false),
        classifier: None,
        hold: Some(hold.clone()),
    });
    let history = Arc::new(History {
        entries: case["journalEntries"].as_array().unwrap().clone(),
        ..Default::default()
    });
    let workers = Arc::new(Launcher);
    let factory = Arc::new(Factory {
        model: model.clone(),
    });
    let attachment = coordinator
        .attach(AttachmentOptions {
            runtime: scratch.runtime.clone(),
            sessions: history.clone(),
            workers: Some(workers.clone()),
            models: Some(model.clone()),
            worker_factory: Some(factory.clone()),
            persistent: false,
            scheduling: true,
            unavailable_reason: None,
            selected_model: None,
            scoped_models: None,
        })
        .unwrap();
    let ctx = ExtensionContext {
        cwd: scratch.path.to_string_lossy().into(),
        session_id: "a".into(),
        ..Default::default()
    };
    let ui = Arc::new(Probe {
        ctx: ctx.clone(),
        ..Default::default()
    });
    let mut binding = Binding::new(scratch.runtime.clone(), ui.clone());
    binding.agent_dir = agent_dir.to_string_lossy().into();
    binding.ui = ui.clone();
    binding.services.set(&SESSIONS_SERVICE, history).unwrap();
    binding.services.set(&MODELS_SERVICE, model).unwrap();
    binding
        .services
        .set(&HOST_WORKERS_SERVICE, workers)
        .unwrap();
    binding
        .services
        .set(&RUNTIME_LIFETIME_SERVICE, Arc::new(Lifetime))
        .unwrap();
    let mut runner = Runner::new(|err| panic!("{err:?}"));
    runner
        .load(&MemoryExtension::with_worker_factory(factory), &[], binding)
        .await
        .unwrap();
    runner
        .notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &ctx,
        )
        .await;
    let command = runner
        .commands()
        .into_iter()
        .find(|command| command.name == "memory")
        .unwrap()
        .command;
    let project = &scratch.path;
    attachment
        .record_checkpoint(
            project,
            serde_json::from_value(case["cursor"].clone()).unwrap(),
        )
        .await
        .unwrap();
    let running = attachment.run_now(project);
    tokio::pin!(running);
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::select! {
            _ = hold.entered.cancelled() => (),
            result = &mut running => panic!("Worker did not pause: {result:?}"),
        }
        (command.handler)("run", &ctx).await.unwrap();
        (command.handler)("disable", &ctx).await.unwrap();
        let current = attachment.status(project).await.status;
        let before = json!({"before": &*ui.notifications.lock().unwrap(), "state": current.state, "pending":current.pending_checkpoints});
        for (key, value) in before.as_object().unwrap() {
            assert_eq!(value, &case["activeControl"][key], "{key}");
        }
        hold.release.cancel();
        let status = running.await.unwrap();
        ui.reported.cancelled().await;
        let id = status.last_run_id.unwrap();
        let mut notifications = ui.notifications.lock().unwrap().clone();
        for event in &mut notifications {
            event["text"] = event["text"].as_str().unwrap().replace(&id, "<run>").into();
        }
        assert_eq!(json!(notifications), case["activeControl"]["notifications"]);
        assert_eq!(recorded.lock().unwrap()["requests"], case["requests"]);
    }).await.expect("Memory control case exceeded 30 seconds");
    runner
        .notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            &ctx,
        )
        .await;
    attachment.detach().await.unwrap();
}

struct Setup {
    scratch: Scratch,
    runtime: Arc<RuntimeProbe>,
    sessions: Arc<History>,
    probe: Arc<Probe>,
    calls: Arc<ServiceCalls>,
}

impl Setup {
    fn new(with_files: bool) -> Self {
        let scratch = Scratch::new();
        Self {
            runtime: Arc::new(RuntimeProbe::new(&scratch.path, with_files)),
            sessions: Arc::new(History {
                entries: control_fixture()["entries"].as_array().unwrap().clone(),
                ..Default::default()
            }),
            probe: Arc::default(),
            calls: Arc::default(),
            scratch,
        }
    }

    fn agent_dir(&self) -> PathBuf {
        self.scratch.path.join("agent")
    }

    fn context(&self, id: &str) -> ExtensionContext {
        ExtensionContext {
            cwd: self.scratch.path.to_string_lossy().into(),
            session_id: id.into(),
            ..Default::default()
        }
    }

    fn binding(&self, worker: bool, lifetime: Option<Arc<dyn RuntimeLifetime>>) -> Binding {
        let mut binding = Binding::new(self.runtime.clone(), self.probe.clone());
        binding.agent_dir = self.agent_dir().to_string_lossy().into();
        binding.ui = self.probe.clone();
        binding
            .services
            .set(&SESSIONS_SERVICE, self.sessions.clone())
            .unwrap();
        binding
            .services
            .set(&MODELS_SERVICE, self.calls.clone())
            .unwrap();
        if worker {
            binding
                .services
                .set(&HOST_WORKERS_SERVICE, self.calls.clone())
                .unwrap();
        }
        if let Some(lifetime) = lifetime {
            binding
                .services
                .set(&RUNTIME_LIFETIME_SERVICE, lifetime)
                .unwrap();
        }
        binding
    }

    fn extension(&self) -> MemoryExtension {
        MemoryExtension::with_worker_factory(self.calls.clone())
    }

    async fn runner(&self, worker: bool, lifetime: Option<Arc<dyn RuntimeLifetime>>) -> Runner {
        let mut runner = Runner::new(|err| panic!("{err:?}"));
        runner
            .load(&self.extension(), &[], self.binding(worker, lifetime))
            .await
            .unwrap();
        runner
    }

    fn attach(&self) -> LocalMemoryAttachment {
        LocalMemoryCoordinator::shared(self.agent_dir())
            .unwrap()
            .attach(AttachmentOptions {
                runtime: self.runtime.clone(),
                sessions: self.sessions.clone(),
                workers: None,
                models: None,
                worker_factory: None,
                persistent: false,
                scheduling: false,
                unavailable_reason: None,
                selected_model: None,
                scoped_models: None,
            })
            .unwrap()
    }

    async fn record(&self, attachment: &LocalMemoryAttachment, cwd: &Path, id: &str) {
        let cp =
            create_session_checkpoint(id, Some(id), Some("entry"), &self.sessions.entries).unwrap();
        attachment.record_checkpoint(cwd, cp).await.unwrap();
    }

    async fn project_dir(&self, attachment: &LocalMemoryAttachment) -> PathBuf {
        attachment
            .canonical_directory(&self.scratch.path)
            .await
            .unwrap()
            .parent()
            .unwrap()
            .to_owned()
    }

    async fn warm_recovery(&self, attachment: &LocalMemoryAttachment) {
        attachment.set_scope(None, true, None);
        let mut changes = attachment.subscribe();
        attachment.status(&self.scratch.path).await;
        tokio::time::timeout(Duration::from_secs(30), changes.changed())
            .await
            .expect("Fixture recovery did not finish")
            .unwrap();
        attachment.set_scope(None, false, None);
    }
}

async fn start(runner: &Runner, ctx: &ExtensionContext) {
    runner
        .notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            ctx,
        )
        .await;
}

async fn shutdown(runner: &Runner, ctx: &ExtensionContext) {
    runner
        .notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            ctx,
        )
        .await;
}

fn memory_command(runner: &Runner) -> felan_extension::Command {
    runner
        .commands()
        .into_iter()
        .find(|command| command.name == "memory")
        .unwrap()
        .command
}

fn write_json(path: &Path, value: &Value) {
    let staging = path.with_extension("fixture");
    fs::write(&staging, format!("{}\n", felan_json::to_string(value))).unwrap();
    fs::rename(staging, path).unwrap();
}

#[tokio::test]
async fn control_footer_refreshes_and_stops_after_shutdown() {
    let setup = Setup::new(true);
    let probe = &setup.probe;
    let cwd = &setup.scratch.path;
    let reader = setup.attach();
    setup.record(&reader, cwd, "one").await;
    setup.warm_recovery(&reader).await;
    let state_path = setup.project_dir(&reader).await.join("state.json");
    let runner = setup.runner(true, Some(Arc::new(Lifetime))).await;
    let ctx = setup.context("a");
    start(&runner, &ctx).await;
    setup.record(&reader, cwd, "two").await;
    probe
        .until("two pending checkpoints", |events| {
            events.contains(&json!(["status", "Memory: 2 pending"]))
        })
        .await;
    let mut state = felan_json::parse(&fs::read_to_string(&state_path).unwrap()).unwrap();
    state["pending"] = json!({});
    write_json(&state_path, &state);
    reader.set_selected_model(None);
    probe
        .until("cleared footer", |events| {
            events.contains(&json!(["remove", "memory"]))
        })
        .await;
    shutdown(&runner, &ctx).await;
    setup.record(&reader, cwd, "three").await;
    tokio::task::yield_now().await;
    assert_eq!(
        json!(probe.control_events()),
        control_fixture()["cases"]["footer"]
    );
    reader.detach().await.unwrap();
}

#[tokio::test]
async fn control_ignores_stale_shutdown_after_replacement() {
    let setup = Setup::new(true);
    let probe = &setup.probe;
    let cwd = &setup.scratch.path;
    let reader = setup.attach();
    setup.record(&reader, cwd, "one").await;
    setup.warm_recovery(&reader).await;
    let runner = setup.runner(true, Some(Arc::new(Lifetime))).await;
    let first = setup.context("first-view");
    let second = setup.context("second-view");
    start(&runner, &first).await;
    start(&runner, &second).await;
    shutdown(&runner, &first).await;
    setup.record(&reader, cwd, "two").await;
    probe
        .until("replacement footer", |events| {
            events.contains(&json!(["status", "Memory: 2 pending"]))
        })
        .await;
    shutdown(&runner, &second).await;
    shutdown(&runner, &setup.context("a")).await;
    assert_eq!(
        json!(probe.control_events()),
        control_fixture()["cases"]["stale-shutdown"]
    );
    reader.detach().await.unwrap();
}

#[tokio::test]
async fn control_newer_footer_refresh_wins_when_an_older_read_is_held() {
    let setup = Setup::new(true);
    let probe = &setup.probe;
    let cwd = &setup.scratch.path;
    let reader = setup.attach();
    setup.record(&reader, cwd, "one").await;
    setup.warm_recovery(&reader).await;
    let control = setup.project_dir(&reader).await.join("control.json");
    let runner = setup.runner(true, Some(Arc::new(Lifetime))).await;
    let ctx = setup.context("a");
    start(&runner, &ctx).await;
    let ReadGate {
        entered,
        release,
        finished,
    } = &*setup.runtime.hold_snapshot(control, 1);
    let elsewhere = cwd.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    setup.record(&reader, &elsewhere, "other").await;
    let outcome = tokio::time::timeout(Duration::from_secs(30), async {
        entered.cancelled().await;
        setup.record(&reader, cwd, "two").await;
        probe
            .until("newer footer", |events| {
                events.contains(&json!(["status", "Memory: 2 pending"]))
            })
            .await;
    })
    .await;
    release.cancel();
    outcome.expect("Newer footer waited for the held coordinator read");
    tokio::time::timeout(Duration::from_secs(30), finished.cancelled())
        .await
        .unwrap();
    shutdown(&runner, &ctx).await;
    assert_eq!(
        json!(probe.control_events()),
        control_fixture()["cases"]["ordered-refresh"]
    );
    reader.detach().await.unwrap();
}

#[tokio::test]
async fn control_reports_detached_storage_failure_without_leaking_it() {
    let setup = Setup::new(true);
    fs::write(setup.agent_dir(), "not a directory").unwrap();
    let runner = setup.runner(true, Some(Arc::new(Lifetime))).await;
    let ctx = setup.context("a");
    let command = memory_command(&runner);
    for args in [
        "disable",
        "enable",
        "status",
        "process",
        "runs",
        "retry",
        "run extra",
        "run",
    ] {
        (command.handler)(args, &ctx).await.unwrap();
    }
    let recorded = control_fixture()["cases"]["command-failure"]["events"].clone();
    let expected = recorded.as_array().unwrap();
    setup
        .probe
        .until("detached failure", |events| events.len() >= expected.len())
        .await;
    assert_eq!(setup.probe.events(), *expected);
    shutdown(&runner, &ctx).await;
}

#[tokio::test]
async fn control_warns_once_after_the_disable_record_becomes_readable() {
    let setup = Setup::new(true);
    let probe = &setup.probe;
    let cwd = &setup.scratch.path;
    let reader = setup.attach();
    setup.warm_recovery(&reader).await;
    let control = setup.project_dir(&reader).await.join("control.json");
    let held = control.with_extension("held");
    let recorded = control_fixture()["cases"]["unreadable-disable"].clone();
    write_json(&control, &recorded["input"]);
    fs::rename(&control, &held).unwrap();
    fs::create_dir(&control).unwrap();
    let runner = setup.runner(true, Some(Arc::new(Lifetime))).await;
    let ctx = setup.context("a");
    start(&runner, &ctx).await;
    assert_eq!(json!(probe.control_events()), recorded["unavailable"]);
    fs::remove_dir(&control).unwrap();
    fs::rename(held, control).unwrap();
    setup.record(&reader, cwd, "one").await;
    probe
        .until("startup warning", |events| {
            events.iter().any(|event| event[0] == "notify")
        })
        .await;
    setup.record(&reader, cwd, "two").await;
    probe
        .until("second disabled footer", |events| {
            events
                .iter()
                .filter(|event| **event == json!(["status", "Memory: disabled"]))
                .count()
                >= 2
        })
        .await;
    shutdown(&runner, &ctx).await;
    assert_eq!(json!(probe.control_events()), recorded["events"]);
    reader.detach().await.unwrap();
}

#[tokio::test]
async fn control_run_resets_only_active_backoff() {
    let cases = control_fixture();
    for name in ["active-backoff", "expired-backoff"] {
        let recorded = &cases["cases"][name];
        let setup = Setup::new(true);
        let reader = setup.attach();
        setup.warm_recovery(&reader).await;
        let control = setup.project_dir(&reader).await.join("control.json");
        write_json(&control, &recorded["input"]);
        let runner = setup.runner(true, Some(Arc::new(Lifetime))).await;
        let ctx = setup.context("a");
        start(&runner, &ctx).await;
        assert_eq!(
            json!(setup.probe.control_events()),
            recorded["initial"],
            "{name}"
        );
        (memory_command(&runner).handler)("run", &ctx)
            .await
            .unwrap();
        setup
            .probe
            .until("detached run result", |events| {
                events.iter().filter(|event| event[0] == "notify").count() >= 2
            })
            .await;
        assert_eq!(
            setup
                .probe
                .events()
                .into_iter()
                .filter(|event| event[0] == "notify")
                .nth(1)
                .unwrap(),
            recorded["report"],
            "{name}"
        );
        let persisted = felan_json::parse(&fs::read_to_string(control).unwrap()).unwrap();
        for field in ["consecutiveFailures", "nextRetryAt"] {
            assert_eq!(persisted[field], recorded[field], "{name}: {field}");
        }
        shutdown(&runner, &ctx).await;
        reader.detach().await.unwrap();
    }
}

#[tokio::test]
async fn memory_extension_loads_without_optional_capabilities() {
    let data = control_fixture();
    for missing in ["worker", "lifetime", "both", "files"] {
        let setup = Setup::new(missing != "files");
        let recorded = &data["cases"]["capabilities"][missing];
        let lifetime =
            (missing == "worker").then(|| Arc::new(Lifetime) as Arc<dyn RuntimeLifetime>);
        let runner = setup.runner(missing == "lifetime", lifetime).await;
        let ctx = setup.context("a");
        start(&runner, &ctx).await;
        let events = setup.probe.events();
        assert_eq!(
            events.iter().rfind(|event| event[0] == "status").unwrap(),
            &recorded["footer"],
            "{missing}"
        );
        (memory_command(&runner).handler)("run", &ctx)
            .await
            .unwrap();
        let is_report =
            |event: &&Value| event[0] == "notify" && event[2] != "Memory processing requested.";
        setup
            .probe
            .until("capability report", |events| {
                events.iter().any(|event| is_report(&event))
            })
            .await;
        assert_eq!(
            setup.probe.events().iter().find(is_report).unwrap(),
            &recorded["report"],
            "{missing}"
        );
        assert_eq!(
            json!(setup.calls.models.load(Ordering::Relaxed)),
            recorded["models"],
            "{missing}"
        );
        assert_eq!(
            json!(setup.calls.workers.load(Ordering::Relaxed)),
            recorded["workers"],
            "{missing}"
        );
        shutdown(&runner, &ctx).await;
    }
}

#[derive(Default)]
struct ServiceCalls {
    models: AtomicUsize,
    workers: AtomicUsize,
}

#[async_trait]
impl ModelsService for ServiceCalls {
    async fn get_available(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        self.models.fetch_add(1, Ordering::Relaxed);
        Ok(Vec::new())
    }
    async fn complete_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> Result<AssistantMessage> {
        panic!("unexpected completion")
    }
    fn stream_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> AssistantMessageEventStream {
        panic!("unexpected stream")
    }
    async fn get_available_images(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>> {
        panic!("unexpected image lookup")
    }
    async fn generate_images(
        &self,
        _: &ModelReference,
        _: ImagesContext,
        _: Option<&CancellationToken>,
    ) -> Result<AssistantImages> {
        panic!("unexpected image generation")
    }
}

#[async_trait]
impl WorkerLauncher for ServiceCalls {
    async fn open(&self, _: WorkerOptions) -> Result<Arc<dyn HostWorker>> {
        self.workers.fetch_add(1, Ordering::Relaxed);
        Err("unexpected worker".into())
    }
}

#[async_trait]
impl MemoryWorkerFactory for ServiceCalls {
    async fn open(
        &self,
        _: &dyn WorkerLauncher,
        _: MemoryWorkerRequest,
    ) -> Result<Arc<dyn HostWorker>> {
        self.workers.fetch_add(1, Ordering::Relaxed);
        Err("unexpected worker factory".into())
    }
}

#[tokio::test]
async fn memory_extension_rolls_back_after_lifetime_registration_fails() {
    struct RejectLifetime;
    impl RuntimeLifetime for RejectLifetime {
        fn register(&self, _: Arc<dyn RuntimeLifecycle>) -> Result<Release> {
            Err("Session open was aborted".into())
        }
    }
    let setup = Setup::new(true);
    let coordinator = LocalMemoryCoordinator::shared(setup.agent_dir()).unwrap();
    let weak = Arc::downgrade(&coordinator);
    let mut runner = Runner::new(|err| panic!("{err:?}"));
    let result = runner
        .load(
            &setup.extension(),
            &[],
            setup.binding(true, Some(Arc::new(RejectLifetime))),
        )
        .await;
    let recorded = control_fixture()["cases"]["rollback"].clone();
    assert_eq!(
        result.err().map(Value::String),
        Some(recorded["error"].clone())
    );
    assert!(runner.commands().is_empty());
    assert!(runner.capabilities().is_empty());
    assert!(!runner.has_handlers::<SessionStart>());
    assert!(!runner.has_handlers::<SessionShutdown>());
    drop(coordinator);
    assert_eq!(json!(weak.upgrade().is_none()), recorded["reusable"]);
    let replacement = setup.runner(true, Some(Arc::new(Lifetime))).await;
    let ctx = setup.context("a");
    start(&replacement, &ctx).await;
    assert_eq!(
        memory_command(&replacement).description,
        Some("Inspect local memory, run processing, or open the memory directory".into())
    );
    shutdown(&replacement, &ctx).await;
}

#[derive(Default)]
struct Probe {
    ctx: ExtensionContext,
    notifications: Mutex<Vec<Value>>,
    reported: CancellationToken,
    events: Mutex<Vec<Value>>,
    changed: Notify,
}

impl Probe {
    fn record(&self, event: Value) {
        self.events.lock().unwrap().push(event);
        self.changed.notify_one();
    }

    fn events(&self) -> Vec<Value> {
        self.events.lock().unwrap().clone()
    }

    fn control_events(&self) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|event| *event != json!(["status", "Memory unavailable"]))
            .collect()
    }

    async fn until(&self, description: &str, predicate: impl Fn(&[Value]) -> bool) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while !predicate(&self.events()) {
                self.changed.notified().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Missing {description} after {:?}", self.events()));
    }
}

#[async_trait]
impl HostActions for Probe {
    fn context(&self) -> ExtensionContext {
        self.ctx.clone()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        Ok(())
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        Ok(vec![])
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        Ok(())
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        Ok(false)
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl ExtensionUi for Probe {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, severity: UiStatusSeverity, text: &str) -> Result<()> {
        self.notifications
            .lock()
            .unwrap()
            .push(json!({"text":text,"level":severity}));
        self.record(json!(["notify", severity, text]));
        if text.starts_with("Local memory:") {
            self.reported.cancel();
        }
        Ok(())
    }
    async fn status(&self, item: UiStatus) -> Result<()> {
        self.record(json!(["status", item.fallback]));
        Ok(())
    }
    async fn remove_status(&self, id: &str) -> Result<()> {
        self.record(json!(["remove", id]));
        Ok(())
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        panic!("unexpected request")
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        panic!("unexpected view")
    }
}

struct Lifetime;
impl RuntimeLifetime for Lifetime {
    fn register(&self, _: Arc<dyn RuntimeLifecycle>) -> Result<Release> {
        Ok(Box::new(|| {}))
    }
}

#[async_trait]
impl SessionsService for History {
    async fn set_title_if_missing(
        &self,
        _: &str,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<bool> {
        panic!("unexpected title")
    }
    async fn create(
        &self,
        _: ExecutionInput,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        panic!("unexpected session creation")
    }
    async fn executions(&self, _: bool, _: PageOptions) -> SessionResult<Page<Execution>> {
        panic!("unexpected execution list")
    }
    async fn execution(
        &self,
        _: &str,
        _: bool,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        panic!("unexpected execution")
    }
    async fn steer(&self, _: &str, _: &str, _: Option<&CancellationToken>) -> SessionResult<()> {
        panic!("unexpected steer")
    }
    async fn cancel(
        &self,
        _: &str,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> SessionResult<()> {
        panic!("unexpected cancellation")
    }
    fn subscribe(&self, _: Arc<dyn Fn(SessionsEvent) + Send + Sync>) -> Release {
        panic!("unexpected subscription")
    }
}
