use super::*;
use async_trait::async_trait;
use felan_extension::{
    Binding, Extension, ExtensionContext, HostActions, Init, MessageOptions, Runner,
    hooks::{CustomMessage, ShutdownReason, StartReason},
    services::{
        Checkpoint, ExecutionInput, ExecutionResult, ExecutionUsage, HistoryInfo, HistoryPage,
        HistoryScope, Page, Revision, SessionError, SessionErrorCode, SessionRef, SessionsHistory,
    },
};
use felan_models::Model;
use felan_runtime::{
    AgentRuntimeStorage, CancellationToken, ExecOptions, ExecResult, FileWriteOptions,
    ListFilesOptions, Logger, RuntimeKind, ShellOptions,
};
use std::{
    collections::BTreeMap,
    pin::{Pin, pin},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
};

const PATH: &str = "savings/explore-routing/child.json";

fn expected(name: &str) -> &'static Value {
    static CASES: OnceLock<Value> = OnceLock::new();
    CASES
        .get_or_init(|| felan_json::parse(include_str!("../../tests/savings.json")).unwrap())
        .get(name)
        .unwrap()
}

fn model(id: &str) -> ModelReference {
    ModelReference {
        provider: "test".into(),
        id: id.into(),
    }
}

fn usage() -> ExecutionUsage {
    ExecutionUsage {
        input: 10.0,
        output: 5.0,
        cache_read: 2.0,
        cache_write: 3.0,
        cache_write_1h: 1.0,
        cost: 0.4,
    }
}

fn running() -> Execution {
    Execution {
        id: "child".into(),
        parent: Some("parent".into()),
        label: Some("explore".into()),
        description: None,
        created_at: None,
        started_at: None,
        completed_at: None,
        completion_pending: None,
        model: Some(model("child")),
        usage: None,
        session: None,
        state: ExecutionState::Running,
        result: None,
    }
}

fn completed() -> Execution {
    Execution {
        state: ExecutionState::Completed,
        usage: Some(usage()),
        result: Some(ExecutionResult {
            text: "Found it".into(),
            error: None,
            truncated: false,
        }),
        ..running()
    }
}

type Row = Arc<dyn Fn() -> Execution + Send + Sync>;
type Listener = Arc<dyn Fn(SessionsEvent) + Send + Sync>;

fn row(build: impl Fn() -> Execution + Send + Sync + 'static) -> Row {
    Arc::new(build)
}

fn patch(overrides: impl Fn(&mut Execution) + Send + Sync + 'static) -> Row {
    row(move || {
        let mut record = completed();
        overrides(&mut record);
        record
    })
}

struct Pause(oneshot::Sender<()>, oneshot::Receiver<()>);
struct Gate(oneshot::Receiver<()>, oneshot::Sender<()>);

fn pause() -> (Pause, Gate) {
    let (begin, entered) = oneshot::channel();
    let (resume, wait) = oneshot::channel();
    (Pause(begin, wait), Gate(entered, resume))
}

impl Pause {
    async fn wait(self) {
        self.0.send(()).unwrap();
        self.1.await.unwrap();
    }
}

struct FakeSessions {
    current: String,
    page_size: usize,
    rows: Mutex<Vec<Row>>,
    queries: Mutex<Vec<(bool, Option<String>)>>,
    listener: Arc<Mutex<Option<Listener>>>,
    subscribe_calls: AtomicUsize,
    fail_listing: AtomicUsize,
    next_listing: Mutex<Option<Pause>>,
}

fn unavailable() -> SessionError {
    SessionError::new(SessionErrorCode::Unavailable, None)
}

impl FakeSessions {
    fn emit(&self, rows: Vec<Row>, event: SessionsEvent) {
        *self.rows.lock().unwrap() = rows;
        let listener = self.listener.lock().unwrap().clone();
        if let Some(listener) = listener {
            listener(event)
        }
    }

    fn block_listing(&self) -> Gate {
        let (pause, gate) = pause();
        *self.next_listing.lock().unwrap() = Some(pause);
        gate
    }

    fn queries(&self) -> Value {
        json!(*self.queries.lock().unwrap())
    }
}

#[async_trait]
impl SessionsHistory for FakeSessions {
    fn current(&self) -> SessionRef {
        SessionRef {
            id: self.current.clone(),
            root: "parent".into(),
            parent: None,
        }
    }
    async fn list(&self, _: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        unreachable!()
    }
    async fn history(
        &self,
        _: &str,
        _: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        unreachable!()
    }
    async fn checkpoint(
        &self,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        unreachable!()
    }
}

#[async_trait]
impl SessionsService for FakeSessions {
    async fn set_title_if_missing(
        &self,
        _: &str,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<bool> {
        unreachable!()
    }
    async fn create(
        &self,
        _: ExecutionInput,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        unreachable!()
    }
    async fn executions(
        &self,
        include_descendants: bool,
        options: PageOptions,
    ) -> SessionResult<Page<Execution>> {
        let offset: usize = options
            .cursor
            .as_deref()
            .map_or(0, |cursor| cursor.parse().unwrap());
        self.queries
            .lock()
            .unwrap()
            .push((include_descendants, options.cursor));
        if self.fail_listing.swap(0, Ordering::SeqCst) != 0 {
            return Err(unavailable());
        }
        let pause = self.next_listing.lock().unwrap().take();
        if let Some(pause) = pause {
            pause.wait().await;
            return Ok(Page {
                items: Vec::new(),
                next_cursor: None,
            });
        }
        let mut rows = self
            .rows
            .lock()
            .unwrap()
            .iter()
            .map(|build| build())
            .filter(|row| {
                include_descendants || row.parent.as_deref() == Some(self.current.as_str())
            })
            .collect::<Vec<_>>();
        let end = offset.saturating_add(self.page_size);
        let next_cursor = (end < rows.len()).then(|| end.to_string());
        let start = offset.min(rows.len());
        let end = end.min(rows.len());
        Ok(Page {
            items: rows.drain(start..end).collect(),
            next_cursor,
        })
    }
    async fn execution(
        &self,
        _: &str,
        _: bool,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        unreachable!()
    }
    async fn steer(&self, _: &str, _: &str, _: Option<&CancellationToken>) -> SessionResult<()> {
        unreachable!()
    }
    async fn cancel(
        &self,
        _: &str,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> SessionResult<()> {
        unreachable!()
    }
    fn subscribe(&self, listener: Listener) -> Release {
        self.subscribe_calls.fetch_add(1, Ordering::SeqCst);
        assert!(self.listener.lock().unwrap().replace(listener).is_none());
        let slot = self.listener.clone();
        Box::new(move || {
            slot.lock().unwrap().take();
        })
    }
}

#[derive(Default)]
struct Memory {
    files: Mutex<BTreeMap<String, String>>,
    fail: bool,
}

fn key(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

#[async_trait]
impl AgentRuntimeStorage for Memory {
    fn root(&self) -> &Path {
        Path::new("session")
    }
    async fn read_file(
        &self,
        path: &Path,
        options: &FileReadOptions,
    ) -> felan_runtime::Result<Vec<u8>> {
        assert_eq!(options.max_bytes, Some(MAX_BYTES));
        if !self.fail
            && let Some(value) = self.files.lock().unwrap().get(&key(path))
        {
            return Ok(value.as_bytes().to_vec());
        }
        Err(felan_runtime::Error::message("unreadable"))
    }
    async fn write_file(&self, path: &Path, bytes: &[u8]) -> felan_runtime::Result<()> {
        if self.fail {
            return Err(felan_runtime::Error::message("unwritable"));
        }
        self.files
            .lock()
            .unwrap()
            .insert(key(path), String::from_utf8(bytes.to_vec()).unwrap());
        Ok(())
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn list_files(
        &self,
        _: &Path,
        _: &ListFilesOptions,
    ) -> felan_runtime::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, path: &Path, recursive: bool) -> felan_runtime::Result<()> {
        assert_eq!(path, Path::new(DIRECTORY));
        assert!(recursive);
        Ok(())
    }
    async fn remove(&self, _: &Path, _: bool) -> felan_runtime::Result<()> {
        unreachable!()
    }
}

struct Runtime(Arc<Memory>);

#[async_trait]
impl AgentRuntime for Runtime {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        Path::new("workspace")
    }
    fn logger(&self) -> &dyn Logger {
        unreachable!()
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        assert_eq!(scope, StorageScope::Session);
        &*self.0
    }
    async fn exec(
        &self,
        _: &str,
        _: &[String],
        _: &ExecOptions,
    ) -> felan_runtime::Result<ExecResult> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> felan_runtime::Result<ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> felan_runtime::Result<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(
        &self,
        _: &Path,
        _: &[u8],
        _: &FileWriteOptions,
    ) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn list_files(
        &self,
        _: &Path,
        _: &ListFilesOptions,
    ) -> felan_runtime::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> felan_runtime::Result<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> felan_runtime::Result<Option<String>> {
        unreachable!()
    }
}

struct Actions;

#[async_trait]
impl HostActions for Actions {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}

#[derive(Default)]
struct Reporter {
    reports: Mutex<Vec<Value>>,
    next: Mutex<Option<Pause>>,
    fail: bool,
}

fn outcome(outcome: SavingsOutcome) -> Value {
    let mut value = json!({"model": outcome.model});
    if let Some(usage) = outcome.tokens {
        value["tokens"] = json!({"input": usage.input, "output": usage.output, "cacheRead": usage.cache_read, "cacheWrite": usage.cache_write, "cacheWrite1h": usage.cache_write_1h});
    }
    if let Some(cost) = outcome.cost_usd {
        value["costUsd"] = json!(cost);
    }
    value
}

#[async_trait]
impl SavingsReporter for Reporter {
    async fn report(&self, report: SavingsMeasurement) -> Result<()> {
        assert!(matches!(report.category, SavingsCategory::ModelRouting));
        assert!(matches!(report.kind, ComparisonKind::EstimatedBaseline));
        assert!(report.calls.is_none() && report.tool.is_none());
        self.reports.lock().unwrap().push(json!({
            "category": "model-routing", "operation": report.operation,
            "baseline": outcome(report.baseline), "actual": outcome(report.actual),
            "basis": {"kind": "estimated-baseline", "method": report.method},
            "dimensions": {"techniques": report.techniques},
        }));
        let pause = self.next.lock().unwrap().take();
        if let Some(pause) = pause {
            pause.wait().await;
        }
        if self.fail {
            Err("reporter unavailable".into())
        } else {
            Ok(())
        }
    }
}

struct ExtensionProbe {
    sessions: Arc<FakeSessions>,
    registered: Mutex<Option<Arc<Savings>>>,
}

#[async_trait]
impl Extension for ExtensionProbe {
    fn name(&self) -> &str {
        "savings-probe"
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        *self.registered.lock().unwrap() = register(&init.api, self.sessions.clone())?;
        Ok(())
    }
}

struct Fixture {
    sessions: Arc<FakeSessions>,
    reporter: Arc<Reporter>,
    storage: Arc<Memory>,
    tracker: Option<Arc<Savings>>,
    runner: Runner,
}

impl Fixture {
    async fn new() -> Self {
        Self::load(Arc::default(), "parent", Vec::new(), 100, false, false).await
    }

    async fn load(
        storage: Arc<Memory>,
        current: &str,
        rows: Vec<Row>,
        page_size: usize,
        fail: bool,
        disabled: bool,
    ) -> Self {
        let sessions = Arc::new(FakeSessions {
            current: current.into(),
            page_size,
            rows: Mutex::new(rows),
            queries: Mutex::default(),
            listener: Arc::default(),
            subscribe_calls: AtomicUsize::new(0),
            fail_listing: AtomicUsize::new(usize::from(fail)),
            next_listing: Mutex::default(),
        });
        let reporter = Arc::new(Reporter {
            fail,
            ..Reporter::default()
        });
        let mut runner = Runner::new(|err| panic!("{err:?}"));
        let probe = ExtensionProbe {
            sessions: sessions.clone(),
            registered: Mutex::default(),
        };
        let mut binding = Binding::new(Arc::new(Runtime(storage.clone())), Arc::new(Actions));
        if !disabled {
            binding.automation.savings = Some(reporter.clone());
        }
        runner.load(&probe, &[], binding).await.unwrap();
        Self {
            sessions,
            reporter,
            storage,
            tracker: probe.registered.into_inner().unwrap(),
            runner,
        }
    }

    fn tracker(&self) -> &Savings {
        self.tracker.as_deref().unwrap()
    }

    async fn start(&self) {
        self.runner
            .notify(
                &mut SessionStart {
                    reason: StartReason::Startup,
                    previous_session_file: None,
                },
                &ExtensionContext::default(),
            )
            .await;
    }

    async fn shutdown(&self) {
        self.runner
            .notify(
                &mut SessionShutdown {
                    reason: ShutdownReason::Quit,
                    target_session_file: None,
                },
                &ExtensionContext::default(),
            )
            .await;
    }

    async fn track(&self, id: &str, parent: ModelReference) {
        self.tracker()
            .track_spawn(parent, async {
                Ok(Execution {
                    id: id.into(),
                    ..running()
                })
            })
            .await
            .unwrap();
    }

    async fn track_child(&self) {
        self.track("child", model("parent")).await
    }

    fn emit(&self, rows: Vec<Row>) {
        self.sessions
            .emit(rows, SessionsEvent::Execution("child".into()));
    }

    async fn settle(&self) {
        let tracker = self.tracker();
        let ticket = tracker.reserve(&mut tracker.schedule.lock().unwrap());
        ticket.acquire().await;
    }

    async fn observe(&self, rows: Vec<Row>) {
        self.emit(rows);
        self.settle().await;
    }

    fn reports(&self) -> Value {
        json!(*self.reporter.reports.lock().unwrap())
    }

    fn snapshot(&self) -> Value {
        json!({"reports": self.reports(), "files": *self.storage.files.lock().unwrap()})
    }

    fn check(&self, name: &str) {
        assert_eq!(
            felan_json::to_string(&self.snapshot()),
            felan_json::to_string(expected(name)),
            "{name}"
        );
    }
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[tokio::test]
async fn reports_exact_cross_model_measurement_once() {
    let f = Fixture::new().await;
    f.start().await;
    f.track_child().await;
    f.emit(vec![row(completed)]);
    f.emit(vec![row(completed)]);
    f.settle().await;
    f.observe(vec![row(completed)]).await;
    f.shutdown().await;
    f.check("duplicate");
}

#[tokio::test]
async fn skips_disqualified_executions() {
    for (name, record) in [
        (
            "same-model",
            patch(|r| {
                r.model = Some(ModelReference {
                    provider: "TEST".into(),
                    id: "PARENT".into(),
                })
            }),
        ),
        ("non-explore", patch(|r| r.label = Some("general".into()))),
        (
            "empty",
            patch(|r| r.result.as_mut().unwrap().text = "\u{feff} \n ".into()),
        ),
        ("failed", patch(|r| r.state = ExecutionState::Failed)),
        ("cancelled", patch(|r| r.state = ExecutionState::Cancelled)),
        ("queued", patch(|r| r.state = ExecutionState::Queued)),
        ("running", patch(|r| r.state = ExecutionState::Running)),
    ] {
        let f = Fixture::new().await;
        f.start().await;
        f.track_child().await;
        f.observe(vec![record]).await;
        f.shutdown().await;
        f.check(name);
    }

    let f = Fixture::new().await;
    f.start().await;
    f.track_child().await;
    f.observe(vec![patch(|r| {
        r.model = None;
        r.usage = None;
    })])
    .await;
    f.observe(vec![patch(|r| r.model = None)]).await;
    f.observe(vec![patch(|r| r.usage.as_mut().unwrap().cost = 0.5)])
        .await;
    f.shutdown().await;
    f.check("missing-model-usage-zero");
}

#[tokio::test]
async fn advances_failed_and_negative_intervals_without_claiming_them() {
    let f = Fixture::new().await;
    f.start().await;
    f.track_child().await;
    f.observe(vec![patch(|r| r.state = ExecutionState::Failed)])
        .await;
    f.observe(vec![row(running)]).await;
    f.observe(vec![patch(|r| {
        r.usage = Some(ExecutionUsage {
            input: 11.0,
            output: 7.0,
            cache_read: 5.0,
            cache_write: 7.0,
            cache_write_1h: 6.0,
            cost: 0.5,
        })
    })])
    .await;
    f.shutdown().await;
    f.check("failed-continuation");

    for (index, key) in USAGE_KEYS.into_iter().enumerate() {
        let reset = move |r: &mut Execution| {
            let u = r.usage.as_mut().unwrap();
            *[
                &mut u.input,
                &mut u.output,
                &mut u.cache_read,
                &mut u.cache_write,
                &mut u.cache_write_1h,
                &mut u.cost,
            ][index] = 0.0;
        };
        let f = Fixture::new().await;
        f.start().await;
        f.track_child().await;
        f.observe(vec![patch(|r| r.state = ExecutionState::Failed)])
            .await;
        f.observe(vec![patch(reset)]).await;
        assert_eq!(f.reports(), json!([]));
        f.observe(vec![patch(move |r| {
            reset(r);
            r.usage.as_mut().unwrap().output += 1.0
        })])
        .await;
        f.shutdown().await;
        f.check(&format!("negative-{key}"));
    }
}

#[tokio::test]
async fn restores_parent_and_terminal_watermark_across_reload() {
    for absent in [true, false] {
        let first = Fixture::new().await;
        first.start().await;
        first.track_child().await;
        if !absent {
            first.observe(vec![row(completed)]).await;
        }
        first.shutdown().await;
        let next = Fixture::load(
            first.storage.clone(),
            "parent",
            vec![row(completed)],
            100,
            false,
            false,
        )
        .await;
        next.start().await;
        let name = if absent {
            "restored-parent"
        } else {
            "restored-watermark"
        };
        if !absent {
            assert_eq!(next.reports(), json!([]));
            next.observe(vec![patch(|r| r.usage.as_mut().unwrap().output = 7.0)])
                .await;
        }
        next.shutdown().await;
        next.check(name);
    }

    let f = Fixture::load(
        Arc::default(),
        "parent",
        vec![row(completed)],
        100,
        false,
        false,
    )
    .await;
    f.start().await;
    f.observe(vec![row(running)]).await;
    f.observe(vec![patch(|r| r.usage.as_mut().unwrap().output = 10.0)])
        .await;
    f.shutdown().await;
    f.check("unrecorded-parent");
}

#[tokio::test]
async fn paginates_only_direct_children_in_shared_storage() {
    let outer = Fixture::load(Arc::default(), "parent", vec![], 1, false, false).await;
    let inner = Fixture::load(outer.storage.clone(), "child", vec![], 100, false, false).await;
    outer.track_child().await;
    outer.track("sibling", model("parent")).await;
    inner.track("nested", model("child")).await;
    outer.start().await;
    inner.start().await;
    let rows = vec![
        row(completed),
        patch(|r| r.id = "sibling".into()),
        patch(|r| {
            r.id = "nested".into();
            r.parent = Some("child".into());
            r.model = Some(model("parent"));
        }),
    ];
    outer.observe(rows.clone()).await;
    inner.observe(rows).await;
    outer.shutdown().await;
    inner.shutdown().await;
    let mut result = outer.snapshot();
    result["nested"] = inner.reports();
    result["queries"] = outer.sessions.queries();
    assert_eq!(
        felan_json::to_string(&result),
        felan_json::to_string(expected("pagination"))
    );
}

#[tokio::test]
async fn tolerates_bad_storage_and_encodes_execution_ids() {
    let oversized = format!(
        r#"{{"version":1,"entry":{{"executionId":"child","padding":"{}"}}}}"#,
        "x".repeat(MAX_BYTES)
    );
    for (name, content) in [
        ("corrupt", "not json"),
        ("version", r#"{"version":2}"#),
        (
            "invalid",
            r#"{"version":1,"entry":{"executionId":"child","usage":{"input":-1}}}"#,
        ),
        (
            "null-parent",
            r#"{"version":1,"entry":{"executionId":"child","parentModel":null}}"#,
        ),
        ("oversized", &oversized),
    ] {
        let f = Fixture::new().await;
        f.storage
            .files
            .lock()
            .unwrap()
            .insert(PATH.into(), content.into());
        f.start().await;
        f.track_child().await;
        f.observe(vec![row(completed)]).await;
        f.shutdown().await;
        f.check(name);
    }

    let f = Fixture::new().await;
    f.start().await;
    let id = "a/../🌟!?%";
    f.track(id, model("parent")).await;
    f.observe(vec![patch(move |r| r.id = id.into())]).await;
    f.shutdown().await;
    f.check("encoded-id");
}

#[tokio::test]
async fn isolates_storage_listing_and_reporter_failures() {
    let storage = Arc::new(Memory {
        fail: true,
        ..Memory::default()
    });
    let f = Fixture::load(storage, "parent", vec![], 100, true, false).await;
    f.start().await;
    f.track_child().await;
    f.observe(vec![row(completed)]).await;
    f.observe(vec![row(completed)]).await;
    f.shutdown().await;
    f.check("failures");
}

#[tokio::test]
async fn coalesces_execution_bursts_into_one_pending_scan() {
    let f = Fixture::new().await;
    f.start().await;
    f.track_child().await;
    let Gate(entered, resume) = f.sessions.block_listing();
    f.emit(vec![]);
    entered.await.unwrap();
    for _ in 0..5 {
        f.emit(vec![row(completed)]);
    }
    resume.send(()).unwrap();
    f.settle().await;
    f.shutdown().await;
    assert_eq!(&f.sessions.queries(), expected("burstQueries"));
    f.check("burst");
}

#[tokio::test]
async fn subscribes_lazily_and_ignores_history_events() {
    let f = Fixture::new().await;
    f.start().await;
    f.start().await;
    let before = f.sessions.subscribe_calls.load(Ordering::SeqCst);
    f.track_child().await;
    f.sessions
        .emit(vec![row(completed)], SessionsEvent::History("child".into()));
    f.settle().await;
    let after = f.sessions.subscribe_calls.load(Ordering::SeqCst);
    assert_eq!(
        &json!({"before": before, "after": after, "queries": f.sessions.queries()}),
        expected("lazySubscribe")
    );
    f.shutdown().await;
    f.check("lazy-subscribe");
}

#[tokio::test]
async fn unsubscribes_before_draining_pending_reports_at_shutdown() {
    let f = Fixture::new().await;
    f.start().await;
    f.track_child().await;
    let (pause, Gate(entered, resume)) = pause();
    *f.reporter.next.lock().unwrap() = Some(pause);
    let owner = Handle::current().id();
    let sessions = f.sessions.clone();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                assert_ne!(Handle::current().id(), owner);
                sessions.emit(
                    vec![row(completed)],
                    SessionsEvent::Execution("child".into()),
                );
            });
    })
    .join()
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(15), entered)
        .await
        .expect("the report must run after the event publisher's runtime exits")
        .unwrap();
    let mut shutdown = pin!(f.shutdown());
    let done = poll_once(shutdown.as_mut()).is_ready();
    let listeners = usize::from(f.sessions.listener.lock().unwrap().is_some());
    assert_eq!(
        &json!({"done": done, "listeners": listeners}),
        expected("shutdownPending")
    );
    resume.send(()).unwrap();
    shutdown.await;
    f.emit(vec![patch(|r| r.usage.as_mut().unwrap().input = 100.0)]);
    f.settle().await;
    f.check("shutdown");
}

#[tokio::test]
async fn does_not_register_without_a_savings_reporter() {
    let f = Fixture::load(Arc::default(), "parent", vec![], 100, false, true).await;
    let mut hooks = Vec::new();
    if f.runner.has_handlers::<SessionStart>() {
        hooks.push("session_start");
    }
    if f.runner.has_handlers::<SessionShutdown>() {
        hooks.push("session_shutdown");
    }
    assert_eq!(
        &json!({"tracker": f.tracker.is_some(), "hooks": hooks}),
        expected("missing-reporter")
    );
}

#[tokio::test]
async fn captures_the_spawn_model_and_ignores_failed_or_untracked_admissions() {
    let f = Fixture::new().await;
    f.start().await;
    let mut parent = model("parent");
    let child = f
        .tracker()
        .track_spawn(parent.clone(), async {
            parent = model("child");
            Ok(Execution {
                model: Some(parent.clone()),
                ..running()
            })
        })
        .await
        .unwrap();
    assert_eq!(child.model, Some(model("child")));
    f.emit(vec![row(completed)]);
    f.shutdown().await;
    f.check("spawn-model");

    for name in ["untracked", "missing-parent", "failed-admission"] {
        let f = Fixture::new().await;
        f.start().await;
        if name == "missing-parent" {
            f.track(
                "child",
                ModelReference {
                    provider: String::new(),
                    id: String::new(),
                },
            )
            .await;
        }
        if name == "failed-admission" {
            let error = f
                .tracker()
                .track_spawn(model("parent"), async { Err(unavailable()) })
                .await
                .err()
                .unwrap();
            assert!(matches!(error.code, SessionErrorCode::Unavailable));
        }
        assert!(f.storage.files.lock().unwrap().is_empty());
        f.emit(vec![row(completed)]);
        f.shutdown().await;
        f.check(name);
    }
}

#[tokio::test]
async fn serializes_fast_completion_after_recording_the_admission() {
    let f = Fixture::load(
        Arc::default(),
        "parent",
        vec![patch(|r| r.id = "earlier".into())],
        100,
        false,
        false,
    )
    .await;
    f.start().await;
    let Gate(entered, resume) = f.sessions.block_listing();
    f.emit(vec![]);
    entered.await.unwrap();
    let create_entered = AtomicUsize::new(0);
    let mut spawning = pin!(f.tracker().track_spawn(model("parent"), async {
        create_entered.store(1, Ordering::SeqCst);
        f.emit(vec![row(completed)]);
        Ok(completed())
    }));
    assert!(poll_once(spawning.as_mut()).is_pending());
    assert_eq!(
        &json!(create_entered.load(Ordering::SeqCst) != 0),
        expected("fastAdmissionEnteredWhileBusy")
    );
    resume.send(()).unwrap();
    spawning.await.unwrap();
    f.shutdown().await;
    f.check("fast-admission");
}

#[tokio::test]
async fn canceling_a_queued_spawn_does_not_block_reconciliation() {
    let f = Fixture::new().await;
    f.start().await;
    f.track_child().await;
    let Gate(entered, resume) = f.sessions.block_listing();
    f.emit(vec![]);
    entered.await.unwrap();
    {
        let mut canceled = pin!(
            f.tracker()
                .track_spawn(model("parent"), async { unreachable!() })
        );
        assert!(poll_once(canceled.as_mut()).is_pending());
    }
    f.emit(vec![row(completed)]);
    resume.send(()).unwrap();
    f.shutdown().await;
    f.check("duplicate");
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn savings_recording_matches_the_typescript_original() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/savings.mjs");
    match std::process::Command::new("node").arg(script).status() {
        Ok(status) => assert!(
            status.success(),
            "explore savings oracle exited with {status}"
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: Node is unavailable for the explore savings oracle.")
        }
        Err(err) => panic!("could not run the explore savings oracle: {err}"),
    }
}
