use super::*;
use crate::{
    admission::{Options, OrderedAdmission, StoreProtocol},
    host_config::{HostComposition, HostConfig, HostManager, load_host_config},
    ipc::{LocalConnection, LocalIpcListener, listen_local_ipc},
    ownership::{DaemonOwnership, OwnershipStatus},
    provider::{
        Factories, HostServices, HostServicesRequest, LoadedProviders, ProviderPlan, RUNTIME,
        RuntimeRequest, SESSION_RUNTIME, Service, ServicePort, mkdir_private,
    },
    supervisor::{BoundedDaemonLogs, LogStream, acquire_for_launch},
    target::LaunchArgs,
};
use felan_models::ModelRegistry;
use felan_protocol::DaemonIdentity;
use felan_store::{ControlStore, StoreOptions};
use std::path::{Path, PathBuf};
use tokio::task::JoinHandle;

pub struct RegistryInputs {
    pub owner: DaemonOwnership,
    pub store: Arc<Mutex<ControlStore>>,
    pub providers: Arc<LoadedProviders>,
    pub models: Arc<ModelRegistry>,
    pub config: HostConfig,
}
#[async_trait]
pub trait DaemonWork: Send + Sync {
    fn maintenance(&self) -> Arc<dyn ServicePort>;
    async fn create_registry_and_broker(&self, input: RegistryInputs) -> Result<()>;
    async fn bind_host_services(&self, setup: HostServices) -> Result<()>;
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
    async fn drain_broker(&self) -> Result<()>;
    async fn wait_for_drain(&self, signal: CancellationToken) -> Result<()>;
    async fn shutdown_registry(&self, interrupt: bool) -> Result<()>;
    fn seal_commands(&self);
    async fn settle_commands(&self) -> Result<()>;
    async fn dispose_sessions(&self) -> Result<()>;
    async fn evict_idle(&self) -> Result<()>;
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
}
impl DaemonService {
    pub fn current_composition(&self) -> Result<HostComposition> {
        let cfg = load_host_config(
            self.owner.target().agent_dir(),
            self.config_path.as_deref(),
            self.manager.packaged_default.as_deref(),
        )?;
        self.manager.resolve(&cfg.config)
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
}
struct Resources {
    owner: DaemonOwnership,
    store: Arc<Mutex<ControlStore>>,
    logs: Arc<Mutex<BoundedDaemonLogs>>,
    providers: Arc<LoadedProviders>,
    work: Arc<dyn DaemonWork>,
    listener: tokio::sync::Mutex<Option<LocalIpcListener>>,
    stop: CancellationToken,
    jobs: Mutex<Vec<JoinHandle<()>>>,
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
        let (level, message) = match event {
            "started" => ("info", "Daemon is ready."),
            "stop_requested" => ("info", "Explicit daemon stop requested."),
            "restart_requested" => ("info", "Explicit daemon restart requested."),
            "drain_blocked" => (
                "error",
                "Daemon shutdown is blocked; ownership remains held.",
            ),
            "drain_cancelled" => (
                "warning",
                "Daemon drain did not finish because work is still active; the daemon keeps running. Use force to interrupt it.",
            ),
            "releasing" => ("info", "Owned work settled; releasing daemon ownership."),
            "hold_started" => (
                "info",
                "Daemon is idle and holds admission closed until a stop or restart arrives.",
            ),
            "hold_expired" => (
                "info",
                "No stop or restart arrived while the daemon held admission; admission reopened.",
            ),
            "legacy_warmup_failed" => (
                "warning",
                "Pre-daemon session titles could not be read in the background; listings read them on request.",
            ),
            _ => return Err(Error::new("invalid_request", "Unknown operational event.")),
        };
        self.logs.lock().unwrap().write(
            LogStream::Stdout,
            &felan_json::to_string(&json!({"timestamp":now(),"level":level,"message":message})),
        )
    }
    fn on_blocked(&self, b: &Value) {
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
                let (a, b) =
                    tokio::join!(self.work.drain_broker(), self.work.shutdown_registry(true));
                a?;
                b
            } else {
                self.work.drain_broker().await?;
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
        self.work.settle_commands().await?;
        self.providers.settle(mode).await
    }
    async fn complete(&self, _: Action) -> Result<()> {
        self.stop.cancel();
        let jobs = std::mem::take(&mut *self.jobs.lock().unwrap());
        for job in jobs {
            job.await
                .map_err(|_| Error::new("unavailable", "Daemon background work failed."))?;
        }
        self.work.seal_commands();
        self.work.settle_commands().await?;
        self.work.dispose_sessions().await?;
        self.providers.dispose().await?;
        if let Some(l) = self.listener.lock().await.take() {
            l.close().await;
        }
        self.store.lock().unwrap().close();
        self.logs.lock().unwrap().close();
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
        let cfg = load_host_config(
            agent,
            args.host_config.as_deref(),
            options.manager.packaged_default.as_deref(),
        )?
        .config;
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
        let models = Arc::new(session_runtime.create_model_runtime(agent)?);
        registry = true;
        work.create_registry_and_broker(RegistryInputs {
            owner: owner.clone(),
            store: control.clone(),
            providers: loaded.clone(),
            models: models.clone(),
            config: cfg.clone(),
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
            target: owner.target().clone(),
            owner: Arc::new(owner.clone()),
            models: models.clone(),
            agent_dir: agent.into(),
            home_dir: owner.target().directory().into(),
            runtime: setup_runtime,
            definitions,
        })?;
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
            jobs: Default::default(),
        });
        resources = Some(r.clone());
        let lifecycle =
            HostLifecycle::new(r.clone(), options.drain_timeout_ms, options.hold_timeout_ms)?;
        let a = admission.clone();
        let l = lifecycle.clone();
        let w = work.clone();
        let loss = owner.subscribe();
        let listen = listen_local_ipc(owner.clone(), move |c| {
            let (l, a, w) = (l.clone(), a.clone(), w.clone());
            async move { w.connection(c, l, a).await }
        })
        .await?;
        *r.listener.lock().await = Some(listen);
        r.record("started")?;
        let monitor = tokio::spawn(monitor(
            lifecycle.clone(),
            work.clone(),
            r.stop.clone(),
            loss,
        ));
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
                work.shutdown_registry(false).await?;
                work.dispose_sessions().await?;
            }
            if let Some(p) = &providers {
                p.dispose().await?;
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

async fn monitor(
    lifecycle: HostLifecycle,
    work: Arc<dyn DaemonWork>,
    stop: CancellationToken,
    mut loss: watch::Receiver<OwnershipStatus>,
) {
    let every = Duration::from_secs(15);
    let mut idle = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            changed = loss.changed() => {
                if changed.is_err() { break; }
                if *loss.borrow_and_update() == OwnershipStatus::Lost {
                    lifecycle.block(Error::new("ownership_lost", "Daemon ownership was lost."), "ownership-lost");
                    stop.cancel();
                    work.ownership_lost().await;
                    break;
                }
            }
            _ = idle.tick() => {
                if lifecycle.state() == "ready" && let Err(e) = work.evict_idle().await { lifecycle.block(e, "idle-eviction"); }
            }
        }
    }
}
