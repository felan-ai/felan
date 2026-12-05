use super::*;
use felan_ext_memory::{
    contracts::{MEMORY_SCHEDULER_SERVICE, MemorySchedulerService},
    daemon_provider::{MemoryScheduler, MemorySchedulerOptions},
    local::{project::resolve_local_memory_project, store::LocalMemoryStore},
};
use felan_extension::{
    Runner,
    providers::SessionModels,
    services::{HostMaintenance, RuntimeLifecycle, SessionsSelector},
};
use felan_models::ModelRegistry;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::sync::Notify;

#[tokio::test]
async fn scheduler_discovers_projects_on_coalesced_and_periodic_wakes() {
    let scratch = Scratch::new();
    let fixture = fixture();
    let case = &fixture["scheduler"];
    assert_eq!(
        json!(MEMORY_SCHEDULER_SERVICE.key().to_string()),
        case["contract"]
    );
    let agent_dir = scratch.path.join("scheduler-agent");
    let initial = scratch.path.join("scheduler-initial");
    let late = scratch.path.join("scheduler-late");
    let periodic = scratch.path.join("scheduler-periodic");
    for path in [&agent_dir, &initial, &late, &periodic] {
        fs::create_dir(path).unwrap();
    }
    let seed = async |cwd: &Path| {
        let identity = resolve_local_memory_project(scratch.runtime.as_ref(), cwd).await;
        let store =
            LocalMemoryStore::new(scratch.runtime.clone(), &agent_dir, identity, None).unwrap();
        store.initialize(now()).await.unwrap();
        store
            .record_checkpoint(
                serde_json::from_value(
                    fixture["materialize"][0]["config"]["checkpoints"][0].clone(),
                )
                .unwrap(),
            )
            .await
            .unwrap();
    };
    seed(&initial).await;
    let runner = Runner::new(|err| panic!("{err:?}"));
    let maintenance = Arc::new(Maintenance {
        models: runner.model_registry(Arc::new(ModelRegistry::load(&agent_dir))),
        agent_dir: agent_dir.clone(),
        scans: AtomicUsize::default(),
        changed: Notify::new(),
        signal: CancellationToken::new(),
    });
    let scheduler = MemoryScheduler::new(
        maintenance.clone(),
        None,
        MemorySchedulerOptions {
            runtime: Some(scratch.runtime.clone()),
            projects: vec![initial.clone(), initial.join(".")],
            ..Default::default()
        },
    )
    .unwrap();
    let compare = async |key: &str| {
        let mut status = scheduler.status().await.unwrap();
        for entry in &mut status {
            entry.project_root = entry
                .project_root
                .replace(scratch.path.to_str().unwrap(), "<root>");
        }
        status.sort_by(|a, b| a.project_root.cmp(&b.project_root));
        assert_eq!(json!(status), case[key], "{key}");
    };
    compare("beforeActivation").await;
    let coordinator = LocalMemoryCoordinator::shared(agent_dir.clone()).unwrap();
    let session = coordinator
        .attach(AttachmentOptions {
            runtime: scratch.runtime.clone(),
            sessions: Arc::new(History::default()),
            workers: None,
            models: None,
            worker_factory: None,
            persistent: false,
            scheduling: false,
            unavailable_reason: None,
            selected_model: None,
            scoped_models: None,
        })
        .unwrap();
    let (release, block) = std::sync::mpsc::channel::<()>();
    let (timeout, mut timed_out) = tokio::sync::oneshot::channel();
    let guard = tokio::task::spawn_blocking(move || {
        if block.recv_timeout(Duration::from_secs(30))
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            let _ = timeout.send(());
        }
    });
    tokio::time::pause();
    scheduler.activate().unwrap();
    scheduler.activate().unwrap();
    compare("initial").await;
    for index in 1..=2 {
        session
            .record_checkpoint(
                &late,
                serde_json::from_value(
                    fixture["materialize"][0]["config"]["checkpoints"][index].clone(),
                )
                .unwrap(),
            )
            .await
            .unwrap();
    }
    compare("beforeWake").await;
    tokio::task::yield_now().await;
    let debounce = Duration::from_millis(case["debounce"].as_u64().unwrap());
    tokio::time::advance(debounce - Duration::from_millis(1)).await;
    compare("beforeWake").await;
    assert_eq!(maintenance.scans.load(Ordering::Acquire), 1);
    tokio::time::advance(Duration::from_millis(5)).await;
    wait_scan(&maintenance, 2, &mut timed_out).await;
    compare("woken").await;
    assert_eq!(
        maintenance.scans.load(Ordering::Acquire),
        1 + case["coalesced"].as_u64().unwrap() as usize
    );
    seed(&periodic).await;
    tokio::time::advance(Duration::from_millis(case["interval"].as_u64().unwrap()) - debounce)
        .await;
    wait_scan(&maintenance, 3, &mut timed_out).await;
    compare("periodic").await;
    scheduler.settle(SettleMode::Drain).await.unwrap();
    compare("closed").await;
    session.detach().await.unwrap();
    drop(release);
    guard.await.unwrap();
    tokio::time::resume();
}

async fn wait_scan(
    maintenance: &Maintenance,
    target: usize,
    timeout: &mut tokio::sync::oneshot::Receiver<()>,
) {
    while maintenance.scans.load(Ordering::Acquire) < target {
        tokio::select! {
            biased;
            _ = &mut *timeout => panic!("Timed out waiting for scheduler scan {target}; saw {}", maintenance.scans.load(Ordering::Acquire)),
            _ = maintenance.changed.notified() => (),
        }
    }
}

struct Maintenance {
    agent_dir: PathBuf,
    models: SessionModels,
    signal: CancellationToken,
    scans: AtomicUsize,
    changed: Notify,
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
        self.changed.notify_one();
        Ok(None)
    }
    fn sessions(&self, selector: SessionsSelector) -> Result<Arc<dyn SessionsHistory>> {
        assert!(matches!(selector, SessionsSelector::All));
        Ok(Arc::new(History::default()))
    }
    fn workers(&self) -> &dyn WorkerLauncher {
        panic!("Read-only scheduler called a worker")
    }
}

#[path = "scheduler/writable.rs"]
mod writable;
