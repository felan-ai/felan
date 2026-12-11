use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    lifecycle::Mode,
    provider::{
        CreateContext, Declaration, Instance, MAINTENANCE, ProviderFactory, ProviderHooks,
        ProviderScope, Service,
    },
};
use felan_ext_memory::{
    contracts::{MEMORY_SCHEDULER_SERVICE, MemorySchedulerProjectStatus, MemorySchedulerService},
    daemon_provider::{MemoryScheduler, MemorySchedulerOptions},
    local::dreamer::{MemoryWorkerFactory, MemoryWorkerRequest},
};
use felan_extension::{providers::SessionModels, services::*};
use felan_models::ModelReference;
use felan_runtime::CancellationToken;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

pub(crate) const SPEC: &str = "@felan-ai/ext-memory/daemon";
pub(crate) const IDENTITY: &str = "felan-daemon-bin/memory/v1";

pub(crate) struct Worker;
#[async_trait]
impl MemoryWorkerFactory for Worker {
    async fn open(
        &self,
        workers: &dyn WorkerLauncher,
        request: MemoryWorkerRequest,
    ) -> felan_extension::Result<Arc<dyn HostWorker>> {
        let mut transcript = felan_session::Transcript::in_memory(request.runtime.cwd())
            .map_err(|error| error.to_string())?;
        transcript
            .set_session_file(&request.transcript_path)
            .map_err(|error| error.to_string())?;
        workers
            .open(WorkerOptions {
                runtime: request.runtime,
                transcript,
                settings: request.settings,
                model: request.model,
                thinking_level: Some(request.thinking_level),
                custom_tools: request.custom_tools,
                append_system_prompt: request.append_system_prompt,
                allowed_tools: request.allowed_tools,
                signal: Some(request.signal),
            })
            .await
    }
}

pub(crate) struct Factory;
#[async_trait]
impl ProviderFactory for Factory {
    fn declaration(&self) -> Declaration {
        Declaration {
            scope: ProviderScope::Daemon,
            provides: vec![MEMORY_SCHEDULER_SERVICE.key().to_string()],
            requires: vec![MAINTENANCE.into()],
            optional: vec![HOST_MODELS_SERVICE.key().to_string()],
            options: None,
        }
    }
    async fn create(&self, context: CreateContext) -> Result<Instance> {
        let unavailable =
            || Error::new("unavailable", "Memory scheduler requires host maintenance");
        let Some(Service::Maintenance(maintenance)) = context.dependencies.get(MAINTENANCE) else {
            return Err(unavailable());
        };
        let key = HOST_MODELS_SERVICE.key().to_string();
        let models = match context.dependencies.get(key.as_str()) {
            Some(Service::Data(port)) => port.clone().extension(key.as_str()),
            Some(Service::Extension(service)) => Some(service.clone()),
            _ => None,
        };
        let services = Services::default();
        if let Some(models) = models {
            models.install(&services).map_err(unavailable_service)?;
        }
        let slot = Arc::new(Scheduler::default());
        Ok(Instance {
            implementations: [(
                MEMORY_SCHEDULER_SERVICE.key().to_string(),
                Service::Extension(ProvidedService::new(
                    &MEMORY_SCHEDULER_SERVICE,
                    slot.clone(),
                )),
            )]
            .into(),
            hooks: Box::new(Hooks {
                port: maintenance.port.clone(),
                models: services
                    .get(&HOST_MODELS_SERVICE)
                    .map_err(unavailable_service)?,
                slot,
            }),
            inline_extensions: vec![],
        })
    }
}
fn unavailable_service(message: String) -> Error {
    Error::new("unavailable", message)
}

struct Maintenance(Arc<dyn HostMaintenance>);

#[async_trait]
impl HostMaintenance for Maintenance {
    fn agent_dir(&self) -> &Path {
        self.0.agent_dir()
    }
    fn model_runtime(&self) -> &SessionModels {
        self.0.model_runtime()
    }
    fn signal(&self) -> CancellationToken {
        self.0.signal()
    }
    async fn allowed_models(
        &self,
        signal: Option<&CancellationToken>,
    ) -> felan_extension::Result<Option<Vec<ModelReference>>> {
        self.0.allowed_models(signal).await
    }
    fn sessions(
        &self,
        selector: SessionsSelector,
    ) -> felan_extension::Result<Arc<dyn SessionsHistory>> {
        Ok(Arc::new(MaintenanceHistory(self.0.sessions(selector)?)))
    }
    fn workers(&self) -> &dyn WorkerLauncher {
        self.0.workers()
    }
}

struct MaintenanceHistory(Arc<dyn SessionsHistory>);

#[async_trait]
impl SessionsHistory for MaintenanceHistory {
    fn current(&self) -> SessionRef {
        self.0.current()
    }
    async fn list(
        &self,
        _: HistoryScope,
        options: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>> {
        // A maintenance reader has no current session. Its selector sets visibility.
        self.0.list(HistoryScope::Visible, options).await
    }
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        options: PageOptions,
    ) -> SessionResult<HistoryPage> {
        self.0.history(id, at, options).await
    }
    async fn checkpoint(
        &self,
        id: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        self.0.checkpoint(id, signal).await
    }
}

#[derive(Default)]
struct Scheduler(OnceLock<Arc<MemoryScheduler>>);
#[async_trait]
impl MemorySchedulerService for Scheduler {
    async fn status(&self) -> std::result::Result<Vec<MemorySchedulerProjectStatus>, String> {
        match self.0.get() {
            Some(scheduler) => scheduler.status().await,
            None => Ok(vec![]),
        }
    }
}
struct Hooks {
    port: Arc<dyn felan_daemon::provider::ServicePort>,
    models: Option<Arc<dyn ModelsService>>,
    slot: Arc<Scheduler>,
}
#[async_trait]
impl ProviderHooks for Hooks {
    fn busy(&self) -> bool {
        self.slot.0.get().is_some_and(|scheduler| scheduler.busy())
    }
    async fn activate(&self) -> Result<()> {
        let services = Services::default();
        let service = self.port.clone().extension(MAINTENANCE).ok_or_else(|| {
            unavailable_service("Memory scheduler requires host maintenance".into())
        })?;
        service.install(&services).map_err(unavailable_service)?;
        let maintenance = services
            .get(&HOST_MAINTENANCE_SERVICE)
            .map_err(unavailable_service)?
            .ok_or_else(|| {
                unavailable_service("Memory scheduler requires host maintenance".into())
            })?;
        let scheduler = MemoryScheduler::new(
            Arc::new(Maintenance(maintenance)),
            self.models.clone(),
            MemorySchedulerOptions {
                worker_factory: Some(Arc::new(Worker)),
                ..Default::default()
            },
        )
        .map_err(unavailable_service)?;
        scheduler.activate().map_err(unavailable_service)?;
        self.slot
            .0
            .set(scheduler)
            .map_err(|_| unavailable_service("Memory scheduler is already active".into()))
    }
    async fn settle(&self, mode: Mode) -> Result<()> {
        if let Some(scheduler) = self.slot.0.get() {
            scheduler
                .settle(if mode == Mode::Force {
                    SettleMode::Force
                } else {
                    SettleMode::Drain
                })
                .await
                .map_err(unavailable_service)?;
        }
        Ok(())
    }
    async fn dispose(&self) -> Result<()> {
        if let Some(scheduler) = self.slot.0.get() {
            scheduler.dispose().await.map_err(unavailable_service)?;
        }
        Ok(())
    }
}
