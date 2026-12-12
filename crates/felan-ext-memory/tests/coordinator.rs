mod worker_support;

use std::{
    collections::{HashMap, HashSet},
    fs,
    future::Future,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use felan_ext_memory::{
    contracts::LocalMemoryStatus,
    local::{
        coordinator::{
            AttachmentOptions, CoordinatorOptions, LocalMemoryAttachment, LocalMemoryCoordinator,
        },
        dreamer::{MemoryWorkerFactory, MemoryWorkerRequest},
        lease::{LocalMemoryLeaseOptions, acquire_local_memory_lease},
    },
};
use felan_extension::{
    Mode, Result,
    automation::Release,
    services::{
        AssistantImages, Checkpoint, HistoryInfo, HistoryPage, HistoryScope, HistoryState,
        HostWorker, ImageModelInfo, ImagesContext, ModelCallOptions, ModelsService, Page,
        PageOptions, Revision, SessionError, SessionErrorCode, SessionRef, SessionResult,
        SessionsHistory, SettleMode, TextModelInfo, WorkerLauncher, WorkerOptions,
    },
};
use felan_models::{AssistantMessage, AssistantMessageEventStream, Context, ModelReference};
use felan_runtime::{
    AgentRuntime, CancellationToken, FileReadOptions, FileWriteOptions, HostAgentRuntime,
    HostAgentRuntimeOptions, PathAccess,
};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::sync::{Notify, oneshot};
use worker_support::TestTranscript;

const SUMMARY: &[u8] = b"# Memory summary\n\nProcessed evidence.\n";
const TIMESTAMP: &str = "2026-01-02T03:04:05.000Z";
const MILLIS: i64 = 1767323045000;

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorded_coordinator_cases_match_live_typescript() {
    match Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/coordinator-oracle.mjs"
        ))
        .status()
    {
        Ok(status) => assert!(status.success() || status.code() == Some(77)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: Node is absent")
        }
        Err(error) => panic!("Node: {error}"),
    }
}

fn fixture() -> Value {
    felan_json::parse(include_str!("coordinator.json")).unwrap()
}

fn reference(id: &str) -> ModelReference {
    ModelReference {
        provider: "openai".into(),
        id: id.into(),
    }
}

struct Models;
#[async_trait]
impl ModelsService for Models {
    async fn get_available(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        Ok(["gpt-5-mini", "gpt-5-nano"]
            .into_iter()
            .map(|id| TextModelInfo {
                id: id.into(),
                name: id.into(),
                api: "openai-completions".into(),
                provider: "openai".into(),
                input: vec!["text".into()],
                cost: Default::default(),
                reasoning: false,
                thinking_level_map: None,
                context_window: 128000.0,
                max_tokens: 4096.0,
            })
            .collect())
    }
    async fn complete_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> Result<AssistantMessage> {
        panic!("Unexpected completion")
    }
    fn stream_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> AssistantMessageEventStream {
        panic!("Unexpected stream")
    }
    async fn get_available_images(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>> {
        panic!("Unexpected image model lookup")
    }
    async fn generate_images(
        &self,
        _: &ModelReference,
        _: ImagesContext,
        _: Option<&CancellationToken>,
    ) -> Result<AssistantImages> {
        panic!("Unexpected image generation")
    }
}

struct Launcher;
#[async_trait]
impl WorkerLauncher for Launcher {
    async fn open(&self, _: WorkerOptions) -> Result<Arc<dyn HostWorker>> {
        panic!("The test factory opens workers")
    }
}

type Calls = Vec<(String, String)>;
#[derive(Default)]
struct HistoryData {
    versions: Mutex<HashMap<String, usize>>,
    offline: Mutex<HashSet<String>>,
    calls: Mutex<Calls>,
    lists: AtomicUsize,
    list_offline: AtomicBool,
    recovery: Option<String>,
    recovery_entered: CancellationToken,
    recovery_signal: Mutex<Option<CancellationToken>>,
}
struct History {
    tag: String,
    data: Arc<HistoryData>,
}
impl History {
    fn version(&self, id: &str) -> usize {
        self.data
            .versions
            .lock()
            .unwrap()
            .get(id)
            .copied()
            .unwrap_or(1)
    }
    fn revision(&self, id: &str) -> Revision {
        Revision {
            session_id: id.into(),
            revision: "fixed".into(),
            branch: Some(format!("entry-{}", self.version(id))),
        }
    }
}
#[async_trait]
impl SessionsHistory for History {
    fn current(&self) -> SessionRef {
        SessionRef {
            id: "a".into(),
            root: "a".into(),
            parent: None,
        }
    }
    async fn list(&self, _: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        let count = self.data.lists.fetch_add(1, Ordering::SeqCst) + 1;
        if self.data.list_offline.load(Ordering::Acquire) {
            return Err(unavailable());
        }
        let ids = match self.data.recovery.as_deref() {
            None => &[][..],
            Some("offline") => return Err(unavailable()),
            Some("once") if count == 1 => return Err(unavailable()),
            Some("once") => &["bad", "child", "fresh", "root"][..],
            Some(_) => &["root"][..],
        };
        let now = OffsetDateTime::now_utc().unix_timestamp() * 1000;
        Ok(Page {
            items: ids
                .iter()
                .map(|id| HistoryInfo {
                    session: SessionRef {
                        id: (*id).into(),
                        root: (*id).into(),
                        parent: (*id == "child").then(|| "root".into()),
                    },
                    title: (*id).into(),
                    cwd: String::new(),
                    updated_at: if *id == "fresh" { now } else { now - 60_000 },
                    state: HistoryState::Closed,
                    diagnostic: None,
                })
                .collect(),
            next_cursor: None,
        })
    }
    async fn checkpoint(
        &self,
        id: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        if self.data.offline.lock().unwrap().contains(id) {
            return Err(unavailable());
        }
        Ok(Checkpoint {
            at: self.revision(id),
            byte_length: 0,
            transcript_digest: String::new(),
        })
    }
    async fn history(
        &self,
        id: &str,
        _: Option<&Revision>,
        options: PageOptions,
    ) -> SessionResult<HistoryPage> {
        self.data
            .calls
            .lock()
            .unwrap()
            .push((self.tag.clone(), id.into()));
        if self.data.recovery.as_deref() == Some("once") && id == "bad" {
            return Err(unavailable());
        }
        if matches!(
            self.data.recovery.as_deref(),
            Some("halt" | "reenable" | "dispose" | "drain")
        ) && self.data.lists.load(Ordering::SeqCst) == 1
        {
            let signal = options.signal.unwrap();
            *self.data.recovery_signal.lock().unwrap() = Some(signal.clone());
            self.data.recovery_entered.cancel();
            signal.cancelled().await;
            return Err(unavailable());
        }
        Ok(HistoryPage { at: self.revision(id), started_at: None, next_cursor: None,
            entries: (1..=self.version(id)).map(|i| json!({
                "type":"message", "id":format!("entry-{i}"),
                "parentId":(i > 1).then(|| format!("entry-{}", i - 1)), "timestamp":TIMESTAMP,
                "message":{"role":"user","content":format!("Evidence {id} {i}."),"timestamp":MILLIS},
            })).collect(),
        })
    }
}
fn unavailable() -> SessionError {
    SessionError::new(SessionErrorCode::Unavailable, None)
}

#[derive(Default)]
struct Workers(Mutex<Vec<Arc<Entered>>>, Notify);
struct Entered {
    owner: tokio::runtime::Id,
    source: Vec<String>,
    model: Option<String>,
    scope: Option<Vec<String>>,
    signal: CancellationToken,
    stop: Mutex<Option<oneshot::Sender<&'static str>>>,
    outcome: Mutex<Option<&'static str>>,
}
impl Entered {
    fn stop(&self, outcome: &'static str) {
        self.stop
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(outcome)
            .unwrap();
    }
    fn info(&self) -> Value {
        json!({"source":self.source,"model":self.model,"scope":self.scope,"outcome":*self.outcome.lock().unwrap()})
    }
}
struct WorkerFactory {
    workers: Arc<Workers>,
    selected: bool,
    scope: Option<Vec<String>>,
}
#[async_trait]
impl MemoryWorkerFactory for WorkerFactory {
    async fn open(
        &self,
        _: &dyn WorkerLauncher,
        request: MemoryWorkerRequest,
    ) -> Result<Arc<dyn HostWorker>> {
        Ok(Arc::new(Worker {
            transcript: TestTranscript::new(&request, "medium", || {
                OffsetDateTime::from_unix_timestamp(MILLIS / 1000).unwrap()
            }),
            request,
            workers: self.workers.clone(),
            selected: self.selected,
            scope: self.scope.clone(),
            active: Mutex::default(),
            outcome: Mutex::default(),
        }))
    }
}
struct Worker {
    transcript: TestTranscript,
    request: MemoryWorkerRequest,
    workers: Arc<Workers>,
    selected: bool,
    scope: Option<Vec<String>>,
    active: Mutex<Vec<String>>,
    outcome: Mutex<Option<&'static str>>,
}
impl Worker {
    fn interrupted(&self) -> bool {
        *self.outcome.lock().unwrap() == Some("interrupted")
    }
}
#[async_trait]
impl HostWorker for Worker {
    async fn abort(&self) -> Result<()> {
        Ok(())
    }
    async fn bind_extensions(&self, _: Mode) -> Result<()> {
        Ok(())
    }
    fn active_tools(&self) -> Result<Vec<String>> {
        Ok(self.active.lock().unwrap().clone())
    }
    fn set_active_tools(&self, active: Vec<String>) -> Result<()> {
        *self.active.lock().unwrap() = active;
        Ok(())
    }
    fn messages(&self) -> Result<Vec<Value>> {
        Ok(vec![
            json!({"role":"assistant","content":[{"type":"text","text":"Ready."}],"timestamp":MILLIS,
            "api":"openai-completions","provider":"openai","model":self.request.model.id,"stopReason":if self.interrupted() { "aborted" } else { "stop" }}),
        ])
    }
    fn transcript_entries(&self) -> Result<Arc<Vec<Arc<Value>>>> {
        self.transcript.entries()
    }
    fn append_custom_entry(&self, custom_type: &str, data: Option<Value>) -> Result<()> {
        self.transcript.append_custom(custom_type, data)
    }
    fn thinking_level(&self) -> Result<String> {
        Ok("medium".into())
    }
    fn subscribe(&self, _: Arc<dyn Fn(&Value) + Send + Sync>) -> Result<Release> {
        Ok(Box::new(|| ()))
    }
    async fn dispose(&self) -> Result<()> {
        Ok(())
    }
    async fn prompt(&self, _: &str) -> Result<()> {
        let manifest = self
            .request
            .runtime
            .read_file(
                Path::new(".dreaming/input/manifest.json"),
                &FileReadOptions::default(),
            )
            .await
            .map_err(|error| error.to_string())?;
        let manifest = felan_json::parse(std::str::from_utf8(&manifest).unwrap()).unwrap();
        let source = manifest["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|session| session["checkpoint"]["sessionId"].as_str().unwrap().into())
            .collect();
        let (stop, release) = oneshot::channel();
        let entered = Arc::new(Entered {
            owner: tokio::runtime::Handle::current().id(),
            source,
            model: self.selected.then(|| self.request.model.id.clone()),
            scope: self.scope.clone(),
            signal: self.request.signal.clone(),
            stop: Mutex::new(Some(stop)),
            outcome: Mutex::default(),
        });
        self.workers.0.lock().unwrap().push(entered.clone());
        self.workers.1.notify_one();
        let outcome = tokio::select! { biased; _ = entered.signal.cancelled() => "cancel", value = release => value.unwrap() };
        *entered.outcome.lock().unwrap() = Some(outcome);
        *self.outcome.lock().unwrap() = Some(outcome);
        if matches!(outcome, "success" | "interrupted") {
            for message in self.messages()? {
                self.transcript.append_message(message);
            }
        }
        match outcome {
            "success" => self
                .request
                .runtime
                .write_file(
                    Path::new(".memory/summary.md"),
                    SUMMARY,
                    &FileWriteOptions::default(),
                )
                .await
                .map_err(|error| error.to_string()),
            "failure" => Err("Worker inference failed".into()),
            "interrupted" => Ok(()),
            _ => Err("Worker cancelled".into()),
        }
    }
}

struct Scenario {
    name: String,
    _scratch: tempfile::TempDir,
    cwd: PathBuf,
    runtime: Arc<dyn AgentRuntime>,
    coordinator: Arc<LocalMemoryCoordinator>,
    workers: Arc<Workers>,
    data: Arc<HistoryData>,
    input: Value,
}
impl Scenario {
    fn new(name: &str) -> Self {
        let scratch = tempfile::Builder::new()
            .prefix("felan-memory-coordinator-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let cwd = root.join("workspace");
        fs::create_dir(&cwd).unwrap();
        let mut runtime = HostAgentRuntimeOptions::new(root.join("session"), root.join("agent"));
        runtime.path_access = PathAccess::Host;
        let recovery = name.strip_prefix("recovery-");
        let coordinator = Self::coordinator(name, &root);
        Self {
            name: name.into(),
            _scratch: scratch,
            cwd,
            runtime: Arc::new(HostAgentRuntime::new(&root, runtime).unwrap()),
            coordinator,
            workers: Arc::default(),
            data: Arc::new(HistoryData {
                recovery: recovery.map(str::to_owned),
                ..Default::default()
            }),
            input: fixture(),
        }
    }
    fn coordinator(name: &str, root: &Path) -> Arc<LocalMemoryCoordinator> {
        let mut options = CoordinatorOptions::new(root.join("agent"));
        let recovery = name.strip_prefix("recovery-");
        options.recover = recovery.is_some();
        options.enabled = recovery != Some("disabled");
        options.recovery_retry = Duration::from_millis(20);
        options.writer_retry = Duration::from_millis(100);
        if matches!(name, "offline-batch-bound" | "bounded-after-unreadable") {
            options.batch_size = 99;
        }
        if name == "automatic-backoff" {
            options.retry_delays = [Duration::from_millis(100); 2];
        }
        if name == "concurrent-attachments" {
            options.debounce = Duration::ZERO;
        }
        if name == "lease-compromised" {
            options.lease.stale_ms = 2000;
            options.lease.update_ms = 1000;
        }
        LocalMemoryCoordinator::new(options).unwrap()
    }
    async fn restart(&mut self) {
        self.coordinator.settle(SettleMode::Force).await.unwrap();
        self.coordinator = Self::coordinator(&self.name, self.cwd.parent().unwrap());
    }
    fn attach(
        &self,
        tag: &str,
        scheduling: bool,
        persistent: bool,
        selected: Option<&str>,
    ) -> LocalMemoryAttachment {
        let scope = selected.map(|id| vec![id.to_owned()]);
        self.coordinator
            .attach(AttachmentOptions {
                runtime: self.runtime.clone(),
                sessions: Arc::new(History {
                    tag: tag.into(),
                    data: self.data.clone(),
                }),
                models: Some(Arc::new(Models)),
                workers: Some(Arc::new(Launcher)),
                worker_factory: Some(Arc::new(WorkerFactory {
                    workers: self.workers.clone(),
                    selected: selected.is_some(),
                    scope,
                })),
                persistent,
                scheduling,
                unavailable_reason: None,
                selected_model: selected.map(reference),
                scoped_models: selected.map(|id| vec![reference(id)]),
            })
            .unwrap()
    }
    async fn record(&self, a: &LocalMemoryAttachment, id: &str, version: usize, changed: bool) {
        self.record_at(a, &self.cwd, id, version, changed).await;
    }
    async fn record_at(
        &self,
        a: &LocalMemoryAttachment,
        cwd: &Path,
        id: &str,
        version: usize,
        changed: bool,
    ) {
        self.data
            .versions
            .lock()
            .unwrap()
            .insert(id.into(), version);
        let mut checkpoint = self.input["checkpoints"][id][version - 1].clone();
        if changed {
            checkpoint["transcriptDigest"] = "f".repeat(64).into();
        }
        a.record_checkpoint(cwd, serde_json::from_value(checkpoint).unwrap())
            .await
            .unwrap();
    }
    async fn state(&self, a: &LocalMemoryAttachment) -> Value {
        summarize(a.status(&self.cwd).await)
    }
    async fn disk(&self, a: &LocalMemoryAttachment) -> Value {
        let path = a.canonical_directory(&self.cwd).await.unwrap();
        disk(&path)
    }
    fn run(
        &self,
        a: &LocalMemoryAttachment,
        retry: bool,
    ) -> tokio::task::JoinHandle<LocalMemoryStatus> {
        let a = a.clone();
        let cwd = self.cwd.clone();
        tokio::spawn(async move {
            if retry {
                a.retry_project(&cwd).await
            } else {
                a.run_now(&cwd).await
            }
            .unwrap()
        })
    }
    async fn worker(&self, index: usize) -> Arc<Entered> {
        until(&format!("worker {index}"), || async {
            self.workers.0.lock().unwrap().len() > index
        })
        .await;
        self.workers.0.lock().unwrap()[index].clone()
    }
    async fn worker_entered(&self, index: usize) -> Arc<Entered> {
        loop {
            if let Some(worker) = self.workers.0.lock().unwrap().get(index) {
                return worker.clone();
            }
            self.workers.1.notified().await;
        }
    }
    fn worker_count(&self) -> usize {
        self.workers.0.lock().unwrap().len()
    }
    fn worker_info(&self) -> Vec<Value> {
        self.workers
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|w| w.info())
            .collect()
    }
    fn calls(&self) -> Calls {
        self.data.calls.lock().unwrap().clone()
    }
    fn tags(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.calls()
            .into_iter()
            .filter_map(|(tag, _)| seen.insert(tag.clone()).then_some(tag))
            .collect()
    }
    async fn finish(&self, name: &str, actual: Value) {
        self.coordinator.settle(SettleMode::Force).await.unwrap();
        assert_eq!(actual, self.input["cases"][name], "{name}");
    }
}
fn summarize(status: LocalMemoryStatus) -> Value {
    json!([
        status.status.state,
        status.status.enabled,
        status.status.pending_checkpoints,
        status.consecutive_failures,
        status.status.last_processed_at.is_some()
    ])
}
fn metadata(path: &Path, file: &str) -> Value {
    felan_json::parse(&fs::read_to_string(path.parent().unwrap().join(file)).unwrap()).unwrap()
}
fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<_> = value
        .as_object()
        .into_iter()
        .flat_map(|map| map.keys().cloned())
        .collect();
    keys.sort();
    keys
}
fn disk(path: &Path) -> Value {
    let state = metadata(path, "state.json");
    let control = metadata(path, "control.json");
    json!([
        keys(&state["pending"]),
        keys(&state["processed"]),
        keys(&state["dropped"]),
        control["consecutiveFailures"],
        control["lastOutcome"]["status"]
    ])
}
async fn until<F: Future<Output = bool>>(milestone: &str, mut check: impl FnMut() -> F) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !check().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Timed out waiting for {milestone}"));
}

#[tokio::test(flavor = "current_thread")]
async fn concurrent_project_attachments_use_the_selected_drivers_runtime() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let f = Arc::new(Scenario::new("concurrent-attachments"));
        let a = f.attach("session", true, false, None);
        let owner = tokio::runtime::Handle::current().id();
        f.record(&a, "a", 1, false).await;
        let cwd = a.canonical_directory(&f.cwd).await.unwrap();
        let first = f.run(&a, false);
        let worker = f.worker_entered(0).await;
        let (joined, wait_for_join) = oneshot::channel();
        let (processed, wait_for_first) = oneshot::channel();
        let (drained, wait_for_drain) = oneshot::channel();
        let second = std::thread::spawn({
            let f = f.clone();
            move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        let b = f.attach("persistent", true, true, None);
                        let directory = b.canonical_directory(&f.cwd).await.unwrap();
                        joined
                            .send((directory, f.state(&b).await, b.busy()))
                            .unwrap();
                        wait_for_first.await.unwrap();
                        for id in ["b", "c", "d", "e", "f"] {
                            f.record(&b, id, 1, false).await;
                        }
                        let _ = wait_for_drain.await;
                        b.detach().await.unwrap();
                    });
            }
        });
        let (other_directory, status, busy) = wait_for_join.await.unwrap();
        let first_owner = worker.owner;
        worker.stop("success");
        first.await.unwrap();
        processed.send(()).unwrap();
        let worker = f.worker_entered(1).await;
        let automatic_owner = worker.owner;
        worker.stop("success");
        a.settle(SettleMode::Drain).await.unwrap();
        drained.send(()).unwrap();
        second.join().unwrap();
        assert_eq!(other_directory, cwd);
        let original = f.input["cases"]["handoff"]["active"].as_array().unwrap();
        assert_eq!(busy, original[1]);
        assert_eq!(status, json!(original[3..]));
        assert_eq!(first_owner, owner);
        assert_eq!(
            automatic_owner, owner,
            "automatic work must run on the chosen session's runtime"
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn coordinator_attachment_handoff_matches_typescript() {
    let f = Scenario::new("handoff");
    let a = f.attach("a", true, false, Some("gpt-5-mini"));
    let b = f.attach("b", true, false, Some("gpt-5-nano"));
    let reader = f.attach("reader", false, false, None);
    b.status(&f.cwd).await;
    let mut survivor = b.subscribe();
    let mut detached = a.subscribe();
    f.record(&a, "a", 1, false).await;
    let pending = f.state(&b).await;
    let changed = survivor.has_changed().unwrap();
    let running = f.run(&a, false);
    f.worker(0).await;
    let active = [
        vec![json!(a.busy()), json!(b.busy()), json!(reader.busy())],
        f.state(&b).await.as_array().unwrap().clone(),
    ]
    .concat();
    a.settle(SettleMode::Force).await.unwrap();
    running.await.unwrap();
    let after_force = f.disk(&b).await;
    a.detach().await.unwrap();
    detached.borrow_and_update();
    survivor.borrow_and_update();
    let running = f.run(&b, false);
    f.worker(1).await.stop("success");
    running.await.unwrap();
    let done = f.disk(&b).await;
    let read_only = f.state(&reader).await;
    f.finish("handoff", json!({"pending":pending,"changed":changed,"active":active,"afterForce":after_force,
        "done":done,"readOnly":read_only,"workers":f.worker_info(),"calls":f.tags(),
        "survivorNotified":survivor.has_changed().unwrap(),"detachedNotified":detached.has_changed().unwrap_or(false)})).await;
}

#[tokio::test]
async fn coordinator_drain_and_live_driver_preference_match_typescript() {
    for (name, all) in [("drain-coordinator", true), ("drain-attachment", false)] {
        let f = Scenario::new(name);
        let a = f.attach("session", true, false, None);
        let b = f.attach("persistent", true, true, None);
        a.status(&f.cwd).await;
        b.status(&f.cwd).await;
        f.record(&a, "a", 1, false).await;
        let run = f.run(&b, false);
        let worker = f.worker(0).await;
        let busy = [a.busy(), b.busy()];
        let draining = async {
            if all {
                f.coordinator.settle(SettleMode::Drain).await
            } else {
                a.settle(SettleMode::Drain).await
            }
            .unwrap()
        };
        let record = async {
            f.record(&a, "b", 1, false).await;
            worker.stop("success");
        };
        tokio::join!(biased; draining, record);
        run.await.unwrap();
        if all {
            a.run_now(&f.cwd).await.unwrap();
        } else {
            a.detach().await.unwrap();
            let run = f.run(&b, false);
            f.worker(1).await.stop("success");
            run.await.unwrap();
        }
        f.finish(
            name,
            json!({"busy":busy,"workers":f.worker_info(),"calls":f.tags(),"disk":f.disk(&b).await}),
        )
        .await;
    }
}

#[tokio::test]
async fn coordinator_retry_cancels_the_other_attachment_like_typescript() {
    let f = Scenario::new("reset-active");
    let a = f.attach("session", true, false, None);
    let b = f.attach("resetter", true, false, None);
    b.status(&f.cwd).await;
    f.record(&a, "a", 1, false).await;
    let first = f.run(&a, false);
    f.worker(0).await;
    let retry = f.run(&b, true);
    f.worker(1).await.stop("success");
    first.await.unwrap();
    retry.await.unwrap();
    f.finish(
        "reset-active",
        json!({"workers":f.worker_info(),"calls":f.tags(),"disk":f.disk(&b).await}),
    )
    .await;
}

#[tokio::test]
async fn persistent_coordinator_rearms_after_detach_like_typescript() {
    for (name, scheduled) in [
        ("updates-during-auto", true),
        ("updates-during-explicit", false),
    ] {
        let f = Scenario::new(name);
        let a = f.attach("session", true, false, None);
        let b = f.attach("persistent", true, true, None);
        b.status(&f.cwd).await;
        let mut early = Vec::new();
        for i in 1..=if scheduled { 5 } else { 1 } {
            f.record(&a, "a", i, false).await;
            if i < 5 {
                early.push(f.worker_count());
            }
        }
        let explicit = (!scheduled).then(|| f.run(&a, false));
        f.worker(0).await;
        for _ in 1..=5 {
            f.record(&b, "b", 1, false).await;
        }
        for id in ["c", "d", "e", "f"] {
            f.record(&b, id, 1, false).await;
        }
        a.detach().await.unwrap();
        if let Some(run) = explicit {
            run.await.unwrap();
        }
        f.worker(1).await.stop("success");
        until("persistent worker completion", || async { !b.busy() }).await;
        f.finish(
            name,
            json!({"early":early,"workers":f.worker_info(),"disk":f.disk(&b).await}),
        )
        .await;
    }
}

#[tokio::test]
async fn coordinator_interval_and_explicit_backoff_match_typescript() {
    let f = Scenario::new("publication-interval");
    let a = f.attach("session", true, false, None);
    for i in 1..=5 {
        f.record(&a, "a", i, false).await;
    }
    f.worker(0).await.stop("success");
    until("initial publication", || async {
        let disk = f.disk(&a).await;
        disk[0].as_array().unwrap().is_empty() && disk[4] == "success"
    })
    .await;
    for i in 6..=10 {
        f.record(&a, "a", i, false).await;
    }
    let waiting = f.state(&a).await;
    let run = f.run(&a, false);
    f.worker(1).await.stop("success");
    run.await.unwrap();
    f.finish(
        "publication-interval",
        json!({"waiting":waiting,"workers":f.worker_info(),"disk":f.disk(&a).await}),
    )
    .await;

    let f = Scenario::new("backoff");
    let a = f.attach("session", true, false, None);
    f.record(&a, "a", 1, false).await;
    let run = f.run(&a, false);
    f.worker(0).await.stop("failure");
    run.await.unwrap();
    let failure = f.disk(&a).await;
    let backoff = f.state(&a).await;
    let run = f.run(&a, false);
    f.worker(1).await.stop("failure");
    run.await.unwrap();
    let bypass = f.disk(&a).await;
    let run = f.run(&a, true);
    f.worker(2).await.stop("success");
    run.await.unwrap();
    f.finish(
        "backoff",
        json!({"failure":failure,"backoff":backoff,"bypass":bypass,"done":f.disk(&a).await}),
    )
    .await;
}

#[tokio::test]
async fn coordinator_drops_invalid_checkpoints_and_fills_the_batch_like_typescript() {
    let f = Scenario::new("bad-cursors");
    let a = f.attach("session", true, false, None);
    f.record(&a, "bad", 1, true).await;
    let all_invalid = summarize(a.run_now(&f.cwd).await.unwrap());
    let dropped = f.disk(&a).await;
    f.record(&a, "bad", 1, true).await;
    let duplicate = f.disk(&a).await;
    f.record(&a, "bad", 1, false).await;
    f.record(&a, "a", 1, false).await;
    f.record(&a, "b", 1, true).await;
    let run = f.run(&a, false);
    f.worker(0).await.stop("success");
    run.await.unwrap();
    f.finish("bad-cursors", json!({"allInvalid":all_invalid,"dropped":dropped,"duplicate":duplicate,"workers":f.worker_info(),"disk":f.disk(&a).await})).await;

    let f = Scenario::new("offline-batch-bound");
    let a = f.attach("session", true, false, None);
    f.data
        .offline
        .lock()
        .unwrap()
        .extend(["a".into(), "b".into()]);
    for id in ["a", "b", "c", "d"] {
        f.record(&a, id, 1, false).await;
    }
    let run = f.run(&a, false);
    f.worker(0).await.stop("success");
    run.await.unwrap();
    let offline = f.disk(&a).await;
    f.data.offline.lock().unwrap().clear();
    a.settle(SettleMode::Drain).await.unwrap();
    for id in ["e", "f", "g", "h", "i", "j"] {
        f.record(&a, id, 1, false).await;
    }
    let b = f.attach("persistent", true, true, None);
    let run = f.run(&b, false);
    f.worker(1).await.stop("success");
    run.await.unwrap();
    f.finish(
        "offline-batch-bound",
        json!({"offline":offline,"workers":f.worker_info(),"disk":f.disk(&b).await}),
    )
    .await;
}

#[tokio::test]
async fn coordinator_retries_external_writer_lease_like_typescript() {
    let f = Scenario::new("writer-resume");
    let a = f.attach("session", true, false, None);
    a.status(&f.cwd).await;
    let path = a.canonical_directory(&f.cwd).await.unwrap();
    let mut lease = acquire_local_memory_lease(
        f.runtime.clone(),
        path.parent().unwrap(),
        LocalMemoryLeaseOptions::default(),
    )
    .await
    .unwrap()
    .unwrap();
    for i in 1..=5 {
        f.record(&a, "a", i, false).await;
    }
    until("writer contention", || async {
        a.status(&f.cwd)
            .await
            .status
            .message
            .is_some_and(|message| message.contains("owns the memory writer"))
    })
    .await;
    assert_eq!(f.state(&a).await, f.input["cases"]["writerContention"]);
    lease.release().await.unwrap();
    f.worker(0).await.stop("success");
    // Publication writes the state file first and the outcome in the control file second.
    until("publication after writer release", || async {
        let disk = f.disk(&a).await;
        disk[0].as_array().unwrap().is_empty() && disk[4] == "success"
    })
    .await;
    f.finish(
        "writer-resume",
        json!({"workers":f.worker_info(),"disk":f.disk(&a).await}),
    )
    .await;
}

#[tokio::test]
async fn coordinator_startup_recovery_and_interruption_match_typescript() {
    for mode in [
        "once", "offline", "halt", "reenable", "dispose", "drain", "disabled",
    ] {
        let name = format!("recovery-{mode}");
        let f = Scenario::new(&name);
        let a = f.attach("session", true, false, None);
        let path = a.canonical_directory(&f.cwd).await.unwrap();
        let mut before = None;
        if mode == "disabled" {
            before = Some(f.data.lists.load(Ordering::SeqCst));
            f.coordinator.set_enabled(true).await.unwrap();
        }
        let mut aborted = false;
        if matches!(mode, "halt" | "reenable" | "dispose" | "drain") {
            until("recovery history entry", || async {
                f.data.recovery_entered.is_cancelled()
            })
            .await;
            let signal = f.data.recovery_signal.lock().unwrap().clone().unwrap();
            match mode {
                "dispose" => f.coordinator.settle(SettleMode::Force).await.unwrap(),
                "drain" => f.coordinator.settle(SettleMode::Drain).await.unwrap(),
                _ => f.coordinator.set_enabled(false).await.unwrap(),
            }
            until("recovery cancellation", || async { signal.is_cancelled() }).await;
            aborted = true;
            if mode == "reenable" {
                f.coordinator.set_enabled(true).await.unwrap();
            }
        }
        if matches!(mode, "once" | "reenable" | "disabled") {
            until("recovered root checkpoint", || async {
                keys(&metadata(&path, "state.json")["pending"]).len() == 1
            })
            .await;
        } else if mode == "offline" {
            until("second session listing", || async {
                f.data.lists.load(Ordering::SeqCst) == 2
            })
            .await;
        }
        let mut actual = json!({"lists":f.data.lists.load(Ordering::SeqCst),"calls":f.calls(),"aborted":aborted});
        if let Some(before) = before {
            actual["before"] = before.into();
        }
        if mode == "dispose" {
            actual["pending"] = json!(keys(&metadata(&path, "state.json")["pending"]));
        } else {
            actual["disk"] = disk(&path);
        }
        f.finish(&name, actual).await;
    }
}

#[tokio::test]
async fn shared_coordinator_registry_and_batch_validation_match_typescript() {
    let f = Scenario::new("registry");
    let path = f.cwd.join("registry");
    let first = LocalMemoryCoordinator::shared(path.clone()).unwrap();
    let second = LocalMemoryCoordinator::shared(path.join("unused/..")).unwrap();
    let separate = LocalMemoryCoordinator::shared(f.cwd.join("other")).unwrap();
    let options = || AttachmentOptions {
        runtime: f.runtime.clone(),
        sessions: Arc::new(History {
            tag: "registry".into(),
            data: f.data.clone(),
        }),
        models: None,
        workers: None,
        worker_factory: None,
        scheduling: false,
        persistent: false,
        unavailable_reason: None,
        selected_model: None,
        scoped_models: None,
    };
    let equal = Arc::ptr_eq(&first, &second);
    let separate = !Arc::ptr_eq(&first, &separate);
    drop(first);
    let attached = second.attach(options()).unwrap();
    attached.detach().await.unwrap();
    attached.detach().await.unwrap();
    second.settle(SettleMode::Force).await.unwrap();
    let closed = second.attach(options()).err().unwrap().to_string();
    let replacement = LocalMemoryCoordinator::shared(path).unwrap();
    assert_eq!(
        json!({"equal":equal,"separate":separate,"idempotent":true,"closed":closed,
        "replacement":!Arc::ptr_eq(&replacement, &second)}),
        f.input["registry"]
    );
    let mut invalid = CoordinatorOptions::new(f.cwd.join("invalid"));
    invalid.batch_size = 0;
    assert_eq!(
        json!(
            LocalMemoryCoordinator::new(invalid)
                .err()
                .unwrap()
                .to_string()
        ),
        f.input["batchError"]
    );
}

#[tokio::test]
async fn coordinator_keeps_evidence_offline_and_remembers_drops_after_restart() {
    let mut f = Scenario::new("offline-then-restart");
    let a = f.attach("session", true, false, None);
    f.data.list_offline.store(true, Ordering::Release);
    f.record(&a, "bad", 1, true).await;
    let blocked = summarize(a.run_now(&f.cwd).await.unwrap());
    let unavailable = f.disk(&a).await;
    f.data.list_offline.store(false, Ordering::Release);
    a.run_now(&f.cwd).await.unwrap();
    let dropped = f.disk(&a).await;
    f.restart().await;
    let b = f.attach("session", true, false, None);
    f.record(&b, "bad", 1, true).await;
    f.finish(
        "offline-then-restart",
        json!({"blocked":blocked,"unavailable":unavailable,"dropped":dropped,
        "restarted":f.disk(&b).await,"workers":f.worker_info()}),
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn coordinator_stops_before_model_work_when_run_diagnostics_are_unsafe() {
    let f = Scenario::new("retained-unsafe");
    let a = f.attach("session", true, false, None);
    f.record(&a, "a", 1, false).await;
    let path = a.canonical_directory(&f.cwd).await.unwrap();
    let outside = f.cwd.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), "preserve").unwrap();
    let runs = path.parent().unwrap().join("runs");
    fs::create_dir_all(&runs).unwrap();
    std::os::unix::fs::symlink(&outside, runs.join("unsafe-run")).unwrap();
    let status = summarize(a.run_now(&f.cwd).await.unwrap());
    f.finish(
        "retained-unsafe",
        json!({"status":status,"disk":f.disk(&a).await,"workers":f.worker_info(),
        "sentinel":fs::read_to_string(outside.join("sentinel")).unwrap()}),
    )
    .await;
}

#[tokio::test]
async fn persistent_coordinator_publishes_stored_work_with_the_typescript_batch_bound() {
    let mut f = Scenario::new("bounded-after-unreadable");
    let reader = f.attach("reader", false, false, None);
    f.data.offline.lock().unwrap().insert("a".into());
    for id in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"] {
        f.record(&reader, id, 1, false).await;
    }
    f.restart().await;
    let persistent = f.attach("persistent", true, true, None);
    persistent.status(&f.cwd).await;
    f.worker(0).await.stop("success");
    until("completion of bounded batch", || async {
        !persistent.busy()
    })
    .await;
    f.finish(
        "bounded-after-unreadable",
        json!({"disk":f.disk(&persistent).await,"workers":f.worker_info()}),
    )
    .await;
}

#[tokio::test]
async fn persistent_coordinator_rearms_interrupted_worker_with_and_without_restart() {
    for name in ["drain-restart", "worker-interrupted"] {
        let mut f = Scenario::new(name);
        let a = f.attach("persistent", true, true, None);
        for i in 1..=5 {
            f.record(&a, "a", i, false).await;
        }
        let first = f.worker(0).await;
        let attachment;
        let key;
        let cancelled;
        if name == "drain-restart" {
            tokio::join!(biased; async { f.coordinator.settle(SettleMode::Drain).await.unwrap() }, async { first.stop("interrupted"); });
            cancelled = f.disk(&a).await;
            key = "cancelled";
            f.restart().await;
            attachment = f.attach("persistent-restarted", true, true, None);
            attachment.status(&f.cwd).await;
        } else {
            first.stop("interrupted");
            f.worker(1).await;
            cancelled = f.disk(&a).await;
            key = "rearmed";
            attachment = a;
        }
        f.worker(1).await.stop("success");
        until("completion of resumed worker", || async {
            !attachment.busy()
        })
        .await;
        f.finish(
            name,
            json!({(key):cancelled,"workers":f.worker_info(),"disk":f.disk(&attachment).await}),
        )
        .await;
    }
}

#[tokio::test]
async fn coordinator_lease_compromise_aborts_worker_without_charging_failure() {
    let f = Scenario::new("lease-compromised");
    let a = f.attach("session", true, false, None);
    f.record(&a, "a", 1, false).await;
    let project = a.canonical_directory(&f.cwd).await.unwrap();
    let running = f.run(&a, false);
    f.worker(0).await;
    let future = OffsetDateTime::now_utc().unix_timestamp() * 1000 + 5000;
    f.runtime
        .files()
        .unwrap()
        .touch(
            &project.parent().unwrap().join("writer.lock"),
            future as f64,
        )
        .await
        .unwrap();
    let status = tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .unwrap()
        .unwrap();
    let message = status.status.message.clone();
    f.finish(
        "lease-compromised",
        json!({"status":summarize(status),"message":message,
        "workers":f.worker_info(),"disk":f.disk(&a).await}),
    )
    .await;
}

#[tokio::test]
async fn coordinator_automatic_backoff_and_durable_ceiling_are_project_scoped() {
    let mut f = Scenario::new("automatic-backoff");
    let a = f.attach("persistent", true, true, None);
    let other = f.cwd.join("other");
    fs::create_dir(&other).unwrap();
    f.record_at(&a, &other, "b", 1, false).await;
    for i in 1..=5 {
        f.record(&a, "a", i, false).await;
    }
    f.worker(0).await.stop("failure");
    let next = f.worker(1).await;
    let separate = disk(&a.canonical_directory(&other).await.unwrap());
    next.stop("failure");
    f.worker(2).await.stop("failure");
    until("automatic failure ceiling", || async { !a.busy() }).await;
    let disabled = f.state(&a).await;
    f.restart().await;
    let b = f.attach("persistent-after-restart", true, true, None);
    let persisted = f.state(&b).await;
    let reset = f.run(&b, true);
    f.worker(3).await.stop("success");
    reset.await.unwrap();
    f.finish(
        "automatic-backoff",
        json!({"separate":separate,"disabled":disabled,"persisted":persisted,
        "workers":f.worker_info(),"disk":f.disk(&b).await}),
    )
    .await;
}

#[tokio::test]
async fn persistent_coordinator_joins_existing_and_new_project_contexts() {
    for (name, before) in [("join-before", true), ("join-after", false)] {
        let f = Scenario::new(name);
        let reader = f.attach("reader", false, false, None);
        let separate = f.cwd.join("separate");
        fs::create_dir(&separate).unwrap();
        let join_project = async || {
            let persistent = f.attach("persistent", true, true, None);
            persistent.status(&f.cwd).await;
            persistent.status(&separate).await;
            persistent
        };
        let existing = if before {
            Some(join_project().await)
        } else {
            reader.status(&f.cwd).await;
            None
        };
        f.record_at(&reader, &separate, "b", 1, false).await;
        for i in 1..=5 {
            f.record(&reader, "a", i, false).await;
        }
        let persistent = match existing {
            Some(attachment) => attachment,
            None => join_project().await,
        };
        reader.detach().await.unwrap();
        f.worker(0).await.stop("success");
        until("completion after persistent attachment joins", || async {
            !persistent.busy()
        })
        .await;
        f.finish(
            name,
            json!({"separate":disk(&persistent.canonical_directory(&separate).await.unwrap()),
            "workers":f.worker_info(),"disk":f.disk(&persistent).await}),
        )
        .await;
    }
}
