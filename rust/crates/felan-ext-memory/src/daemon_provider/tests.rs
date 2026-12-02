use super::*;
use felan_extension::{Runner, providers::SessionModels, services::HistoryState};
use felan_models::{ModelReference, ModelRegistry};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::atomic::AtomicUsize};

struct History {
    paths: Vec<PathBuf>,
    paginated: bool,
    calls: Mutex<Vec<Value>>,
}

fn session(id: &str) -> SessionRef {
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
        branch: None,
    }
}

#[async_trait]
impl SessionsHistory for History {
    fn current(&self) -> SessionRef {
        session("host")
    }

    async fn list(
        &self,
        scope: HistoryScope,
        options: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>> {
        assert!(matches!(scope, HistoryScope::Visible));
        lock(&self.calls).push(json!(["visible", options.cursor, options.limit]));
        let first = self.paginated && options.cursor.is_none();
        let items = self
            .paths
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.paginated || (*index == 0) == first)
            .map(|(index, path)| HistoryInfo {
                session: session(&format!("source-{index}")),
                cwd: path.to_str().unwrap().into(),
                state: HistoryState::Closed,
                title: String::new(),
                updated_at: 0,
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
        Ok(HistoryPage {
            at: revision(id),
            entries: Vec::new(),
            started_at: None,
            next_cursor: None,
        })
    }

    async fn checkpoint(
        &self,
        id: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        Ok(Checkpoint {
            at: revision(id),
            byte_length: 0,
            transcript_digest: String::new(),
        })
    }
}

struct Maintenance {
    agent_dir: PathBuf,
    models: SessionModels,
    history: Arc<History>,
    signal: CancellationToken,
    scans: AtomicUsize,
}

#[async_trait]
impl HostMaintenance for Maintenance {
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
        _: Option<&CancellationToken>,
    ) -> Result<Option<Vec<ModelReference>>> {
        self.scans.fetch_add(1, Ordering::Release);
        Ok(None)
    }
    fn sessions(&self, selector: SessionsSelector) -> Result<Arc<dyn SessionsHistory>> {
        assert!(matches!(selector, SessionsSelector::All));
        Ok(self.history.clone())
    }
    fn workers(&self) -> &dyn WorkerLauncher {
        panic!("Read-only scheduler called a worker")
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    path: PathBuf,
    runtime: Arc<dyn AgentRuntime>,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("felan-memory-scheduler-history-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = temp.path().canonicalize().unwrap();
        let mut options = HostAgentRuntimeOptions::new(path.join("session"), path.join("agent"));
        options.path_access = PathAccess::Host;
        let runtime = Arc::new(HostAgentRuntime::new(&path, options).unwrap());
        Self {
            _temp: temp,
            path,
            runtime,
        }
    }

    async fn history(
        &self,
        cwd: &Path,
        all: Arc<History>,
        resolved: Arc<AsyncMutex<HashMap<PathBuf, LocalMemoryProject>>>,
    ) -> ProjectHistory {
        let project = resolve_local_memory_project(self.runtime.as_ref(), cwd).await;
        ProjectHistory {
            all,
            runtime: self.runtime.clone(),
            key: project.key,
            resolved,
        }
    }
}

fn ids(page: Page<HistoryInfo>) -> Vec<String> {
    page.items.into_iter().map(|item| item.session.id).collect()
}

fn compare(case: &str, actual: Value) {
    let recording = felan_json::parse(include_str!("../../tests/scheduler.json")).unwrap();
    assert_eq!(actual, recording["cases"][case], "{case}");
}

#[tokio::test]
async fn scheduler_preserves_history_read_access_and_page_cursors() {
    let f = Fixture::new();
    let cwd = f.path.join("original");
    let other = f.path.join("other");
    for path in [&cwd, &other] {
        fs::create_dir(path).unwrap();
    }
    let all = Arc::new(History {
        paths: vec![other, cwd.clone()],
        paginated: true,
        calls: Mutex::default(),
    });
    let history = f.history(&cwd, all.clone(), Arc::default()).await;
    let first = history
        .list(
            HistoryScope::Visible,
            PageOptions {
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let cursor = first.next_cursor.clone();
    let next = history
        .list(
            HistoryScope::Visible,
            PageOptions {
                cursor: cursor.clone(),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let direct = history
        .history("source-0", None, PageOptions::default())
        .await
        .unwrap();
    let checkpoint = history.checkpoint("source-0", None).await.unwrap();
    compare(
        "paginated-read-access",
        json!({"first":ids(first),"cursor":cursor,"next":ids(next),"history":direct.at.session_id,
        "checkpoint":checkpoint.at.session_id,"pages":*lock(&all.calls)}),
    );
}

#[tokio::test]
async fn scheduler_refreshes_cached_session_roots_after_git_initialization() {
    let f = Fixture::new();
    let agent_dir = f.path.join("agent");
    let cwd = f.path.join("workspace");
    let nested = cwd.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(&agent_dir).unwrap();
    let all = Arc::new(History {
        paths: vec![nested],
        paginated: false,
        calls: Mutex::default(),
    });
    let maintenance = Arc::new(Maintenance {
        models: Runner::new(|err| panic!("{err:?}"))
            .model_registry(Arc::new(ModelRegistry::load(&agent_dir))),
        agent_dir,
        history: all.clone(),
        signal: CancellationToken::new(),
        scans: AtomicUsize::default(),
    });
    let provider = MemoryScheduler::new(
        maintenance.clone(),
        None,
        MemorySchedulerOptions {
            runtime: Some(f.runtime.clone()),
            projects: vec![cwd.clone()],
            discover: false,
            ..Default::default()
        },
    )
    .unwrap();
    provider.activate().unwrap();
    provider.status().await.unwrap();
    let history = f.history(&cwd, all, provider.resolved.clone()).await;
    let listed = async || {
        ids(history
            .list(HistoryScope::Visible, PageOptions::default())
            .await
            .unwrap())
    };
    let before = listed().await;
    fs::create_dir_all(cwd.join(".git/objects")).unwrap();
    fs::create_dir(cwd.join(".git/refs")).unwrap();
    fs::write(cwd.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(600) + Duration::from_millis(1)).await;
    tokio::time::resume();
    tokio::time::timeout(Duration::from_secs(10), async {
        while maintenance.scans.load(Ordering::Acquire) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    provider.status().await.unwrap();
    compare(
        "refresh-git-session-cache",
        json!({"before":before,"after":listed().await}),
    );
    provider.dispose().await.unwrap();
}
