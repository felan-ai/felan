use super::*;
use crate::{
    admission::{Options, OrderedAdmission, StoreProtocol},
    host_config::{HostComposition, HostConfig, HostManager},
    ipc::{LocalConnection, LocalIpcListener, listen_local_ipc},
    ownership::{DaemonOwnership, OwnershipStatus},
    provider::{
        Factories, HostServices, HostServicesRequest, LoadedProviders, ProviderPlan, RUNTIME,
        RuntimeRequest, SESSION_RUNTIME, Service, ServicePort, mkdir_private,
    },
    supervisor::{BoundedDaemonLogs, LogStream, acquire_for_launch},
    target::{LaunchArgs, TargetKind},
};
use felan_extension::providers::ModelRuntime;
use felan_protocol::DaemonIdentity;
use felan_store::{ControlStore, StoreOptions};
use std::path::{Path, PathBuf};
use tokio::task::JoinHandle;

pub struct RegistryInputs {
    pub owner: DaemonOwnership,
    pub store: Arc<Mutex<ControlStore>>,
    pub providers: Arc<LoadedProviders>,
    pub models: Arc<dyn ModelRuntime>,
    pub config: HostConfig,
    pub logs: Arc<Mutex<BoundedDaemonLogs>>,
}
#[async_trait]
pub trait DaemonWork: Send + Sync {
    fn maintenance(&self) -> Arc<dyn ServicePort>;
    async fn create_registry_and_broker(&self, input: RegistryInputs) -> Result<()>;
    async fn bind_host_services(&self, setup: HostServices) -> Result<()>;
    async fn start_remote(&self, _admission: OrderedAdmission) {}
    async fn stop_remote(&self) {}
    async fn connection(
        &self,
        connection: LocalConnection,
        lifecycle: HostLifecycle,
        admission: OrderedAdmission,
    );
    fn begin_drain(&self) -> Result<()>;
    fn hold_admission(&self) -> Result<()>;
    fn end_drain(&self) -> Result<()>;
    async fn activity(&self) -> Result<Activity>;
    fn holds_runs(&self) -> bool {
        false
    }
    async fn hold_runs(&self, _signal: CancellationToken) -> Result<u64> {
        Err(unavailable_hold())
    }
    fn restoring(&self) -> bool {
        false
    }
    fn fenced(&self) -> bool;
    async fn drain_setup(&self) -> Result<()>;
    async fn drain_broker(&self, interrupt: bool) -> Result<()>;
    async fn wait_for_drain(&self, signal: CancellationToken) -> Result<()>;
    async fn shutdown_registry(&self, interrupt: bool) -> Result<()>;
    fn seal_commands(&self);
    async fn settle_commands(&self) -> Result<()>;
    async fn dispose_sessions(&self) -> Result<()>;
    async fn stop_session_threads(&self) -> Result<()> {
        Ok(())
    }
    async fn evict_idle(&self) -> Result<()>;
    /// Settles the interrupted runs of sessions that the limit on detached sessions evicted in the last minute.
    async fn settle_early_evictions(&self) -> Result<()>;
    async fn warm_legacy(&self, signal: CancellationToken) -> Result<()>;
    async fn restore_recovered(&self) -> Result<()>;
    async fn ownership_lost(&self);
}
pub struct ServiceOptions {
    pub manager: HostManager,
    pub factories: Factories,
    pub coordinator: PathBuf,
    pub drain_timeout_ms: u64,
    pub hold_timeout_ms: u64,
}
impl ServiceOptions {
    pub fn new(manager: HostManager, factories: Factories, coordinator: PathBuf) -> Self {
        Self {
            manager,
            factories,
            coordinator,
            drain_timeout_ms: 30000,
            hold_timeout_ms: 60000,
        }
    }
}
pub struct DaemonService {
    pub owner: DaemonOwnership,
    pub lifecycle: HostLifecycle,
    pub admission: OrderedAdmission,
    pub providers: Arc<LoadedProviders>,
    pub host_config: HostConfig,
    config_path: Option<PathBuf>,
    manager: HostManager,
    resources: Arc<Resources>,
}
impl DaemonService {
    pub fn current_composition(&self) -> Result<HostComposition> {
        let cfg = self
            .manager
            .load(self.owner.target().agent_dir(), self.config_path.as_deref())?;
        self.manager.resolve(&cfg)
    }
    pub async fn request_stop(&self) -> Result<Value> {
        let mut bytes = *uuid::Uuid::new_v4().as_bytes();
        bytes[..6].copy_from_slice(&now().to_be_bytes()[2..]);
        bytes[6] = bytes[6] & 15 | 0x70;
        let id = uuid::Uuid::from_bytes(bytes).to_string();
        let t = self.owner.target();
        let principal = format!("local:{}:{}", t.principal(), t.namespace_id());
        let req = json!({"v":1,"id":id,"op":"host.stop","params":{"expected":self.owner.identity(),"mode":"drain"}});
        let response = self
            .admission
            .submit(&req, &principal, Some(self.lifecycle.handler()), None)?
            .await?;
        self.lifecycle
            .after_response(&id, response["outcome"] == "accepted");
        Ok(response)
    }
    pub(crate) async fn retire_removed_runtime(&self) {
        let r = &self.resources;
        r.runtime_removed.cancelled().await;
        // The store is fenced. If cleanup needs to write to it, keep the claims held.
        let result = async {
            r.work.drain_setup().await?;
            r.providers.settle(Mode::Drain).await?;
            r.close(false).await
        }
        .await;
        if result.is_err() {
            eprintln!("Daemon runtime directory was removed, but local work could not be settled.");
            std::future::pending::<()>().await;
        }
        let _ = self.owner.release();
    }
}
struct Resources {
    owner: DaemonOwnership,
    store: Arc<Mutex<ControlStore>>,
    logs: Arc<Mutex<BoundedDaemonLogs>>,
    providers: Arc<LoadedProviders>,
    work: Arc<dyn DaemonWork>,
    listener: tokio::sync::Mutex<Option<LocalIpcListener>>,
    stop: CancellationToken,
    runtime_removed: CancellationToken,
    jobs: Mutex<Vec<JoinHandle<()>>>,
    admission: OrderedAdmission,
}
impl Resources {
    async fn close(&self, settle_evicted: bool) -> Result<()> {
        self.stop.cancel();
        let jobs = std::mem::take(&mut *self.jobs.lock().unwrap());
        for job in jobs {
            job.await
                .map_err(|_| Error::new("unavailable", "Daemon background work failed."))?;
        }
        self.work.seal_commands();
        self.admission.settle().await;
        self.work.settle_commands().await?;
        if settle_evicted {
            // Not earlier: until here the drain can still fail or be cancelled, and the runs would stay settled.
            self.work.settle_early_evictions().await?;
        }
        self.work.dispose_sessions().await?;
        // The connector outlives the sessions: it records their eviction in the outbox for the next start to publish.
        self.work.stop_remote().await;
        self.providers.dispose().await?;
        if let Some(l) = self.listener.lock().await.take() {
            l.close().await;
        }
        self.work.stop_session_threads().await?;
        self.store.lock().unwrap().close();
        self.logs.lock().unwrap().close();
        Ok(())
    }
}
#[async_trait]
impl LifecycleHost for Resources {
    fn assert_identity(&self, v: &Value) -> Result<()> {
        let id: DaemonIdentity = serde_json::from_value(v.clone())?;
        self.owner
            .target()
            .assert_identity(&id, self.owner.identity())
    }
    fn begin_drain(&self) -> Result<()> {
        self.work.begin_drain()
    }
    fn end_drain(&self) -> Result<()> {
        self.work.end_drain()
    }
    fn supports_hold(&self) -> bool {
        true
    }
    fn supports_hold_runs(&self) -> bool {
        self.work.holds_runs()
    }
    fn restoring(&self) -> bool {
        self.work.restoring()
    }
    fn hold_admission(&self) -> Result<()> {
        self.work.hold_admission()
    }
    async fn activity(&self) -> Result<Activity> {
        self.work.activity().await
    }
    async fn hold_runs(&self, s: CancellationToken) -> Result<u64> {
        self.work.hold_runs(s).await
    }
    fn can_retry(&self) -> bool {
        self.owner.assert_current().is_ok()
            && self.store.lock().unwrap().assert_current().is_ok()
            && !self.work.fenced()
    }
    fn record(&self, event: &'static str) -> Result<()> {
        let (level, message) = crate::operational_log::event(event)
            .ok_or_else(|| Error::new("invalid_request", "Unknown operational event."))?;
        self.logs.lock().unwrap().write(
            LogStream::Stdout,
            &felan_json::to_string(&json!({"timestamp":now(),"level":level,"message":message})),
        )
    }
    fn on_blocked(&self, b: &Value) {
        let detail = format!(
            "Daemon shutdown failed at {}: {}",
            b["step"].as_str().unwrap_or("settlement"),
            b["message"].as_str().unwrap_or_default()
        );
        let _ = self.logs.lock().unwrap().write(
            LogStream::Stdout,
            &felan_json::to_string(
                &json!({"timestamp":now(),"level":"error","message":diagnostic_message(&detail)}),
            ),
        );
        let mut row = json!({"event":"shutdown_blocked"});
        row.as_object_mut()
            .unwrap()
            .extend(b.as_object().unwrap().clone());
        let _ = self
            .logs
            .lock()
            .unwrap()
            .write(LogStream::Stderr, &felan_json::to_string(&row));
    }
    async fn settle(&self, mode: Mode, signal: CancellationToken) -> Result<()> {
        let registry = async {
            if mode == Mode::Force {
                let (a, b) = tokio::join!(
                    self.work.drain_broker(true),
                    self.work.shutdown_registry(true)
                );
                a?;
                b
            } else {
                self.work.drain_broker(false).await?;
                self.work.wait_for_drain(signal.clone()).await?;
                if signal.is_cancelled() {
                    return Err(Error::new("unavailable", "Settlement cancelled."));
                }
                self.work.shutdown_registry(false).await
            }
        };
        let (a, b) = tokio::join!(self.work.drain_setup(), registry);
        a?;
        b?;
        if signal.is_cancelled() {
            return Err(Error::new("unavailable", "Settlement cancelled."));
        }
        self.admission.settle().await;
        self.work.settle_commands().await?;
        self.providers.settle(mode).await
    }
    async fn complete(&self, _: Action) -> Result<()> {
        self.close(true).await?;
        self.owner.release()
    }
}
pub async fn start_service(
    args: LaunchArgs,
    options: ServiceOptions,
    work: Arc<dyn DaemonWork>,
) -> Result<DaemonService> {
    let owner =
        acquire_for_launch(&args.target, &options.coordinator, args.replacing.as_ref()).await?;
    let mut sink = None;
    let mut providers = None;
    let mut store = None;
    let mut resources = None;
    let mut registry = false;
    let mut setup = false;
    let result = async {
        let logs = Arc::new(Mutex::new(BoundedDaemonLogs::open(owner.clone(), 32768)?));
        sink = Some(logs.clone());
        let agent = owner.target().agent_dir();
        let cfg = options.manager.load(agent, args.host_config.as_deref())?;
        let plan = ProviderPlan::resolve(
            &cfg,
            &options.manager,
            &options.factories,
            &[RUNTIME, SESSION_RUNTIME],
        )?;
        let loaded = Arc::new(LoadedProviders::new(plan, work.maintenance()));
        providers = Some(loaded.clone());
        loaded.create().await?;
        let control = Arc::new(Mutex::new(ControlStore::open(
            Arc::new(owner.clone()),
            Arc::new(StoreProtocol),
            StoreOptions::default(),
        )?));
        store = Some(control.clone());
        control.lock().unwrap().own_persisted_roots()?;
        let services = loaded.services().await;
        let Some(Service::SessionRuntime(session_runtime)) = services.get(SESSION_RUNTIME) else {
            return Err(Error::new("unavailable", "Session runtime is unavailable."));
        };
        let Some(Service::Runtime(runtime)) = services.get(RUNTIME) else {
            return Err(Error::new("unavailable", "Host runtime is unavailable."));
        };
        let models = session_runtime.create_host_model_runtime(agent)?;
        registry = true;
        work.create_registry_and_broker(RegistryInputs {
            owner: owner.clone(),
            store: control.clone(),
            providers: loaded.clone(),
            models: models.clone(),
            config: cfg.clone(),
            logs: logs.clone(),
        })
        .await?;
        let setup_storage = owner.assert_owns_path(&agent.join("storage/setup"))?;
        let agent_storage = owner.assert_owns_path(&agent.join("storage/agent"))?;
        mkdir_private(&setup_storage)?;
        mkdir_private(&agent_storage)?;
        let setup_runtime = runtime.create_runtime(RuntimeRequest {
            cwd: agent.into(),
            agent_dir: agent.into(),
            session_storage: setup_storage,
            agent_storage,
        })?;
        let packages = cfg
            .extensions()
            .iter()
            .map(|e| e["package"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        let definitions = session_runtime.configuration(&packages)?;
        setup = true;
        let host = session_runtime.create_host_services(HostServicesRequest {
            dependency_installs: cfg.dependency_install_policy(
                std::env::var_os("FELAN_DEPENDENCY_INSTALLS").as_deref(),
            ),
            target: owner.target().clone(),
            owner: Arc::new(owner.clone()),
            models: models.clone(),
            agent_dir: agent.into(),
            home_dir: owner.target().directory().into(),
            runtime: setup_runtime,
            definitions,
        })?;
        let setup_service = host.setup.clone();
        work.bind_host_services(host).await?;
        loaded
            .maintenance
            .models
            .set(models)
            .map_err(|_| Error::new("unavailable", "Host maintenance cannot be rebound."))?;
        loaded.activate().await?;
        let admission = OrderedAdmission::new(control.clone(), Options::default())?;
        let r = Arc::new(Resources {
            owner: owner.clone(),
            store: control,
            logs,
            providers: loaded.clone(),
            work: work.clone(),
            listener: Default::default(),
            stop: CancellationToken::new(),
            runtime_removed: CancellationToken::new(),
            jobs: Default::default(),
            admission: admission.clone(),
        });
        resources = Some(r.clone());
        let lifecycle =
            HostLifecycle::new(r.clone(), options.drain_timeout_ms, options.hold_timeout_ms)?;
        let a = admission.clone();
        let l = lifecycle.clone();
        let w = work.clone();
        work.start_remote(admission.clone()).await;
        let listen = listen_local_ipc(owner.clone(), move |c| {
            let (l, a, w) = (l.clone(), a.clone(), w.clone());
            async move { w.connection(c, l, a).await }
        })
        .await?;
        *r.listener.lock().await = Some(listen);
        r.record("started")?;
        if let Some(setup) = setup_service {
            r.jobs.lock().unwrap().push(tokio::spawn(async move {
                setup.start_dependency_installs().await;
            }));
        }
        let isolated = matches!(args.target.kind, TargetKind::Isolated | TargetKind::Trial);
        let monitor = tokio::spawn(monitor(lifecycle.clone(), r.clone(), isolated));
        let rr = r.clone();
        let warm = tokio::spawn(async move {
            if rr.work.warm_legacy(rr.stop.clone()).await.is_err() && !rr.stop.is_cancelled() {
                let _ = rr.record("legacy_warmup_failed");
            }
        });
        let w = work.clone();
        let restore = tokio::spawn(async move {
            let _ = w.restore_recovered().await;
        });
        r.jobs.lock().unwrap().extend([monitor, warm, restore]);
        Ok(DaemonService {
            owner: owner.clone(),
            lifecycle,
            admission,
            providers: loaded,
            host_config: cfg,
            manager: options.manager,
            config_path: args.host_config,
            resources: r,
        })
    }
    .await;
    if let Err(e) = &result {
        if let Some(s) = &sink {
            let _ = s.lock().unwrap().write(
                LogStream::Stderr,
                &diagnostic_message(&format!("Error: {}", e.message)),
            );
        }
        let cleanup: Result<()> = async {
            if let Some(r) = &resources {
                r.stop.cancel();
                if let Some(l) = r.listener.lock().await.take() {
                    l.close().await;
                }
            }
            if setup {
                work.drain_setup().await?;
            }
            if registry {
                work.stop_remote().await;
                work.shutdown_registry(false).await?;
                work.dispose_sessions().await?;
            }
            if let Some(p) = &providers {
                p.dispose().await?;
            }
            if registry {
                work.stop_session_threads().await?;
            }
            if let Some(store) = &store {
                store.lock().unwrap().close();
            }
            if let Some(s) = &sink {
                s.lock().unwrap().close();
            }
            owner.release()
        }
        .await;
        if cleanup.is_err() {
            if let Some(s) = &sink {
                let _ = s.lock().unwrap().write(
                    LogStream::Stderr,
                    "Daemon startup cleanup is blocked; ownership remains held.",
                );
            }
            std::future::pending::<()>().await;
        }
    }
    result
}
pub fn sibling_coordinator(target_directory: &Path) -> Result<PathBuf> {
    target_directory
        .parent()
        .map(|p| p.join("coordinator"))
        .ok_or_else(|| Error::new("invalid_target", "Invalid isolated coordinator directory."))
}

async fn monitor(lifecycle: HostLifecycle, r: Arc<Resources>, isolated: bool) {
    let mut loss = r.owner.subscribe();
    let every = Duration::from_secs(15);
    let mut idle = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    loop {
        tokio::select! {
            _ = r.stop.cancelled() => break,
            lost = async { loss.wait_for(|s| *s != OwnershipStatus::Current).await.is_ok_and(|s| *s == OwnershipStatus::Lost) } => {
                if lost {
                    let was_ready = lifecycle.block_for_ownership_loss();
                    r.stop.cancel();
                    let watched = was_ready && isolated;
                    let retire = watched && r.owner.runtime_removed() && r.work.begin_drain().is_ok();
                    r.work.ownership_lost().await;
                    let mut removal = r.owner.runtime_removal();
                    if retire
                        || watched
                            && removal.wait_for(|gone| *gone).await.is_ok()
                            && r.work.begin_drain().is_ok()
                    {
                        r.runtime_removed.cancel();
                    }
                }
                break;
            }
            _ = idle.tick() => {
                if lifecycle.state() == "ready" && let Err(e) = r.work.evict_idle().await { lifecycle.block(e, "idle-eviction"); }
            }
        }
    }
}
