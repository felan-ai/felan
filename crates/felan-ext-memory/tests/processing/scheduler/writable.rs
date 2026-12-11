use super::*;
use felan_extension::services::HistoryState;
use felan_runtime::{LoggerLevel, LoggerOptions, create_logger};
use std::{future::Future, sync::LazyLock};

static RECORDING: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(include_str!("../../scheduler.json")).unwrap());

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorded_scheduler_cases_match_live_typescript() {
    let oracle = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/scheduler-oracle.mjs");
    match Command::new("node").arg(oracle).status() {
        Ok(status) => assert!(status.success() || status.code() == Some(77)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: Node is absent")
        }
        Err(error) => panic!("Node: {error}"),
    }
}

fn compare(case: &str, actual: Value) {
    assert_eq!(actual, RECORDING["cases"][case], "{case}");
}

#[derive(Default)]
struct Calls {
    pages: Vec<Value>,
    checkpoints: Vec<String>,
    history: Vec<String>,
    selectors: Vec<&'static str>,
    warnings: Vec<String>,
    workers: Vec<ModelReference>,
    abort: usize,
    dispose: usize,
}

#[derive(Default)]
struct Input {
    paths: Mutex<Vec<(String, PathBuf)>>,
    page: Mutex<Option<String>>,
    calls: Mutex<Calls>,
}

#[async_trait]
impl SessionsHistory for Input {
    fn current(&self) -> SessionRef {
        session_ref("host")
    }
    async fn list(
        &self,
        scope: HistoryScope,
        options: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>> {
        let scope = match scope {
            HistoryScope::Root => "root",
            HistoryScope::Project => "project",
            HistoryScope::Visible => "visible",
        };
        self.calls
            .lock()
            .unwrap()
            .pages
            .push(json!([scope, options.cursor, options.limit]));
        let page = self.page.lock().unwrap();
        let first = page.is_some() && options.cursor.is_none();
        let items = self
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| page.as_ref().is_none_or(|page| (page == id) == first))
            .map(|(id, cwd)| HistoryInfo {
                session: session_ref(id),
                title: String::new(),
                cwd: cwd.to_str().unwrap().into(),
                updated_at: 0,
                state: HistoryState::Closed,
                diagnostic: None,
            })
            .collect();
        Ok(Page {
            items,
            next_cursor: first.then(|| "next".into()),
        })
    }
    async fn history(
        &self,
        id: &str,
        _: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        self.calls.lock().unwrap().history.push(id.into());
        Ok(HistoryPage {
            at: revision(id),
            entries: RECORDING["entries"].as_array().unwrap().clone(),
            started_at: None,
            next_cursor: None,
        })
    }
    async fn checkpoint(
        &self,
        id: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        self.calls.lock().unwrap().checkpoints.push(id.into());
        Ok(Checkpoint {
            at: revision(id),
            byte_length: 0,
            transcript_digest: String::new(),
        })
    }
}

fn session_ref(id: &str) -> SessionRef {
    SessionRef {
        id: id.into(),
        root: id.into(),
        parent: None,
    }
}

fn revision(id: &str) -> Revision {
    Revision {
        session_id: id.into(),
        revision: "fixed".into(),
        branch: Some("entry".into()),
    }
}

fn checkpoint(id: &str) -> SessionCheckpoint {
    felan_ext_memory::checkpoint::create_session_checkpoint(
        id,
        Some(id),
        Some("entry"),
        RECORDING["entries"].as_array().unwrap(),
    )
    .unwrap()
}

#[derive(Clone, Default)]
enum Scope {
    #[default]
    Unrestricted,
    Only(Vec<ModelReference>),
    Error(&'static str),
    Pending(CancellationToken),
}

struct Host {
    agent_dir: PathBuf,
    input: Arc<Input>,
    models: SessionModels,
    signal: CancellationToken,
    scope: Mutex<Scope>,
    calls: AtomicUsize,
    scope_pending: AtomicUsize,
}

struct PendingScope<'a>(&'a AtomicUsize);
impl Drop for PendingScope<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

#[async_trait]
impl HostMaintenance for Host {
    fn agent_dir(&self) -> &Path {
        &self.agent_dir
    }
    fn model_runtime(&self) -> &SessionModels {
        &self.models
    }
    fn signal(&self) -> CancellationToken {
        self.signal.clone()
    }
    async fn allowed_models(
        &self,
        signal: Option<&CancellationToken>,
    ) -> Result<Option<Vec<ModelReference>>> {
        assert_eq!(signal.unwrap().is_cancelled(), self.signal.is_cancelled());
        let scope = self.scope.lock().unwrap().clone();
        self.calls.fetch_add(1, Ordering::Release);
        match scope {
            Scope::Unrestricted => Ok(None),
            Scope::Only(models) => Ok(Some(models)),
            Scope::Error(error) => Err(error.into()),
            Scope::Pending(release) => {
                self.scope_pending.fetch_add(1, Ordering::Release);
                let _pending = PendingScope(&self.scope_pending);
                release.cancelled().await;
                Ok(None)
            }
        }
    }
    fn sessions(&self, selector: SessionsSelector) -> Result<Arc<dyn SessionsHistory>> {
        self.input
            .calls
            .lock()
            .unwrap()
            .selectors
            .push(match selector {
                SessionsSelector::All => "all",
                SessionsSelector::Project { .. } => "project",
            });
        Ok(self.input.clone())
    }
    fn workers(&self) -> &dyn WorkerLauncher {
        &Launcher
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum WorkerBehavior {
    #[default]
    Publish,
    InterruptOnce,
    Hold,
    InterruptOnRelease,
}

#[derive(Default)]
struct WorkerScript {
    behavior: WorkerBehavior,
    entered: CancellationToken,
    release: CancellationToken,
}

struct WritableFactory {
    input: Arc<Input>,
    script: WorkerScript,
}

#[async_trait]
impl MemoryWorkerFactory for WritableFactory {
    async fn open(
        &self,
        _: &dyn WorkerLauncher,
        request: MemoryWorkerRequest,
    ) -> Result<Arc<dyn HostWorker>> {
        let transcript = TestTranscript::new(&request, "medium", now);
        let first = {
            let mut calls = self.input.calls.lock().unwrap();
            calls.workers.push(request.model);
            calls.workers.len() == 1
        };
        Ok(Arc::new(WritableWorker {
            transcript,
            input: self.input.clone(),
            runtime: request.runtime,
            behavior: self.script.behavior,
            entered: self.script.entered.clone(),
            release: self.script.release.clone(),
            first,
            tools: Mutex::default(),
        }))
    }
}

struct WritableWorker {
    transcript: TestTranscript,
    input: Arc<Input>,
    runtime: Arc<dyn AgentRuntime>,
    behavior: WorkerBehavior,
    entered: CancellationToken,
    release: CancellationToken,
    first: bool,
    tools: Mutex<Vec<String>>,
}

#[async_trait]
impl HostWorker for WritableWorker {
    async fn abort(&self) -> Result<()> {
        self.input.calls.lock().unwrap().abort += 1;
        self.release.cancel();
        Ok(())
    }
    async fn bind_extensions(&self, mode: Mode) -> Result<()> {
        assert!(matches!(mode, Mode::Print));
        Ok(())
    }
    fn active_tools(&self) -> Result<Vec<String>> {
        Ok(self.tools.lock().unwrap().clone())
    }
    fn set_active_tools(&self, names: Vec<String>) -> Result<()> {
        *self.tools.lock().unwrap() = names;
        Ok(())
    }
    fn messages(&self) -> Result<Vec<Value>> {
        let interrupted = (self.behavior == WorkerBehavior::InterruptOnce && self.first)
            || self.behavior == WorkerBehavior::InterruptOnRelease;
        Ok(vec![
            json!({"role":"assistant", "stopReason":if interrupted { "aborted" } else { "stop" }}),
        ])
    }
    fn thinking_level(&self) -> Result<String> {
        Ok("medium".into())
    }
    fn transcript_entries(&self) -> Result<Arc<Vec<Arc<Value>>>> {
        self.transcript.entries()
    }
    fn append_custom_entry(&self, custom_type: &str, data: Option<Value>) -> Result<()> {
        self.transcript.append_custom(custom_type, data)
    }
    async fn prompt(&self, _: &str) -> Result<()> {
        self.entered.cancel();
        if matches!(
            self.behavior,
            WorkerBehavior::Hold | WorkerBehavior::InterruptOnRelease
        ) {
            self.release.cancelled().await;
        }
        for message in self.messages()? {
            self.transcript.append_message(message);
        }
        if (self.behavior == WorkerBehavior::InterruptOnce && self.first)
            || self.behavior == WorkerBehavior::InterruptOnRelease
        {
            return Ok(());
        }
        self.runtime
            .write_file(
                Path::new(".memory/summary.md"),
                RECORDING["summary"].as_str().unwrap().as_bytes(),
                &FileWriteOptions::default(),
            )
            .await
            .map_err(|error| error.to_string())
    }
    fn subscribe(&self, _: Listener) -> Result<Release> {
        Ok(Box::new(|| {}))
    }
    async fn dispose(&self) -> Result<()> {
        self.input.calls.lock().unwrap().dispose += 1;
        Ok(())
    }
}

struct Writable {
    scratch: Scratch,
    cwd: PathBuf,
    host: Arc<Host>,
    model: Arc<ScriptedModel>,
    factory: Arc<WritableFactory>,
}

impl Writable {
    fn new(behavior: WorkerBehavior) -> Self {
        let mut scratch = Scratch::new();
        let cwd = scratch.path.join("workspace");
        let agent_dir = scratch.path.join("agent");
        for path in [&cwd, &agent_dir] {
            fs::create_dir(path).unwrap();
        }
        let input = Arc::new(Input::default());
        let log_input = input.clone();
        let mut options =
            HostAgentRuntimeOptions::new(scratch.path.join("session"), agent_dir.clone());
        options.path_access = PathAccess::Host;
        options.logger = Some(create_logger(LoggerOptions {
            level: LoggerLevel::Warn,
            destination: Some(Arc::new(move |record| {
                log_input
                    .calls
                    .lock()
                    .unwrap()
                    .warnings
                    .push(record.msg.unwrap_or_default());
                Ok(())
            })),
            ..Default::default()
        }));
        scratch.runtime = Arc::new(HostAgentRuntime::new(&scratch.path, options).unwrap());
        let model: Model = serde_json::from_value(fixture()["model"].clone()).unwrap();
        assert_eq!(model.id, RECORDING["model"]["id"]);
        assert_eq!(model.provider, RECORDING["model"]["provider"]);
        fs::write(agent_dir.join("models.json"), felan_json::to_string(&json!({ "providers": {
            &model.provider: {"api":model.api,"baseUrl":model.base_url,"models":[{"id":model.id}]}
        }}))).unwrap();
        let registry = ModelRegistry::load(&agent_dir);
        assert!(
            registry.find(&model.provider, &model.id).is_some(),
            "{:?}",
            registry.diagnostics()
        );
        let host = Arc::new(Host {
            models: Runner::new(|err| panic!("{err:?}")).model_registry(Arc::new(registry)),
            agent_dir,
            input: input.clone(),
            signal: CancellationToken::new(),
            scope: Mutex::default(),
            calls: AtomicUsize::default(),
            scope_pending: AtomicUsize::default(),
        });
        let model = Arc::new(ScriptedModel {
            model,
            result: Arc::default(),
            journal_case: None,
            classifier: None,
            hold: None,
        });
        let factory = Arc::new(WritableFactory {
            input,
            script: WorkerScript {
                behavior,
                ..Default::default()
            },
        });
        Self {
            scratch,
            cwd,
            host,
            model,
            factory,
        }
    }
    fn scheduler(&self, options: MemorySchedulerOptions, writable: bool) -> Arc<MemoryScheduler> {
        MemoryScheduler::new(
            self.host.clone(),
            writable.then(|| self.model.clone() as Arc<dyn ModelsService>),
            MemorySchedulerOptions {
                runtime: Some(self.scratch.runtime.clone()),
                worker_factory: Some(self.factory.clone()),
                ..options
            },
        )
        .unwrap()
    }
    fn discovered(&self) -> Arc<MemoryScheduler> {
        self.scheduler(Default::default(), true)
    }
    fn explicit(&self, paths: Vec<PathBuf>, writable: bool) -> Arc<MemoryScheduler> {
        self.scheduler(
            MemorySchedulerOptions {
                projects: paths,
                discover: false,
                ..Default::default()
            },
            writable,
        )
    }
    fn scope(&self, scope: Scope) {
        *self.host.scope.lock().unwrap() = scope;
    }
    fn call<T>(&self, read: impl FnOnce(&Calls) -> T) -> T {
        read(&self.host.input.calls.lock().unwrap())
    }
    fn scan_count(&self) -> usize {
        self.host.calls.load(Ordering::Acquire)
    }
    fn coordinator(&self) -> Arc<LocalMemoryCoordinator> {
        LocalMemoryCoordinator::shared(self.host.agent_dir.clone()).unwrap()
    }
    fn attachment(
        &self,
        scheduling: bool,
    ) -> felan_ext_memory::local::coordinator::LocalMemoryAttachment {
        self.coordinator()
            .attach(AttachmentOptions {
                runtime: self.scratch.runtime.clone(),
                sessions: self.host.input.clone(),
                workers: Some(Arc::new(Launcher)),
                models: Some(self.model.clone()),
                worker_factory: Some(self.factory.clone()),
                persistent: false,
                scheduling,
                unavailable_reason: None,
                selected_model: None,
                scoped_models: None,
            })
            .unwrap()
    }
    async fn seed(&self, path: &Path, count: usize, pending: usize) -> LocalMemoryStore {
        fs::create_dir_all(path).unwrap();
        let identity = resolve_local_memory_project(self.scratch.runtime.as_ref(), path).await;
        let store = LocalMemoryStore::new(
            self.scratch.runtime.clone(),
            &self.host.agent_dir,
            identity,
            None,
        )
        .unwrap();
        store.initialize(now()).await.unwrap();
        for index in 0..count {
            let id = {
                let mut paths = self.host.input.paths.lock().unwrap();
                let id = format!("source-{}", paths.len());
                paths.push((id.clone(), path.to_owned()));
                id
            };
            if index < pending {
                store
                    .record_checkpoint_at(checkpoint(&id), now())
                    .await
                    .unwrap();
            }
        }
        store
    }
    async fn wake(&self) {
        let other = self.attachment(false);
        other
            .record_checkpoint(&self.cwd, checkpoint("late"))
            .await
            .unwrap();
        other.detach().await.unwrap();
    }
    async fn scan(&self, scheduler: &MemoryScheduler, delay: Duration) {
        let before = self.scan_count();
        tokio::time::pause();
        tokio::task::yield_now().await;
        tokio::time::advance(delay + Duration::from_millis(1)).await;
        tokio::time::resume();
        wait("scheduler rescan", async || {
            (self.scan_count() > before).then_some(())
        })
        .await;
        scheduler.status().await.unwrap();
    }
    async fn tick(&self, scheduler: &MemoryScheduler) {
        self.scan(scheduler, Duration::from_secs(600)).await;
    }
}

async fn wait<T, F: Future<Output = Option<T>>>(
    label: &str,
    mut condition: impl FnMut() -> F,
) -> T {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(value) = condition().await {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Timed out: {label}"))
}

async fn succeeded(store: &LocalMemoryStore) {
    wait("published memory", async || {
        let control = felan_json::parse(&fs::read_to_string(&store.control_path).unwrap()).unwrap();
        (control["lastOutcome"]["status"] == "success").then_some(())
    })
    .await;
}

async fn store_state(store: &LocalMemoryStore) -> Value {
    let control = store.read_control().await.unwrap().unwrap();
    let pending = store.pending_accepted_updates(|_| true).await.unwrap();
    json!({"pending":pending,"outcome":control["lastOutcome"]["status"],"failures":control["consecutiveFailures"]})
}

async fn published_files(store: &LocalMemoryStore) -> Value {
    let control = store.read_control().await.unwrap().unwrap();
    let run = control["lastOutcome"]["runId"].as_str().unwrap();
    let date = regex::Regex::new(r"20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z").unwrap();
    let normalize = |path| {
        date.replace_all(
            &fs::read_to_string(path).unwrap().replace(run, "<run>"),
            "<time>",
        )
        .into_owned()
    };
    json!({"state":normalize(&store.state_path),"control":normalize(&store.control_path),"summary":fs::read_to_string(store.current_directory.join("summary.md")).unwrap()})
}

async fn status(scheduler: &MemoryScheduler) -> Value {
    let local = &scheduler.status().await.unwrap()[0].status;
    let status = &local.status;
    json!({"enabled":status.enabled,"state":status.state,"pending":status.pending_checkpoints,"failures":local.consecutive_failures.unwrap_or(0),"message":status.message})
}

fn git(cwd: &Path) {
    fs::create_dir_all(cwd.join(".git/objects")).unwrap();
    fs::create_dir(cwd.join(".git/refs")).unwrap();
    fs::write(cwd.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
}

#[tokio::test]
async fn scheduler_publishes_without_a_live_session() {
    let f = Writable::new(WorkerBehavior::Publish);
    let store = f.seed(&f.cwd, 5, 5).await;
    let scheduler = f.discovered();
    let before = json!({"projects":scheduler.status().await.unwrap().len(),"scopes":f.scan_count(),"workerCount":f.call(|c| c.workers.len())});
    scheduler.activate().unwrap();
    scheduler.activate().unwrap();
    succeeded(&store).await;
    let attachment_count = scheduler.status().await.unwrap().len();
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare(
        "unattended-publication",
        json!({"before":before,"attachmentCount":attachment_count,"workers":f.call(|c| json!(c.workers)),
        "disposed":f.call(|c| c.dispose),"store":store_state(&store).await,"files":published_files(&store).await}),
    );
}

#[tokio::test]
async fn scheduler_publishes_after_a_coordinator_wake() {
    let f = Writable::new(WorkerBehavior::Publish);
    let scheduler = f.discovered();
    scheduler.activate().unwrap();
    let before = scheduler.status().await.unwrap().len();
    let store = f.seed(&f.cwd, 5, 5).await;
    f.wake().await;
    f.scan(&scheduler, Duration::from_secs(2)).await;
    succeeded(&store).await;
    let attachment_count = scheduler.status().await.unwrap().len();
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare(
        "late-publication",
        json!({"before":before,"attachmentCount":attachment_count,"workers":f.call(|c| json!(c.workers)),"store":store_state(&store).await}),
    );
}

#[tokio::test]
async fn scheduler_uses_custom_selector_for_explicit_project() {
    let f = Writable::new(WorkerBehavior::Publish);
    let selected = Arc::new(Mutex::new(Vec::new()));
    let selected_by_host = selected.clone();
    let cwd = f.cwd.clone();
    let scheduler = f.scheduler(
        MemorySchedulerOptions {
            discover: false,
            projects: vec![f.cwd.clone()],
            selector: Some(Arc::new(move |project| {
                selected_by_host
                    .lock()
                    .unwrap()
                    .push(project.canonical_root == cwd);
                SessionsSelector::All
            })),
            ..Default::default()
        },
        true,
    );
    scheduler.activate().unwrap();
    let status = status(&scheduler).await;
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare(
        "team-selector",
        json!({"team":*selected.lock().unwrap(),"selectors":f.call(|c| json!(c.selectors)),"status":status}),
    );
}

#[tokio::test]
async fn scheduler_materializes_paginated_history_inside_git_root() {
    let f = Writable::new(WorkerBehavior::Publish);
    git(&f.cwd);
    f.seed(&f.scratch.path.join("other"), 1, 0).await;
    let store = f.seed(&f.cwd.join("packages/app"), 5, 0).await;
    *f.host.input.page.lock().unwrap() = Some("source-0".into());
    let scheduler = f.explicit(vec![f.cwd.clone()], true);
    scheduler.activate().unwrap();
    succeeded(&store).await;
    let attachment_count = scheduler.status().await.unwrap().len();
    scheduler.settle(SettleMode::Drain).await.unwrap();
    let unique =
        |values: &[String]| json!(values.iter().collect::<std::collections::BTreeSet<_>>());
    compare(
        "nested-history-pages",
        json!({"pages":f.call(|c| json!(c.pages)),"checkpoint":f.call(|c| unique(&c.checkpoints)),
        "history":f.call(|c| unique(&c.history)),"store":store_state(&store).await,"attachmentCount":attachment_count}),
    );
}

#[tokio::test]
async fn scheduler_refreshes_only_explicit_roots_each_period() {
    let f = Writable::new(WorkerBehavior::Publish);
    f.seed(&f.scratch.path.join("other"), 1, 1).await;
    let nested = f.cwd.join("nested");
    f.seed(&nested, 1, 0).await;
    let scheduler = f.explicit(vec![nested.clone(), nested.join(".")], false);
    scheduler.activate().unwrap();
    let roots = async || {
        scheduler
            .status()
            .await
            .unwrap()
            .into_iter()
            .map(|member| {
                member
                    .project_root
                    .replace(f.scratch.path.to_str().unwrap(), "<base>")
            })
            .collect::<Vec<_>>()
    };
    let before = roots().await;
    git(&f.cwd);
    f.tick(&scheduler).await;
    let after = roots().await;
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare("explicit-roots", json!({"before":before,"after":after}));
}

#[tokio::test]
async fn scheduler_preserves_and_refreshes_model_scope() {
    let f = Writable::new(WorkerBehavior::Publish);
    let allowed = vec![ModelReference {
        provider: f.model.model.provider.clone(),
        id: f.model.model.id.clone(),
    }];
    f.scope(Scope::Only(allowed.clone()));
    let scheduler = f.explicit(vec![f.cwd.clone()], true);
    scheduler.activate().unwrap();
    let before = status(&scheduler).await;
    f.tick(&scheduler).await;
    let unchanged = status(&scheduler).await;
    f.scope(Scope::Only(Vec::new()));
    f.tick(&scheduler).await;
    let empty = status(&scheduler).await;
    let store = f.seed(&f.cwd, 5, 5).await;
    f.tick(&scheduler).await;
    let no_model = wait("empty model scope block", async || {
        let status = status(&scheduler).await;
        (status["state"] == "blocked").then_some(status)
    })
    .await;
    let blocked_store = store_state(&store).await;
    f.scope(Scope::Only(allowed));
    f.tick(&scheduler).await;
    succeeded(&store).await;
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare(
        "model-scope-change",
        json!({"before":before,"unchanged":unchanged,"empty":empty,"noModel":no_model,"blockedStore":blocked_store,
        "workers":f.call(|c| json!(c.workers)),"store":store_state(&store).await}),
    );
}

#[tokio::test]
async fn scheduler_retries_scope_failures_after_a_coordinator_wake() {
    for (name, error) in [
        (
            "scope-recovery-configuration-read",
            "injected scope read failure",
        ),
        ("scope-recovery-malformed-scope", "invalid model scope"),
    ] {
        let f = Writable::new(WorkerBehavior::Publish);
        let store = f.seed(&f.cwd, 5, 5).await;
        f.scope(Scope::Error(error));
        let scheduler = f.discovered();
        scheduler.activate().unwrap();
        let before = status(&scheduler).await;
        f.wake().await;
        f.scope(Scope::Unrestricted);
        f.scan(&scheduler, Duration::from_secs(2)).await;
        succeeded(&store).await;
        let attachment_count = scheduler.status().await.unwrap().len();
        scheduler.settle(SettleMode::Drain).await.unwrap();
        compare(
            name,
            json!({"before":before,"warnings":f.call(|c| json!(c.warnings)),"workers":f.call(|c| json!(c.workers)),
            "store":store_state(&store).await,"attachmentCount":attachment_count}),
        );
    }
}

#[tokio::test]
async fn scheduler_activation_does_not_wait_for_pending_scope() {
    let f = Writable::new(WorkerBehavior::Publish);
    let store = f.seed(&f.cwd, 5, 5).await;
    let release = CancellationToken::new();
    f.scope(Scope::Pending(release.clone()));
    let scheduler = f.discovered();
    scheduler.activate().unwrap();
    wait("pending model scope requested", async || {
        (f.scan_count() > 0).then_some(())
    })
    .await;
    let before = json!({"scopes":f.scan_count(),"listings":f.call(|c| c.pages.len()),"workers":f.call(|c| c.workers.len())});
    release.cancel();
    succeeded(&store).await;
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare(
        "pending-scope",
        json!({"before":before,"workers":f.call(|c| json!(c.workers)),"store":store_state(&store).await}),
    );
}

#[tokio::test]
async fn scheduler_bounds_or_aborts_hung_scope() {
    for (name, mode, abort) in [
        ("hung-scope-drain", SettleMode::Drain, false),
        ("hung-scope-dispose", SettleMode::Force, false),
        ("hung-scope-abort", SettleMode::Drain, true),
    ] {
        let f = Writable::new(WorkerBehavior::Publish);
        f.seed(&f.cwd, 1, 1).await;
        f.scope(Scope::Pending(CancellationToken::new()));
        let scheduler = f.discovered();
        tokio::time::pause();
        scheduler.activate().unwrap();
        tokio::task::yield_now().await;
        let listing = scheduler.status();
        tokio::pin!(listing);
        let before = json!({"listed":futures::poll!(&mut listing).is_ready(),"deadlines":f.host.scope_pending.load(Ordering::Acquire)});
        if abort {
            f.host.signal.cancel();
        } else {
            tokio::time::advance(Duration::from_millis(29_999)).await;
            assert!(
                futures::poll!(&mut listing).is_pending(),
                "scope wait ended before 30 seconds"
            );
            tokio::time::advance(Duration::from_millis(1)).await;
        }
        tokio::time::resume();
        let projects = tokio::time::timeout(Duration::from_secs(10), &mut listing)
            .await
            .unwrap()
            .unwrap()
            .len();
        let observed = if projects == 0 {
            Value::Null
        } else {
            status(&scheduler).await
        };
        let result = if matches!(mode, SettleMode::Force) {
            scheduler.dispose().await
        } else {
            scheduler.settle(mode).await
        };
        assert!(scheduler.status().await.unwrap().is_empty());
        compare(
            name,
            json!({"before":before,"status":observed,"error":result.err(),"projects":projects,
            "warnings":f.call(|c| json!(c.warnings)),"deadlines":f.host.scope_pending.load(Ordering::Acquire),"workers":f.call(|c| json!(c.workers))}),
        );
    }
}

#[tokio::test]
async fn scheduler_retries_an_interrupted_worker() {
    let f = Writable::new(WorkerBehavior::InterruptOnce);
    let store = f.seed(&f.cwd, 5, 5).await;
    let scheduler = f.discovered();
    scheduler.activate().unwrap();
    succeeded(&store).await;
    let attachment_count = scheduler.status().await.unwrap().len();
    let reactivation = scheduler.activate().err();
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare(
        "interrupted-worker",
        json!({"reactivation":reactivation,"workers":f.call(|c| json!(c.workers)),"disposed":f.call(|c| c.dispose),
        "store":store_state(&store).await,"attachmentCount":attachment_count}),
    );
}

#[tokio::test]
async fn scheduler_preserves_pending_updates_until_missing_root_returns() {
    for count in [1, 5] {
        let f = Writable::new(WorkerBehavior::Publish);
        let store = f.seed(&f.cwd, count, count).await;
        let moved = f.scratch.path.join("workspace-moved");
        fs::rename(&f.cwd, &moved).unwrap();
        let scheduler = f.discovered();
        scheduler.activate().unwrap();
        let blocked = wait("unavailable project root", async || {
            let status = status(&scheduler).await;
            (status["state"] == "blocked").then_some(status)
        })
        .await;
        let before = store_state(&store).await;
        f.tick(&scheduler).await;
        fs::rename(moved, &f.cwd).unwrap();
        f.tick(&scheduler).await;
        if count == 5 {
            succeeded(&store).await;
        }
        let recovered = wait("available project root", async || {
            let status = status(&scheduler).await;
            (status["state"] == "idle").then_some(status)
        })
        .await;
        scheduler.settle(SettleMode::Drain).await.unwrap();
        compare(
            &format!("missing-root-{count}"),
            json!({"blocked":blocked,"before":before,"recovered":recovered,
            "workers":f.call(|c| json!(c.workers)),"store":store_state(&store).await}),
        );
    }
}

#[tokio::test]
async fn scheduler_retries_project_initialization_without_duplicating_attachment() {
    let f = Writable::new(WorkerBehavior::Publish);
    let store = f.seed(&f.cwd, 5, 5).await;
    fs::remove_dir_all(&store.staging_directory).unwrap();
    fs::write(&store.staging_directory, "temporarily unavailable").unwrap();
    let scheduler = f.discovered();
    scheduler.activate().unwrap();
    let before = json!({"attachmentCount":scheduler.status().await.unwrap().len(),"workerCount":f.call(|c| c.workers.len())});
    fs::remove_file(&store.staging_directory).unwrap();
    f.tick(&scheduler).await;
    succeeded(&store).await;
    let attachment_count = scheduler.status().await.unwrap().len();
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare(
        "initialization-retry",
        json!({"before":before,"attachmentCount":attachment_count,"workers":f.call(|c| json!(c.workers)),"store":store_state(&store).await}),
    );
}

#[tokio::test]
async fn scheduler_drains_before_interrupt_and_escalates_to_force() {
    for (name, behavior) in [
        ("drain-host-abort", WorkerBehavior::InterruptOnRelease),
        ("drain-force", WorkerBehavior::Hold),
    ] {
        let f = Writable::new(behavior);
        let store = f.seed(&f.cwd, 5, 5).await;
        let scheduler = f.discovered();
        scheduler.activate().unwrap();
        tokio::time::timeout(
            Duration::from_secs(30),
            f.factory.script.entered.cancelled(),
        )
        .await
        .unwrap();
        let busy_before = scheduler.busy();
        if behavior == WorkerBehavior::InterruptOnRelease {
            f.host.signal.cancel();
        }
        let draining = scheduler.settle(SettleMode::Drain);
        tokio::pin!(draining);
        assert!(futures::poll!(&mut draining).is_pending());
        if behavior == WorkerBehavior::InterruptOnRelease {
            f.factory.script.release.cancel();
        } else {
            scheduler.settle(SettleMode::Force).await.unwrap();
        }
        draining.await.unwrap();
        compare(
            name,
            json!({"busyBefore":busy_before,"busyAfter":scheduler.busy(),"aborted":f.call(|c| c.abort),"disposed":f.call(|c| c.dispose),
            "attempts":f.call(|c| c.workers.len()),"store":store_state(&store).await,"closed":scheduler.activate().err()}),
        );
    }
}

#[tokio::test]
async fn scheduler_releases_only_its_own_attachments() {
    let f = Writable::new(WorkerBehavior::Hold);
    let scheduler = f.explicit(vec![f.cwd.clone()], true);
    scheduler.activate().unwrap();
    scheduler.status().await.unwrap();
    let other_root = f.scratch.path.join("other");
    let store = f.seed(&other_root, 5, 5).await;
    let coordinator = f.coordinator();
    let other = f.attachment(true);
    other.status(&other_root).await;
    tokio::time::timeout(
        Duration::from_secs(30),
        f.factory.script.entered.cancelled(),
    )
    .await
    .unwrap();
    let before = json!({"other":other.busy(),"shared":coordinator.has_active_work(),"scheduler":scheduler.busy()});
    scheduler.settle(SettleMode::Drain).await.unwrap();
    let weak = Arc::downgrade(&coordinator);
    drop(coordinator);
    let after = json!({"other":other.busy(),"scheduler":scheduler.busy(),"projects":scheduler.status().await.unwrap().len(),"coordinatorDisposed":weak.strong_count() == 0});
    f.factory.script.release.cancel();
    succeeded(&store).await;
    other.detach().await.unwrap();
    drop(other);
    wait("release shared coordinator", async || {
        (weak.strong_count() == 0).then_some(())
    })
    .await;
    compare(
        "attachment-ownership",
        json!({"before":before,"after":after,"coordinatorDisposed":weak.strong_count() == 0,"store":store_state(&store).await}),
    );
}
