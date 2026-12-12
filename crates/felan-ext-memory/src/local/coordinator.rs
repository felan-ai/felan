mod processing;

use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use felan_extension::services::{
    HistoryScope, ModelsService, PageOptions, SessionsHistory, SettleMode, WorkerLauncher,
};
use felan_models::ModelReference;
use felan_runtime::{AgentRuntime, CancellationToken, Error, FileKind, Result, StorageScope};
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{
    runtime::Handle,
    sync::{Mutex as AsyncMutex, watch},
};

use super::{
    lease::{LocalMemoryLeaseOptions, acquire_local_memory_lease},
    lock::{files, inspect},
    project::{LocalMemoryProject, resolve_local_memory_project},
    store::{LocalMemoryStore, LocalMemoryStoreOptions},
};
use crate::{
    MemoryHost,
    contracts::{
        LocalMemoryStatus, MemoryProcessingState as State, MemorySnapshot, MemoryStatus,
        SessionCheckpoint,
    },
    hydration::create_memory_projection_snapshot,
    session_history::read_memory_session_checkpoint,
};

const INPUT_BLOCKED: &str =
    "Memory checkpoints are paused after a failed run; evidence remains pending";
const PROJECT_UNAVAILABLE: &str = "Memory project root is unavailable; evidence remains pending";
const STORAGE_UNAVAILABLE: &str = "Local memory storage is unavailable";
const DISABLED: &str = "Memory processing was disabled";
const SHUTDOWN: &str = "Memory processing was cancelled during shutdown";
const CANCELLED: &str = "Memory processing was cancelled";
const MAX_BATCH: usize = 8;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub struct CoordinatorOptions {
    pub agent_dir: PathBuf,
    pub session_dir: PathBuf,
    pub enabled: bool,
    pub debounce: Duration,
    pub batch_size: usize,
    pub max_input_bytes: usize,
    pub max_transcript_bytes: Option<usize>,
    pub recover: bool,
    pub recovery_stable: Duration,
    pub recovery_retry: Duration,
    pub writer_retry: Duration,
    pub lease: LocalMemoryLeaseOptions,
    pub retry_delays: [Duration; 2],
    pub now: fn() -> OffsetDateTime,
}

impl CoordinatorOptions {
    pub fn new(agent_dir: PathBuf) -> Self {
        Self {
            session_dir: agent_dir.join("sessions"),
            agent_dir,
            enabled: true,
            debounce: Duration::from_secs(86_400),
            batch_size: MAX_BATCH,
            max_input_bytes: 10 * 1024 * 1024,
            max_transcript_bytes: None,
            recover: true,
            recovery_stable: Duration::from_secs(30),
            recovery_retry: Duration::from_secs(30),
            writer_retry: Duration::from_secs(30),
            lease: LocalMemoryLeaseOptions::default(),
            retry_delays: [Duration::from_secs(60), Duration::from_secs(300)],
            now: OffsetDateTime::now_utc,
        }
    }
}

#[derive(Clone)]
pub struct AttachmentOptions {
    pub runtime: Arc<dyn AgentRuntime>,
    pub sessions: Arc<dyn SessionsHistory>,
    pub workers: Option<Arc<dyn WorkerLauncher>>,
    pub models: Option<Arc<dyn ModelsService>>,
    pub worker_factory: Option<Arc<dyn super::dreamer::MemoryWorkerFactory>>,
    pub persistent: bool,
    pub scheduling: bool,
    pub unavailable_reason: Option<String>,
    pub selected_model: Option<ModelReference>,
    pub scoped_models: Option<Vec<ModelReference>>,
}

#[derive(Clone)]
pub struct LocalMemoryAttachment(Arc<Attachment>);

struct Attachment {
    coordinator: Arc<LocalMemoryCoordinator>,
    executor: Option<Handle>,
    options: Mutex<AttachmentOptions>,
    draining: AtomicBool,
    closing: AtomicBool,
    detached: AtomicBool,
    changes: Mutex<Option<watch::Sender<u64>>>,
    resolved: AsyncMutex<HashMap<PathBuf, Arc<Project>>>,
    projections: AsyncMutex<HashMap<(String, PathBuf), String>>,
}

pub struct LocalMemoryCoordinator {
    options: CoordinatorOptions,
    enabled: AtomicBool,
    enable_version: AtomicU64,
    draining: AtomicBool,
    closed: AtomicBool,
    projects: Mutex<Vec<Arc<Project>>>,
    attachments: Mutex<Vec<Weak<Attachment>>>,
    changes: watch::Sender<u64>,
}

struct Project {
    identity: LocalMemoryProject,
    members: Mutex<Vec<Weak<Attachment>>>,
    initialize: AsyncMutex<(bool, bool)>,
    schedule: AsyncMutex<()>,
    details: Mutex<Details>,
}

struct Details {
    state: State,
    message: Option<String>,
    blocked: HashMap<String, SessionCheckpoint>,
    storage_blocked: bool,
    failed_driver: Option<Weak<Attachment>>,
    work: Option<Arc<Work>>,
    recovery: Option<Arc<Work>>,
    recovery_completed: bool,
    recovery_retried: bool,
    timer: Option<Timer>,
    recovery_timer: Option<CancellationToken>,
}

struct Timer {
    stop: CancellationToken,
    at: OffsetDateTime,
    writer: bool,
}

struct Work {
    driver: Arc<Attachment>,
    abort: CancellationToken,
    done: CancellationToken,
    result: Mutex<felan_extension::Result<()>>,
}

impl Work {
    fn new(driver: Arc<Attachment>) -> Arc<Self> {
        Arc::new(Self {
            driver,
            abort: CancellationToken::new(),
            done: CancellationToken::new(),
            result: Mutex::new(Ok(())),
        })
    }

    async fn wait(&self) -> Result<()> {
        self.done.cancelled().await;
        lock(&self.result).clone().map_err(Error::message)
    }
}

impl Project {
    fn new(identity: LocalMemoryProject) -> Self {
        Self {
            identity,
            members: Mutex::default(),
            initialize: AsyncMutex::default(),
            schedule: AsyncMutex::new(()),
            details: Mutex::new(Details {
                state: State::Idle,
                message: None,
                blocked: HashMap::new(),
                storage_blocked: false,
                failed_driver: None,
                work: None,
                recovery: None,
                recovery_completed: false,
                recovery_retried: false,
                timer: None,
                recovery_timer: None,
            }),
        }
    }

    fn set(&self, state: State, message: Option<String>) {
        let mut details = lock(&self.details);
        details.state = state;
        details.message = message;
    }

    fn cancel_timer(&self, include_writer: bool) {
        let mut details = lock(&self.details);
        if details
            .timer
            .as_ref()
            .is_some_and(|timer| include_writer || !timer.writer)
            && let Some(timer) = details.timer.take()
        {
            timer.stop.cancel();
        }
        if include_writer && let Some(timer) = details.recovery_timer.take() {
            timer.cancel();
        }
    }
}

impl LocalMemoryCoordinator {
    pub fn new(mut options: CoordinatorOptions) -> Result<Arc<Self>> {
        if options.batch_size == 0 {
            return Err(Error::message(
                "Memory batch size must be a positive safe integer",
            ));
        }
        options.batch_size = options.batch_size.min(MAX_BATCH);
        Ok(Arc::new(Self {
            enabled: AtomicBool::new(options.enabled),
            options,
            enable_version: AtomicU64::new(0),
            draining: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            projects: Mutex::default(),
            attachments: Mutex::default(),
            changes: watch::channel(0).0,
        }))
    }

    pub fn shared(agent_dir: PathBuf) -> Result<Arc<Self>> {
        static SHARED: LazyLock<Mutex<HashMap<PathBuf, Weak<LocalMemoryCoordinator>>>> =
            LazyLock::new(Mutex::default);
        let mut resolved = PathBuf::new();
        for component in std::path::absolute(&agent_dir)?.components() {
            match component {
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::CurDir => (),
                _ => resolved.push(component),
            }
        }
        let mut shared = lock(&SHARED);
        shared.retain(|_, entry| entry.strong_count() > 0);
        if let Some(coordinator) = shared.get(&resolved).and_then(Weak::upgrade)
            && !coordinator.closed.load(Ordering::Acquire)
        {
            return Ok(coordinator);
        }
        let coordinator = Self::new(CoordinatorOptions::new(resolved.clone()))?;
        shared.insert(resolved, Arc::downgrade(&coordinator));
        Ok(coordinator)
    }

    pub fn attach(self: &Arc<Self>, options: AttachmentOptions) -> Result<LocalMemoryAttachment> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::message("Local memory coordinator is closed"));
        }
        let attachment = Arc::new(Attachment {
            coordinator: self.clone(),
            executor: Handle::try_current().ok(),
            options: Mutex::new(options),
            draining: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            detached: AtomicBool::new(false),
            changes: Mutex::new(Some(watch::channel(0).0)),
            resolved: AsyncMutex::default(),
            projections: AsyncMutex::default(),
        });
        lock(&self.attachments).push(Arc::downgrade(&attachment));
        Ok(LocalMemoryAttachment(attachment))
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        self.changes
            .send_modify(|count| *count = count.wrapping_add(1));
        lock(&self.attachments).retain(|attachment| {
            let Some(attachment) = attachment.upgrade() else {
                return false;
            };
            let changes = lock(&attachment.changes);
            let Some(sender) = changes.as_ref() else {
                return false;
            };
            sender.send_modify(|count| *count = count.wrapping_add(1));
            true
        });
    }

    fn now(&self) -> OffsetDateTime {
        (self.options.now)()
    }

    fn eligible(&self, attachment: &Attachment) -> bool {
        self.enabled.load(Ordering::Acquire)
            && !self.closed.load(Ordering::Acquire)
            && !self.draining.load(Ordering::Acquire)
            && attachment.eligible()
    }

    fn driver(
        &self,
        project: &Project,
        preferred: Option<&Arc<Attachment>>,
    ) -> Option<Arc<Attachment>> {
        let mut members = lock(&project.members);
        members.retain(|member| member.strong_count() > 0);
        let mut available = members
            .iter()
            .rev()
            .filter_map(Weak::upgrade)
            .filter(|member| self.eligible(member));
        if let Some(preferred) =
            preferred.filter(|member| self.eligible(member) && !lock(&member.options).persistent)
        {
            return Some(preferred.clone());
        }
        let mut first = None;
        for member in &mut available {
            if !lock(&member.options).persistent {
                return Some(member);
            }
            first.get_or_insert(member);
        }
        preferred
            .filter(|member| self.eligible(member))
            .cloned()
            .or(first)
    }

    fn projects(&self) -> Vec<Arc<Project>> {
        lock(&self.projects).clone()
    }

    pub fn has_active_work(&self) -> bool {
        self.projects().iter().any(|project| {
            let details = lock(&project.details);
            details.work.is_some()
                || details.recovery.is_some()
                || project.initialize.try_lock().is_err()
        })
    }

    pub async fn set_enabled(self: &Arc<Self>, enabled: bool) -> Result<()> {
        self.enable_version.fetch_add(1, Ordering::AcqRel);
        self.enabled.store(enabled, Ordering::Release);
        let mut outcome = Ok(());
        for project in self.projects() {
            project.cancel_timer(true);
            let member = {
                let mut details = lock(&project.details);
                details.state = if enabled {
                    State::Idle
                } else {
                    State::Disabled
                };
                if enabled {
                    details.blocked.clear();
                    details.storage_blocked = false;
                    None
                } else {
                    if let Some(work) = &details.recovery {
                        work.abort.cancel();
                    }
                    details.work.as_ref().map(|work| {
                        work.abort.cancel();
                        work.driver.clone()
                    })
                }
            };
            if enabled {
                self.kick(project);
            } else {
                let member =
                    member.or_else(|| lock(&project.members).iter().rev().find_map(Weak::upgrade));
                if let Some(member) = member {
                    let initialized = project.initialize.lock().await.0;
                    if initialized {
                        let store = self.store(&project, lock(&member.options).runtime.clone())?;
                        if let Err(error) = store.cancel_active_attempt(self.now()).await {
                            outcome = Err(error);
                        }
                    }
                }
            }
        }
        self.changed();
        outcome
    }

    pub async fn settle(&self, mode: SettleMode) -> Result<()> {
        self.draining.store(true, Ordering::Release);
        let force = matches!(mode, SettleMode::Force);
        if force {
            self.closed.store(true, Ordering::Release);
        }
        let mut outcome = Ok(());
        for project in self.projects() {
            project.cancel_timer(true);
            let (work, recovery) = {
                let state = lock(&project.details);
                (state.work.clone(), state.recovery.clone())
            };
            if let Some(work) = &work
                && force
            {
                work.abort.cancel();
            }
            if let Some(recovery) = recovery {
                recovery.abort.cancel();
                let _ = recovery.wait().await;
            }
            if let Some(work) = work
                && let Err(error) = work.wait().await
            {
                outcome = Err(error);
            }
            drop(project.initialize.lock().await);
        }
        outcome
    }

    fn store(&self, project: &Project, runtime: Arc<dyn AgentRuntime>) -> Result<LocalMemoryStore> {
        LocalMemoryStore::with_options(
            runtime,
            &self.options.agent_dir,
            project.identity.clone(),
            LocalMemoryStoreOptions {
                retry_delays: self.options.retry_delays,
                ..Default::default()
            },
        )
    }

    async fn initialize(
        self: &Arc<Self>,
        project: &Arc<Project>,
        driver: &Arc<Attachment>,
        store: &LocalMemoryStore,
    ) -> Result<()> {
        let mut ready = project.initialize.lock().await;
        if !ready.0 {
            if let Err(error) = store.initialize(self.now()).await {
                let current = store.read_current().await?;
                if !control_error(&error)
                    || store.status().await?["memoryFingerprint"] != current.fingerprint
                {
                    return Err(error);
                }
                project.set(State::Error, Some(error.to_string()));
                return Ok(());
            }
            ready.0 = true;
        }
        if !ready.1 && lock(&project.details).work.is_none() {
            let runtime = lock(&driver.options).runtime.clone();
            match acquire_local_memory_lease(
                runtime.clone(),
                &store.project_directory,
                self.options.lease,
            )
            .await
            {
                Ok(Some(mut lease)) => {
                    let reconciled = self.reconcile(project, store, runtime, &lease).await;
                    let release = lease.release().await;
                    match reconciled.and(release) {
                        Ok(()) => {
                            ready.1 = true;
                            let mut details = lock(&project.details);
                            if details.storage_blocked {
                                details.storage_blocked = false;
                                details.failed_driver = None;
                                details.message = None;
                            }
                        }
                        Err(error) => project.set(
                            State::Error,
                            Some(format!(
                                "Memory diagnostics recovery is blocked: {}",
                                super::history::sanitize_diagnostic(&error.to_string())
                            )),
                        ),
                    }
                }
                Ok(None) => (),
                Err(error) => project.set(
                    State::Error,
                    Some(format!(
                        "Memory diagnostics recovery is blocked: {}",
                        super::history::sanitize_diagnostic(&error.to_string())
                    )),
                ),
            }
        }
        drop(ready);
        self.start_recovery(project);
        Ok(())
    }

    fn kick(self: &Arc<Self>, project: Arc<Project>) {
        if self.driver(&project, None).is_none() {
            project.cancel_timer(true);
            return;
        }
        self.start_recovery(&project);
        let coordinator = self.clone();
        tokio::spawn(async move {
            coordinator.schedule_pending(&project).await;
        });
    }

    async fn schedule_pending(self: &Arc<Self>, project: &Arc<Project>) {
        let _scheduled = project.schedule.lock().await;
        let Some(driver) = self.driver(project, None) else {
            project.cancel_timer(true);
            return;
        };
        if lock(&project.details).storage_blocked {
            return;
        }
        if lock(&project.details)
            .timer
            .as_ref()
            .is_some_and(|timer| timer.writer)
        {
            return;
        }
        if self.schedule_from_store(project, &driver).await.is_err() {
            project.set(State::Error, Some(STORAGE_UNAVAILABLE.into()));
        }
    }

    async fn schedule_from_store(
        self: &Arc<Self>,
        project: &Arc<Project>,
        driver: &Arc<Attachment>,
    ) -> Result<()> {
        let options = lock(&driver.options).clone();
        let store = self.store(project, options.runtime.clone())?;
        let control = store.control(self.now()).await?;
        if control.get("autoDisabled").is_some() {
            project.cancel_timer(true);
            lock(&project.details).state = State::Disabled;
            return Ok(());
        }
        if lock(&project.details).work.is_some() {
            return Ok(());
        }
        let state = store.status().await?;
        let pending = state["pending"]
            .as_object()
            .is_some_and(|pending| !pending.is_empty());
        if pending && !self.project_available(project, &options).await? {
            project.cancel_timer(false);
            return Ok(());
        }
        if control.get("activeAttempt").is_some() {
            self.schedule_writer_retry(project);
            return Ok(());
        }
        // Read the blocked set when the store has the state, as the original's filter does. A run
        // that started and finished while this read waited for the state lock has changed it.
        let accepted = store
            .pending_accepted_updates(|checkpoint| {
                !is_blocked(&lock(&project.details).blocked, checkpoint)
            })
            .await?;
        if accepted >= 5 {
            let at = parse_date(&control["nextRetryAt"])
                .or_else(|| {
                    last_processed(&state)
                        .and_then(|date| OffsetDateTime::parse(date, &Rfc3339).ok())
                        .map(|date| date + self.options.debounce)
                })
                .unwrap_or_else(|| self.now());
            if at <= self.now() {
                project.cancel_timer(false);
                self.launch(project, false, None);
            } else {
                self.start_timer(project, at, false);
            }
        } else {
            project.cancel_timer(false);
            let mut details = lock(&project.details);
            if details.state == State::Scheduled
                || details.message.as_deref() == Some(STORAGE_UNAVAILABLE)
            {
                details.state = State::Idle;
                details.message = None;
            }
            if pending && accepted == 0 && !details.blocked.is_empty() {
                if details.state != State::Blocked || details.message.is_none() {
                    details.message = Some(INPUT_BLOCKED.into());
                }
                details.state = State::Blocked;
            }
        }
        Ok(())
    }

    fn schedule_writer_retry(self: &Arc<Self>, project: &Arc<Project>) {
        self.start_timer(project, self.now() + self.options.writer_retry, true);
    }

    fn start_timer(self: &Arc<Self>, project: &Arc<Project>, at: OffsetDateTime, writer: bool) {
        if self.driver(project, None).is_none() {
            return;
        }
        let stop = CancellationToken::new();
        {
            let mut details = lock(&project.details);
            if details
                .timer
                .as_ref()
                .is_some_and(|timer| timer.writer || (!writer && timer.at == at))
            {
                return;
            }
            if !writer {
                if details.work.is_some() {
                    return;
                }
                details.state = State::Scheduled;
            }
            if let Some(old) = details.timer.replace(Timer {
                stop: stop.clone(),
                at,
                writer,
            }) {
                old.stop.cancel();
            }
        }
        let coordinator = Arc::downgrade(self);
        let project = Arc::downgrade(project);
        let delay = Duration::try_from(at - self.now()).unwrap_or_default();
        tokio::spawn(async move {
            tokio::select! { biased; _ = stop.cancelled() => return, _ = tokio::time::sleep(delay) => () }
            let (Some(coordinator), Some(project)) = (coordinator.upgrade(), project.upgrade())
            else {
                return;
            };
            {
                let mut details = lock(&project.details);
                if stop.is_cancelled() {
                    return;
                }
                details.timer = None;
            }
            if writer {
                project.initialize.lock().await.1 = false;
                if let Some(driver) = coordinator.driver(&project, None) {
                    let runtime = lock(&driver.options).runtime.clone();
                    if let Ok(store) = coordinator.store(&project, runtime) {
                        let _ = coordinator.initialize(&project, &driver, &store).await;
                    }
                }
                coordinator.schedule_pending(&project).await;
                coordinator.changed();
            } else {
                coordinator.launch(&project, false, None);
            }
        });
    }

    async fn project_available(
        &self,
        project: &Project,
        options: &AttachmentOptions,
    ) -> Result<bool> {
        if options.workers.is_none() {
            return Ok(true);
        }
        let exists = inspect(
            files(options.runtime.as_ref())?,
            &project.identity.canonical_root,
        )
        .await?
        .is_some_and(|info| info.kind == FileKind::Directory);
        if !exists {
            project.set(State::Blocked, Some(PROJECT_UNAVAILABLE.into()));
        } else {
            let mut details = lock(&project.details);
            if details.message.as_deref() == Some(PROJECT_UNAVAILABLE) {
                details.message = None;
                if details.state == State::Blocked {
                    details.state = State::Idle;
                }
            }
        }
        Ok(exists)
    }

    fn start_recovery(self: &Arc<Self>, project: &Arc<Project>) {
        if !self.options.recover {
            return;
        }
        let Some(driver) = self.driver(project, None) else {
            return;
        };
        let work = Work::new(driver);
        {
            let mut details = lock(&project.details);
            if details.recovery_completed
                || details.recovery.is_some()
                || details.recovery_timer.is_some()
                || !self.eligible(&work.driver)
            {
                return;
            }
            details.recovery = Some(work.clone());
        }
        let this = self.clone();
        let project = project.clone();
        work.driver.clone().spawn(async move {
            let recovered = this.recover(&project, &work).await;
            {
                let mut details = lock(&project.details);
                details.recovery = None;
                if !work.abort.is_cancelled() {
                    if recovered.is_ok() || details.recovery_retried {
                        details.recovery_completed = true;
                        if recovered.is_err() {
                            details.message =
                                Some("Memory startup recovery could not inspect sessions".into());
                        }
                    } else {
                        details.recovery_retried = true;
                        this.retry_recovery(&project, &mut details);
                    }
                }
            }
            work.done.cancel();
            this.start_recovery(&project);
            this.schedule_pending(&project).await;
            this.changed();
        });
    }

    fn retry_recovery(self: &Arc<Self>, project: &Arc<Project>, details: &mut Details) {
        let stop = CancellationToken::new();
        details.recovery_timer = Some(stop.clone());
        let this = Arc::downgrade(self);
        let project = Arc::downgrade(project);
        let delay = self.options.recovery_retry;
        tokio::spawn(async move {
            tokio::select! { biased; _ = stop.cancelled() => return, _ = tokio::time::sleep(delay) => () }
            if let (Some(this), Some(project)) = (this.upgrade(), project.upgrade()) {
                {
                    let mut details = lock(&project.details);
                    if stop.is_cancelled() {
                        return;
                    }
                    details.recovery_timer = None;
                }
                this.start_recovery(&project);
            }
        });
    }

    async fn recover(&self, project: &Project, work: &Work) -> Result<()> {
        let options = lock(&work.driver.options).clone();
        let store = self.store(project, options.runtime)?;
        let mut cursor = None;
        let mut seen = HashSet::new();
        loop {
            let page = tokio::select! {
                biased;
                _ = work.abort.cancelled() => return Ok(()),
                result = options.sessions.list(HistoryScope::Project, PageOptions { cursor, signal: Some(work.abort.clone()), limit: None }) => result.map_err(|error| Error::message(error.to_string()))?,
            };
            for info in page.items {
                if work.abort.is_cancelled() {
                    return Ok(());
                }
                let updated = OffsetDateTime::from_unix_timestamp_nanos(
                    i128::from(info.updated_at) * 1_000_000,
                );
                if info.session.parent.is_some()
                    || updated.is_ok_and(|at| self.now() < at + self.options.recovery_stable)
                {
                    continue;
                }
                let checkpoint = tokio::select! {
                    biased;
                    _ = work.abort.cancelled() => return Ok(()),
                    checkpoint = read_memory_session_checkpoint(options.sessions.as_ref(), &info.session.id, Some(&work.abort)) => checkpoint,
                };
                if let Ok(checkpoint) = checkpoint {
                    store.record_checkpoint_at(checkpoint, self.now()).await?;
                }
            }
            let Some(next) = page.next_cursor else {
                return Ok(());
            };
            if !seen.insert(next.clone()) {
                return Err(Error::message("Memory session listing repeated a cursor"));
            }
            cursor = Some(next);
        }
    }
}

impl Attachment {
    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        if let Some(owner) = &self.executor {
            owner.spawn(work);
        } else {
            tokio::spawn(work);
        }
    }

    fn eligible(&self) -> bool {
        !self.draining.load(Ordering::Acquire)
            && !self.closing.load(Ordering::Acquire)
            && !self.detached.load(Ordering::Acquire)
            && lock(&self.options).scheduling
    }
}

impl LocalMemoryAttachment {
    async fn project(&self, cwd: &Path) -> Result<(Arc<Project>, LocalMemoryStore)> {
        let this = &self.0.coordinator;
        if this.closed.load(Ordering::Acquire) || self.0.detached.load(Ordering::Acquire) {
            return Err(Error::message("Local memory coordinator is closed"));
        }
        let runtime = lock(&self.0.options).runtime.clone();
        let project = {
            let mut resolved = self.0.resolved.lock().await;
            if let Some(project) = resolved.get(cwd) {
                project.clone()
            } else {
                let identity = resolve_local_memory_project(runtime.as_ref(), cwd).await;
                let mut projects = lock(&this.projects);
                let project = projects
                    .iter()
                    .find(|p| p.identity.key == identity.key)
                    .cloned()
                    .unwrap_or_else(|| {
                        let project = Arc::new(Project::new(identity));
                        projects.push(project.clone());
                        project
                    });
                let weak = Arc::downgrade(&self.0);
                let mut members = lock(&project.members);
                if !members.iter().any(|member| Weak::ptr_eq(member, &weak)) {
                    members.push(weak);
                }
                drop(members);
                resolved.insert(cwd.to_owned(), project.clone());
                project
            }
        };
        let store = this.store(&project, runtime)?;
        this.initialize(&project, &self.0, &store).await?;
        Ok((project, store))
    }

    pub fn session_host(&self, cwd: PathBuf) -> Arc<dyn MemoryHost> {
        Arc::new(SessionHost {
            attachment: self.clone(),
            cwd,
        })
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        lock(&self.0.changes)
            .as_ref()
            .map_or_else(|| watch::channel(0).1, watch::Sender::subscribe)
    }

    pub fn set_selected_model(&self, model: Option<ModelReference>) {
        let mut options = lock(&self.0.options);
        options.selected_model = model;
        drop(options);
        self.selection_changed(true);
    }

    pub fn set_scope(
        &self,
        scoped: Option<Vec<ModelReference>>,
        available: bool,
        reason: Option<String>,
    ) {
        let mut options = lock(&self.0.options);
        let changed = options.scoped_models != scoped;
        if !changed && options.scheduling == available && options.unavailable_reason == reason {
            return;
        }
        options.scoped_models = scoped;
        options.scheduling = available;
        options.unavailable_reason = reason;
        drop(options);
        self.selection_changed(changed);
    }

    fn selection_changed(&self, clear_blocked: bool) {
        let weak = Arc::downgrade(&self.0);
        let this = &self.0.coordinator;
        for project in this.projects() {
            if lock(&project.members)
                .iter()
                .any(|member| member.ptr_eq(&weak))
            {
                if clear_blocked {
                    lock(&project.details).blocked.clear();
                }
                this.kick(project);
            }
        }
        this.changed();
    }

    pub fn busy(&self) -> bool {
        self.0.coordinator.projects().iter().any(|project| {
            let details = lock(&project.details);
            [&details.work, &details.recovery]
                .into_iter()
                .flatten()
                .any(|work| Arc::ptr_eq(&work.driver, &self.0))
        })
    }

    pub async fn settle(&self, mode: SettleMode) -> Result<()> {
        let force = matches!(mode, SettleMode::Force);
        self.0.draining.store(true, Ordering::Release);
        if force {
            self.0.closing.store(true, Ordering::Release);
        }
        let this = &self.0.coordinator;
        let mut result = Ok(());
        for project in this.projects() {
            if this.driver(&project, None).is_none() {
                project.cancel_timer(true);
            }
            let (work, recovery) = {
                let state = lock(&project.details);
                let mine = |work: &&Arc<Work>| Arc::ptr_eq(&work.driver, &self.0);
                (
                    state.work.as_ref().filter(mine).cloned(),
                    state.recovery.as_ref().filter(mine).cloned(),
                )
            };
            if let Some(work) = &work
                && force
            {
                work.abort.cancel();
            }
            if let Some(recovery) = recovery {
                recovery.abort.cancel();
                let _ = recovery.wait().await;
            }
            if let Some(work) = work
                && let Err(error) = work.wait().await
            {
                result = Err(error);
            }
            if force {
                let mut state = lock(&project.details);
                if state
                    .failed_driver
                    .as_ref()
                    .is_some_and(|driver| driver.ptr_eq(&Arc::downgrade(&self.0)))
                {
                    state.failed_driver = None;
                    state.storage_blocked = false;
                    state.blocked.clear();
                    if matches!(state.state, State::Error | State::Blocked) {
                        state.state = State::Idle;
                    }
                    state.message = None;
                }
            }
            this.kick(project);
        }
        result
    }

    pub async fn detach(&self) -> Result<()> {
        let result = self.settle(SettleMode::Force).await;
        self.0.detached.store(true, Ordering::Release);
        lock(&self.0.changes).take();
        let weak = Arc::downgrade(&self.0);
        for project in self.0.coordinator.projects() {
            lock(&project.members).retain(|member| !member.ptr_eq(&weak));
        }
        // Otherwise the entry stays until the next change of the memory state, which may never come.
        lock(&self.0.coordinator.attachments).retain(|member| !member.ptr_eq(&weak));
        self.0.resolved.lock().await.clear();
        self.0.projections.lock().await.clear();
        result
    }

    pub async fn status(&self, cwd: &Path) -> LocalMemoryStatus {
        let enabled =
            self.0.coordinator.enabled.load(Ordering::Acquire) && lock(&self.0.options).scheduling;
        self.status_inner(cwd, enabled)
            .await
            .unwrap_or_else(|error| LocalMemoryStatus {
                status: MemoryStatus {
                    enabled,
                    state: if enabled {
                        State::Error
                    } else {
                        State::Disabled
                    },
                    pending_checkpoints: 0,
                    memory_fingerprint: None,
                    last_processed_at: None,
                    message: Some(if control_error(&error) {
                        error.to_string()
                    } else {
                        STORAGE_UNAVAILABLE.into()
                    }),
                },
                ..Default::default()
            })
    }

    async fn status_inner(&self, cwd: &Path, enabled: bool) -> Result<LocalMemoryStatus> {
        let (project, store) = self.project(cwd).await?;
        let this = &self.0.coordinator;
        this.schedule_pending(&project).await;
        let state = store.status().await?;
        let control = store.control(this.now()).await?;
        let auto_disabled = control.get("autoDisabled").cloned();
        let enabled = enabled && auto_disabled.is_none();
        let reason = lock(&self.0.options).unavailable_reason.clone();
        let details = lock(&project.details);
        Ok(LocalMemoryStatus {
            status: MemoryStatus {
                enabled,
                state: if !enabled {
                    State::Disabled
                } else if parse_date(&control["nextRetryAt"]).is_some_and(|at| at > this.now()) {
                    State::Scheduled
                } else if details.state == State::Error {
                    State::Error
                } else if control.get("activeAttempt").is_some() {
                    State::Processing
                } else {
                    details.state
                },
                pending_checkpoints: state["pending"].as_object().map_or(0, serde_json::Map::len),
                memory_fingerprint: str_owned(&state["memoryFingerprint"]),
                last_processed_at: last_processed(&state).map(str::to_owned),
                message: details.message.clone().or(reason),
            },
            consecutive_failures: control["consecutiveFailures"]
                .as_f64()
                .map(|count| count as u64),
            next_retry_at: str_owned(&control["nextRetryAt"]),
            auto_disabled,
            last_run_id: str_owned(&control["activeAttempt"]["runId"])
                .or_else(|| str_owned(&control["lastOutcome"]["runId"])),
        })
    }

    pub async fn read_current(&self, cwd: &Path, session_storage: &Path) -> Result<MemorySnapshot> {
        let (project, store) = self.project(cwd).await?;
        let snapshot = store.read_current().await?;
        let key = (project.identity.key.clone(), session_storage.to_owned());
        let mut projections = self.0.projections.lock().await;
        if projections.get(&key) == Some(&snapshot.fingerprint) {
            let path = session_storage.join(store.memory_path());
            return create_memory_projection_snapshot(snapshot, &path.to_string_lossy())
                .map_err(Error::message);
        }
        let snapshot = store.project_to(session_storage, Some(snapshot)).await?;
        projections.insert(key, snapshot.fingerprint.clone());
        Ok(snapshot)
    }

    pub async fn record_checkpoint(&self, cwd: &Path, checkpoint: SessionCheckpoint) -> Result<()> {
        let (project, store) = self.project(cwd).await?;
        let this = &self.0.coordinator;
        let session = checkpoint.session_id.clone();
        if store.record_checkpoint_at(checkpoint, this.now()).await? {
            lock(&project.details).blocked.remove(&session);
            this.schedule_pending(&project).await;
            this.changed();
        }
        Ok(())
    }

    pub async fn canonical_directory(&self, cwd: &Path) -> Result<PathBuf> {
        // The original resolves the project on every call. That file I/O is where `/memory open`
        // first waits, so the reply to the command is written before the host form is requested.
        self.0.resolved.lock().await.remove(cwd);
        self.project(cwd)
            .await
            .map(|(_, store)| store.current_directory)
    }

    pub async fn run_now(&self, cwd: &Path) -> Result<LocalMemoryStatus> {
        let this = &self.0.coordinator;
        if this.eligible(&self.0) {
            let (project, _) = self.project(cwd).await?;
            loop {
                project.cancel_timer(false);
                let work = lock(&project.details).work.clone();
                let Some(work) = work else {
                    break;
                };
                let _ = work.wait().await;
            }
            {
                let mut details = lock(&project.details);
                details.blocked.clear();
                details.storage_blocked = false;
                details.message = None;
            }
            if let Some(work) = this.launch(&project, true, Some(&self.0)) {
                work.wait().await?;
            }
        }
        Ok(self.status(cwd).await)
    }

    pub async fn retry_project(&self, cwd: &Path) -> Result<LocalMemoryStatus> {
        let this = &self.0.coordinator;
        if this.eligible(&self.0) {
            let (project, store) = self.project(cwd).await?;
            if !this.eligible(&self.0) {
                return Ok(self.status(cwd).await);
            }
            let version = this.enable_version.load(Ordering::Acquire);
            project.cancel_timer(false);
            store
                .reset_project_control(this.now(), || {
                    this.eligible(&self.0) && version == this.enable_version.load(Ordering::Acquire)
                })
                .await?;
            this.changed();
            let pending = lock(&project.details).work.clone();
            if let Some(work) = pending {
                work.abort.cancel();
                let _ = work.wait().await;
            }
            return self.run_now(cwd).await;
        }
        Ok(self.status(cwd).await)
    }
}

struct SessionHost {
    attachment: LocalMemoryAttachment,
    cwd: PathBuf,
}

#[async_trait]
impl MemoryHost for SessionHost {
    async fn read_current(&self) -> felan_extension::Result<Option<MemorySnapshot>> {
        let root = lock(&self.attachment.0.options)
            .runtime
            .storage(StorageScope::Session)
            .root()
            .to_owned();
        self.attachment
            .read_current(&self.cwd, &root)
            .await
            .map(Some)
            .map_err(|error| error.to_string())
    }
    async fn record_checkpoint(
        &self,
        checkpoint: SessionCheckpoint,
    ) -> felan_extension::Result<()> {
        self.attachment
            .record_checkpoint(&self.cwd, checkpoint)
            .await
            .map_err(|error| error.to_string())
    }
    async fn status(&self) -> felan_extension::Result<MemoryStatus> {
        Ok(self.attachment.status(&self.cwd).await.status)
    }
}

fn last_processed(state: &Value) -> Option<&str> {
    state["processed"]
        .as_object()?
        .values()
        .filter_map(|entry| entry["processedAt"].as_str())
        .max()
}

pub(crate) fn parse_date(value: &Value) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()
}

fn str_owned(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn same_cursor(left: &SessionCheckpoint, right: &SessionCheckpoint) -> bool {
    left.leaf_id == right.leaf_id && left.transcript_digest == right.transcript_digest
}

fn is_blocked(
    blocked: &HashMap<String, SessionCheckpoint>,
    checkpoint: &SessionCheckpoint,
) -> bool {
    blocked
        .get(&checkpoint.session_id)
        .is_some_and(|old| same_cursor(old, checkpoint))
}

fn control_error(error: &Error) -> bool {
    error
        .to_string()
        .starts_with("Local memory control is malformed or unsupported;")
}
