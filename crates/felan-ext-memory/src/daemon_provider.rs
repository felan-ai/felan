use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use felan_extension::{
    Result,
    services::{
        Checkpoint, HistoryInfo, HistoryPage, HistoryScope, HostMaintenance, HostWorker,
        ModelsService, Page, PageOptions, ProvidedService, Revision, RuntimeLifecycle, SessionRef,
        SessionResult, SessionsHistory, SessionsSelector, SettleMode, WorkerLauncher,
        WorkerOptions,
    },
};
use felan_runtime::{
    AgentRuntime, CancellationToken, HostAgentRuntime, HostAgentRuntimeOptions, PathAccess,
};
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    contracts::{MEMORY_SCHEDULER_SERVICE, MemorySchedulerProjectStatus, MemorySchedulerService},
    local::{
        coordinator::{AttachmentOptions, LocalMemoryAttachment, LocalMemoryCoordinator, lock},
        dreamer::MemoryWorkerFactory,
        project::{
            LocalMemoryProject, discover_local_memory_projects, resolve_local_memory_project,
        },
    },
};

const MODELS_UNAVAILABLE: &str = "Dream scheduling is unavailable because this host does not provide models; captured memory remains readable.";
const SCOPE_UNAVAILABLE: &str = "Dream scheduling is unavailable until the host model scope can be resolved; captured memory remains readable.";

type SelectSessions = Arc<dyn Fn(&LocalMemoryProject) -> SessionsSelector + Send + Sync>;

pub struct MemorySchedulerOptions {
    pub runtime: Option<Arc<dyn AgentRuntime>>,
    pub projects: Vec<PathBuf>,
    pub discover: bool,
    pub selector: Option<SelectSessions>,
    pub worker_factory: Option<Arc<dyn MemoryWorkerFactory>>,
}

impl Default for MemorySchedulerOptions {
    fn default() -> Self {
        Self {
            runtime: None,
            projects: Vec::new(),
            discover: true,
            selector: None,
            worker_factory: None,
        }
    }
}

pub struct MemoryScheduler {
    options: MemorySchedulerOptions,
    maintenance: Arc<dyn HostMaintenance>,
    models: Option<Arc<dyn ModelsService>>,
    runtime: Arc<dyn AgentRuntime>,
    coordinator: Mutex<Option<Arc<LocalMemoryCoordinator>>>,
    projects: Mutex<Vec<(LocalMemoryProject, LocalMemoryAttachment)>>,
    started: AtomicBool,
    stop: CancellationToken,
    first_scan: CancellationToken,
    scan_gate: AsyncMutex<()>,
    resolved: Arc<AsyncMutex<HashMap<PathBuf, LocalMemoryProject>>>,
}

impl MemoryScheduler {
    pub fn new(
        maintenance: Arc<dyn HostMaintenance>,
        models: Option<Arc<dyn ModelsService>>,
        options: MemorySchedulerOptions,
    ) -> Result<Arc<Self>> {
        let agent_dir = maintenance.agent_dir();
        let runtime = match &options.runtime {
            Some(runtime) => runtime.clone(),
            None => {
                let mut options = HostAgentRuntimeOptions::new(agent_dir, agent_dir);
                options.agent_dir = Some(agent_dir.into());
                options.path_access = PathAccess::Host;
                Arc::new(
                    HostAgentRuntime::new(agent_dir, options).map_err(|error| error.to_string())?,
                )
            }
        };
        Ok(Arc::new(Self {
            options,
            maintenance,
            models,
            runtime,
            coordinator: Mutex::default(),
            projects: Mutex::default(),
            started: AtomicBool::new(false),
            stop: CancellationToken::new(),
            first_scan: CancellationToken::new(),
            scan_gate: AsyncMutex::new(()),
            resolved: Arc::default(),
        }))
    }

    pub fn provided_service(self: &Arc<Self>) -> ProvidedService {
        ProvidedService::new(
            &MEMORY_SCHEDULER_SERVICE,
            self.clone() as Arc<dyn MemorySchedulerService>,
        )
    }

    pub fn activate(self: &Arc<Self>) -> Result<()> {
        let host_stop = self.maintenance.signal();
        let mut coordinator = lock(&self.coordinator);
        if self.stop.is_cancelled() {
            return Err("Memory scheduler is closed".into());
        }
        if host_stop.is_cancelled() {
            return Err("Memory scheduler activation was cancelled".into());
        }
        if self.started.load(Ordering::Acquire) {
            return Ok(());
        }
        let all_sessions = self.maintenance.sessions(SessionsSelector::All)?;
        let shared = LocalMemoryCoordinator::shared(self.maintenance.agent_dir().into())
            .map_err(|error| error.to_string())?;
        let mut changes = shared.subscribe();
        *coordinator = Some(shared);
        self.started.store(true, Ordering::Release);
        let this = Arc::downgrade(self);
        let stop = self.stop.clone();
        let first = self.first_scan.clone();
        tokio::spawn(async move {
            let mut periodic = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(600),
                Duration::from_secs(600),
            );
            periodic.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut debounce = None;
            if let Some(this) = this.upgrade() {
                this.scan(&all_sessions).await;
            }
            first.cancel();
            loop {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => return,
                    _ = host_stop.cancelled() => {
                        if let Some(this) = this.upgrade() && this.settle(SettleMode::Drain).await.is_err() {
                            this.runtime.logger().warn(Default::default(), Some("Memory scheduler drain failed"));
                        }
                        return;
                    },
                    _ = periodic.tick() => {
                        let Some(this) = this.upgrade() else { return; };
                        this.resolved.lock().await.clear();
                        this.scan(&all_sessions).await;
                        debounce = None;
                    },
                    _ = async { if let Some(at) = debounce { tokio::time::sleep_until(at).await; } else { std::future::pending::<()>().await; } } => {
                        let Some(this) = this.upgrade() else { return; };
                        this.scan(&all_sessions).await;
                        debounce = None;
                    },
                    result = changes.changed() => {
                        if result.is_err() { return; }
                        debounce.get_or_insert_with(|| tokio::time::Instant::now() + Duration::from_secs(2));
                    },
                }
            }
        });
        Ok(())
    }

    async fn scan(&self, all_sessions: &Arc<dyn SessionsHistory>) {
        let _scan = self.scan_gate.lock().await;
        if self.stop.is_cancelled() || self.maintenance.signal().is_cancelled() {
            return;
        }
        let coordinator = lock(&self.coordinator).clone();
        if let Some(coordinator) = coordinator
            && self
                .scan_projects(&coordinator, all_sessions)
                .await
                .is_err()
        {
            self.runtime
                .logger()
                .warn(Default::default(), Some("Memory project discovery failed"));
        }
    }

    async fn scan_projects(
        &self,
        coordinator: &Arc<LocalMemoryCoordinator>,
        all_sessions: &Arc<dyn SessionsHistory>,
    ) -> Result<()> {
        let signal = self.maintenance.signal();
        let scope = tokio::select! {
            biased;
            _ = self.stop.cancelled() => return Ok(()),
            _ = signal.cancelled() => return Ok(()),
            result = tokio::time::timeout(Duration::from_secs(30), self.maintenance.allowed_models(Some(&signal))) => result,
        };
        let unavailable = !matches!(&scope, Ok(Ok(_)));
        if unavailable {
            self.runtime.logger().warn(
                Default::default(),
                Some("Memory model scope is unavailable; scheduling remains paused"),
            );
        }
        let scoped = scope
            .ok()
            .and_then(std::result::Result::ok)
            .flatten()
            .map(|allowed| {
                allowed
                    .into_iter()
                    .filter(|model| {
                        self.maintenance
                            .model_runtime()
                            .find(&model.provider, &model.id)
                            .is_some()
                    })
                    .collect::<Vec<_>>()
            });
        let reason = if self.models.is_none() {
            Some(MODELS_UNAVAILABLE.into())
        } else if unavailable {
            Some(SCOPE_UNAVAILABLE.into())
        } else if self.options.worker_factory.is_none() {
            Some(
                "Dream scheduling is unavailable on this host; captured memory remains readable."
                    .into(),
            )
        } else {
            None
        };
        let scheduling = reason.is_none();
        let members = lock(&self.projects).clone();
        for (_, attachment) in members {
            attachment.set_scope(scoped.clone(), scheduling, reason.clone());
        }
        let mut projects = if self.options.discover {
            discover_local_memory_projects(self.runtime.clone(), self.maintenance.agent_dir())
                .await
                .map_err(|error| error.to_string())?
        } else {
            Vec::new()
        };
        for path in &self.options.projects {
            projects.push(resolve_cached(&self.resolved, self.runtime.as_ref(), path).await);
        }
        for project in projects {
            if self.stop.is_cancelled() || signal.is_cancelled() {
                break;
            }
            let existing = lock(&self.projects)
                .iter()
                .find(|(existing, _)| existing.key == project.key)
                .map(|(_, attachment)| attachment.clone());
            let attachment = if let Some(existing) = existing {
                existing
            } else {
                let sessions: Arc<dyn SessionsHistory> =
                    if let Some(selector) = &self.options.selector {
                        self.maintenance.sessions(selector(&project))?
                    } else {
                        Arc::new(ProjectHistory {
                            all: all_sessions.clone(),
                            runtime: self.runtime.clone(),
                            key: project.key.clone(),
                            resolved: self.resolved.clone(),
                        })
                    };
                let attachment = coordinator
                    .attach(AttachmentOptions {
                        runtime: self.runtime.clone(),
                        sessions,
                        workers: Some(Arc::new(MaintenanceWorkers(self.maintenance.clone()))),
                        models: self.models.clone(),
                        worker_factory: self.options.worker_factory.clone(),
                        persistent: true,
                        scheduling,
                        unavailable_reason: reason.clone(),
                        selected_model: None,
                        scoped_models: scoped.clone(),
                    })
                    .map_err(|error| error.to_string())?;
                lock(&self.projects).push((project.clone(), attachment.clone()));
                attachment
            };
            attachment.status(&project.canonical_root).await;
        }
        Ok(())
    }
}

impl Drop for MemoryScheduler {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[async_trait]
impl MemorySchedulerService for MemoryScheduler {
    async fn status(&self) -> std::result::Result<Vec<MemorySchedulerProjectStatus>, String> {
        if self.started.load(Ordering::Acquire) {
            self.first_scan.cancelled().await;
        }
        let _scan = self.scan_gate.lock().await;
        let projects = lock(&self.projects).clone();
        let mut statuses = Vec::with_capacity(projects.len());
        for (project, attachment) in projects {
            statuses.push(MemorySchedulerProjectStatus {
                project_root: project.canonical_root.to_string_lossy().into_owned(),
                status: attachment.status(&project.canonical_root).await,
            });
        }
        Ok(statuses)
    }
}

#[async_trait]
impl RuntimeLifecycle for MemoryScheduler {
    fn busy(&self) -> bool {
        lock(&self.projects)
            .iter()
            .any(|(_, attachment)| attachment.busy())
    }

    async fn settle(&self, mode: SettleMode) -> Result<()> {
        self.stop.cancel();
        self.first_scan.cancel();
        let members = {
            let _scan = self.scan_gate.lock().await;
            lock(&self.projects).clone()
        };
        let outcomes = futures::future::join_all(members.iter().map(|(_, attachment)| {
            attachment.settle(match mode {
                SettleMode::Drain => SettleMode::Drain,
                SettleMode::Force => SettleMode::Force,
            })
        }))
        .await;
        for (_, attachment) in members {
            let _ = attachment.detach().await;
        }
        lock(&self.projects).clear();
        lock(&self.coordinator).take();
        if outcomes.iter().any(std::result::Result::is_err) {
            return Err("Memory scheduler shutdown failed".into());
        }
        Ok(())
    }

    async fn dispose(&self) -> Result<()> {
        self.settle(SettleMode::Force).await
    }
}

struct MaintenanceWorkers(Arc<dyn HostMaintenance>);

#[async_trait]
impl WorkerLauncher for MaintenanceWorkers {
    async fn open(&self, options: WorkerOptions) -> Result<Arc<dyn HostWorker>> {
        self.0.workers().open(options).await
    }
}

struct ProjectHistory {
    all: Arc<dyn SessionsHistory>,
    runtime: Arc<dyn AgentRuntime>,
    key: String,
    resolved: Arc<AsyncMutex<HashMap<PathBuf, LocalMemoryProject>>>,
}

#[async_trait]
impl SessionsHistory for ProjectHistory {
    fn current(&self) -> SessionRef {
        self.all.current()
    }
    async fn list(
        &self,
        scope: HistoryScope,
        options: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>> {
        let page = self.all.list(scope, options).await?;
        let mut items = Vec::new();
        for entry in page.items {
            if resolve_cached(
                &self.resolved,
                self.runtime.as_ref(),
                std::path::Path::new(&entry.cwd),
            )
            .await
            .key == self.key
            {
                items.push(entry);
            }
        }
        Ok(Page {
            items,
            next_cursor: page.next_cursor,
        })
    }
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        options: PageOptions,
    ) -> SessionResult<HistoryPage> {
        self.all.history(id, at, options).await
    }
    async fn checkpoint(
        &self,
        id: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        self.all.checkpoint(id, signal).await
    }
}

async fn resolve_cached(
    cache: &AsyncMutex<HashMap<PathBuf, LocalMemoryProject>>,
    runtime: &dyn AgentRuntime,
    path: &std::path::Path,
) -> LocalMemoryProject {
    let mut cache = cache.lock().await;
    if let Some(project) = cache.get(path) {
        return project.clone();
    }
    let project = resolve_local_memory_project(runtime, path).await;
    cache.insert(path.into(), project.clone());
    project
}

#[cfg(all(test, unix))]
mod tests;
