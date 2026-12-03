use crate::{Result as DaemonResult, provider::ServicePort, registry::Registry};
use async_trait::async_trait;
use felan_engine::{AgentSession, SessionOptions};
use felan_extension::{Mode, Result, automation::Release, providers::SessionModels, services::*};
use felan_models::{CancellationToken, ModelReference};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak, atomic::Ordering},
};

#[derive(Default)]
pub(crate) struct Maintenance {
    binding: OnceLock<MaintenanceBinding>,
    signal: CancellationToken,
}
struct MaintenanceBinding {
    registry: Weak<Registry>,
    agent_dir: PathBuf,
    models: SessionModels,
}
impl Maintenance {
    pub(crate) fn bind(&self, registry: &Arc<Registry>) {
        let _ = self.binding.set(MaintenanceBinding {
            registry: Arc::downgrade(registry),
            agent_dir: registry.input.owner.target().agent_dir().into(),
            models: felan_extension::Runner::default()
                .model_registry(registry.input.models.clone()),
        });
    }
    fn bound(&self) -> &MaintenanceBinding {
        self.binding
            .get()
            .expect("Host maintenance is bound before activation.")
    }
    fn registry(&self) -> Result<Arc<Registry>> {
        self.bound()
            .registry
            .upgrade()
            .ok_or_else(|| "Host maintenance is unavailable.".into())
    }
}
#[async_trait]
impl ServicePort for Maintenance {
    fn extension(self: Arc<Self>, key: &str) -> Option<ProvidedService> {
        (key == crate::provider::MAINTENANCE && self.binding.get().is_some())
            .then(|| ProvidedService::new(&HOST_MAINTENANCE_SERVICE, self))
    }
    async fn call(&self, _: &str, _: Value, _: CancellationToken) -> DaemonResult<Value> {
        Err(crate::Error::new(
            "unsupported",
            "Host maintenance is a typed service.",
        ))
    }
}
#[async_trait]
impl HostMaintenance for Maintenance {
    fn agent_dir(&self) -> &Path {
        &self.bound().agent_dir
    }
    fn model_runtime(&self) -> &SessionModels {
        &self.bound().models
    }
    fn signal(&self) -> CancellationToken {
        self.signal.clone()
    }
    async fn allowed_models(
        &self,
        signal: Option<&CancellationToken>,
    ) -> Result<Option<Vec<ModelReference>>> {
        let registry = self.registry()?;
        let settings =
            crate::configuration::read_engine_settings(&self.agent_dir().join("settings.json"))
                .map_err(|error| error.message)?;
        let patterns = settings["enabledModels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if patterns.is_empty() {
            return Ok(None);
        }
        let available = self.model_runtime().get_available().await?;
        check(&registry, signal)?;
        Ok(Some(
            felan_catalog::resolver::resolve_scope(&patterns, &available)
                .scoped_models
                .into_iter()
                .map(|m| ModelReference {
                    provider: m.model.provider.clone(),
                    id: m.model.id.clone(),
                })
                .collect(),
        ))
    }
    fn sessions(&self, selector: SessionsSelector) -> Result<Arc<dyn SessionsHistory>> {
        let project = match selector {
            SessionsSelector::All => None,
            SessionsSelector::Project { cwd } => Some(cwd),
        };
        crate::session_services::history::host_backend(&self.registry()?, project)
            .map(|history| history as Arc<dyn SessionsHistory>)
            .map_err(|error| error.message)
    }
    fn workers(&self) -> &dyn WorkerLauncher {
        self
    }
}
#[async_trait]
impl WorkerLauncher for Maintenance {
    async fn open(&self, options: WorkerOptions) -> Result<Arc<dyn HostWorker>> {
        let allowed = self.allowed_models(options.signal.as_ref()).await?;
        let registry = self.registry()?;
        open(&registry, None, allowed.as_deref(), options).await
    }
}

/// The host workers that are open, and the signal the next one is opened under.
///
/// A drain interrupts them all, as `HostWorkers.interrupt` does in the original: workers opened
/// before it see the old signal cancelled, and later ones get a fresh signal.
#[derive(Default)]
pub(crate) struct HostWork {
    state: std::sync::Mutex<(CancellationToken, Vec<Weak<AgentSession>>)>,
}
impl HostWork {
    pub(crate) fn interrupt(&self) {
        let (signal, sessions) = std::mem::take(&mut *self.state.lock().unwrap());
        signal.cancel();
        for session in sessions.iter().filter_map(Weak::upgrade) {
            session.request_abort();
        }
    }
    fn admit(&self, session: &Arc<AgentSession>) -> CancellationToken {
        let mut state = self.state.lock().unwrap();
        state.1.retain(|session| session.strong_count() > 0);
        state.1.push(Arc::downgrade(session));
        state.0.clone()
    }
}

pub(crate) struct SessionWorkers(Weak<Registry>, String);
impl SessionWorkers {
    pub(crate) fn new(registry: &Arc<Registry>, session_id: String) -> Self {
        Self(Arc::downgrade(registry), session_id)
    }
}
#[async_trait]
impl ServicePort for SessionWorkers {
    fn extension(self: Arc<Self>, key: &str) -> Option<ProvidedService> {
        (key == "felan.host.workers@1").then(|| ProvidedService::new(&HOST_WORKERS_SERVICE, self))
    }
    async fn call(&self, _: &str, _: Value, _: CancellationToken) -> DaemonResult<Value> {
        Err(crate::Error::new(
            "unsupported",
            "Host workers are a typed service.",
        ))
    }
}
#[async_trait]
impl WorkerLauncher for SessionWorkers {
    async fn open(&self, options: WorkerOptions) -> Result<Arc<dyn HostWorker>> {
        let registry = self
            .0
            .upgrade()
            .ok_or("Session operation is unavailable.")?;
        let entry = registry.entry(&self.1).map_err(|error| error.message)?;
        let allowed = entry
            .engine
            .scoped_models()
            .into_iter()
            .map(|m| ModelReference {
                provider: m.model.provider,
                id: m.model.id,
            })
            .collect::<Vec<_>>();
        open(
            &registry,
            Some(&self.1),
            (!allowed.is_empty()).then_some(allowed.as_slice()),
            options,
        )
        .await
    }
}

fn check(registry: &Registry, signal: Option<&CancellationToken>) -> Result<()> {
    registry.check().map_err(|error| error.message)?;
    if registry.draining.load(Ordering::Acquire)
        || signal.is_some_and(CancellationToken::is_cancelled)
    {
        return Err("Worker startup was interrupted.".into());
    }
    Ok(())
}

async fn open(
    registry: &Arc<Registry>,
    parent: Option<&str>,
    allowed: Option<&[ModelReference]>,
    options: WorkerOptions,
) -> Result<Arc<dyn HostWorker>> {
    check(registry, options.signal.as_ref())?;
    let owner = &registry.input.owner;
    let owned = |path| owner.assert_owns_path(path).map_err(|error| error.message);
    let agent = owner.target().agent_dir();
    let workspace = owned(options.runtime.cwd())?;
    if workspace != options.transcript.cwd()
        || !["memory/v1", "storage/agent", "storage/sessions"]
            .iter()
            .any(|root| workspace.starts_with(agent.join(root)))
    {
        return Err("Worker workspace is outside managed staging storage.".into());
    }
    let id = options.transcript.session_id();
    if id.is_empty() || matches!(id, "." | "..") || id.contains('\0') || registry.entry(id).is_ok()
    {
        return Err("Worker transcript must have a fresh identity.".into());
    }
    let path = owned(
        options
            .transcript
            .session_file()
            .ok_or("Worker transcript must have a fresh identity.")?,
    )?;
    let session_dir = if let Some(parent) = parent {
        let store = registry.input.store.lock().unwrap();
        let row = store.session_metadata(parent).map_err(|e| e.to_string())?;
        let root = store
            .session_metadata(
                row["root"]
                    .as_str()
                    .ok_or("Worker root session is unavailable.")?,
            )
            .map_err(|e| e.to_string())?;
        Path::new(
            root["piPath"]
                .as_str()
                .ok_or("Worker root session has no transcript path.")?,
        )
        .parent()
        .ok_or("Worker root session has no transcript directory.")?
        .into()
    } else {
        agent.join("sessions")
    };
    if !path.starts_with(session_dir) || options.transcript.is_persisted() {
        return Err("Worker transcript is outside the host session directory.".into());
    }
    if options.allowed_tools.is_empty()
        || options.allowed_tools.iter().any(|name| {
            name == "bash"
                || !matches!(name.as_str(), "read" | "ls" | "grep" | "edit" | "write")
                    && !options
                        .custom_tools
                        .iter()
                        .any(|tool| tool.tool.declaration().name == *name)
        })
    {
        return Err("Worker tools exceed the staged-artifact policy.".into());
    }
    if allowed.is_some_and(|allowed| !allowed.contains(&options.model)) {
        return Err("Worker model is outside the current scope.".into());
    }
    let models = registry.input.models.clone();
    let model = models
        .available_models(Some(&options.model.provider))
        .await?
        .into_iter()
        .find(|model| model.provider == options.model.provider && model.id == options.model.id)
        .cloned()
        .ok_or("Worker model is unavailable.")?;
    check(registry, options.signal.as_ref())?;
    let mut session = SessionOptions::new(options.runtime, options.transcript, models);
    session.model = Some(model);
    session.thinking_level = options.thinking_level;
    session.settings = options.settings;
    session.skills = Some(vec![]);
    session.custom_tools = options.custom_tools;
    session.append_system_prompt = options.append_system_prompt;
    let engine = AgentSession::create(session).await?;
    engine.apply_tools(&options.allowed_tools);
    Ok(Arc::new(Worker {
        host: registry.host_workers.admit(&engine),
        engine,
        allowed: options.allowed_tools,
        signal: options.signal.unwrap_or_default(),
        registry: Arc::downgrade(registry),
    }))
}
/// The text of the error an aborted signal without a reason throws in the original.
const ABORTED: &str = "This operation was aborted";
struct Worker {
    engine: Arc<AgentSession>,
    allowed: Vec<String>,
    signal: CancellationToken,
    host: CancellationToken,
    registry: Weak<Registry>,
}
#[async_trait]
impl HostWorker for Worker {
    async fn abort(&self) -> Result<()> {
        self.engine.abort().await;
        Ok(())
    }
    async fn bind_extensions(&self, _: Mode) -> Result<()> {
        Ok(())
    }
    fn active_tools(&self) -> Result<Vec<String>> {
        Ok(self.engine.active_tools())
    }
    fn set_active_tools(&self, names: Vec<String>) -> Result<()> {
        if names.iter().any(|name| !self.allowed.contains(name)) {
            return Err("Worker cannot widen its tool set.".into());
        }
        self.engine.apply_tools(&names);
        Ok(())
    }
    fn messages(&self) -> Result<Vec<Value>> {
        Ok(self.engine.state().context.messages)
    }
    fn thinking_level(&self) -> Result<String> {
        Ok(self.engine.state().thinking_level)
    }
    async fn prompt(&self, prompt: &str) -> Result<()> {
        let registry = self
            .registry
            .upgrade()
            .ok_or("Host maintenance is unavailable.")?;
        if self.host.is_cancelled() {
            return Err(ABORTED.into());
        }
        check(&registry, Some(&self.signal))?;
        if !self.engine.is_idle() {
            return Err("Worker is already running.".into());
        }
        let operation = self.engine.prompt(prompt);
        tokio::pin!(operation);
        let result = tokio::select! {
            biased;
            _ = self.signal.cancelled() => {
                self.engine.request_abort();
                let _ = operation.await;
                Err("Worker was interrupted.".into())
            }
            result = &mut operation => result.map(|_| ()),
        };
        // The original checks the host signal after the prompt whatever its outcome, so an
        // interrupted worker reports the abort and not the aborted turn.
        if self.host.is_cancelled() {
            return Err(ABORTED.into());
        }
        result
    }
    fn subscribe(&self, listener: Arc<dyn Fn(&Value) + Send + Sync>) -> Result<Release> {
        let id = self.engine.subscribe(listener);
        let engine = Arc::downgrade(&self.engine);
        Ok(Box::new(move || {
            if let Some(engine) = engine.upgrade() {
                engine.unsubscribe(id);
            }
        }))
    }
    async fn dispose(&self) -> Result<()> {
        self.engine.request_close();
        self.engine
            .shutdown(felan_extension::hooks::ShutdownReason::Quit, None)
            .await;
        Ok(())
    }
}
