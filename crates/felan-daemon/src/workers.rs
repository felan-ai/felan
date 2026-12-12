use crate::{
    Result as DaemonResult,
    process_runtime::ProcessRuntime,
    projection::{LiveProjection, SessionView, ViewReader},
    provider::ServicePort,
    registry::{Entry, Extensions, Registry},
    server::SessionServer,
    session_services::OpeningActions,
};
use async_trait::async_trait;
use felan_engine::{AgentSession, SessionHandle, SessionOptions};
use felan_extension::{
    Extension, Init, Mode, Result,
    automation::Release,
    providers::{ModelRuntime, SessionModels},
    services::*,
    session::SessionAccess,
};
use felan_models::{
    AssistantMessageEventStream, CancellationToken, Context, Model, ModelReference, RequestAuth,
    StreamFn, StreamOptions,
};
use felan_runtime::AgentRuntime;
use felan_session::{SessionEntry, Transcript};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak, atomic::Ordering},
};

use tokio::sync::{mpsc, oneshot};

const WORKER_HOOKS: &str = "<worker-hooks>";

type WorkerFactory = dyn Fn(&Arc<dyn AgentRuntime>) -> Box<dyn Extension> + Send + Sync;

impl SessionServer {
    pub fn new_with_worker_extension(
        extensions: Extensions,
        worker: impl Fn(&Arc<dyn AgentRuntime>) -> Box<dyn Extension> + Send + Sync + 'static,
    ) -> Self {
        let worker: Arc<WorkerFactory> = Arc::new(worker);
        Self::new(Arc::new(move |package| {
            if package == WORKER_HOOKS {
                Some(Box::new(WorkerHooks(worker.clone())))
            } else {
                extensions(package)
            }
        }))
    }
}

struct WorkerHooks(Arc<WorkerFactory>);

#[async_trait]
impl Extension for WorkerHooks {
    fn name(&self) -> &str {
        WORKER_HOOKS
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        (self.0)(&init.api.runtime).register(init).await
    }
}

struct WorkerModels {
    available: Vec<Model>,
    parent: Arc<SessionModels>,
}

impl StreamFn for WorkerModels {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        self.parent.stream(model, context, options)
    }
}

#[async_trait]
impl ModelRuntime for WorkerModels {
    fn models(&self) -> Box<dyn Iterator<Item = &Model> + '_> {
        Box::new(self.available.iter())
    }

    fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        self.models()
            .find(|model| model.provider == provider && model.id == id)
    }

    async fn available_models(&self, provider: Option<&str>) -> Result<Vec<&Model>> {
        Ok(self
            .models()
            .filter(|model| provider.is_none_or(|id| id == model.provider))
            .collect())
    }

    async fn resolve_auth(&self, model: &Model, options: &StreamOptions) -> Result<RequestAuth> {
        self.parent.get_api_key_and_headers(model, options).await
    }
}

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
            models: felan_extension::Runner::default().model_registry(registry.host_models()),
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
        if let Some(main) = registry
            .session_threads
            .as_ref()
            .and_then(|threads| threads.remote_main())
        {
            return main
                .spawn(async move { open(&registry, None, allowed.as_deref(), options).await })
                .await
                .map_err(|error| error.to_string())?;
        }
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
    fn owns(&self, id: &str) -> bool {
        self.state
            .lock()
            .unwrap()
            .1
            .iter()
            .filter_map(Weak::upgrade)
            .any(|engine| engine.read_transcript(|transcript| transcript.session_id() == id))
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
        let owner = registry
            .session_owner(&self.1)
            .map_err(|error| error.message)?;
        match owner {
            Some(owner) if owner.is_remote() => {
                let runtime = owner.runtime();
                let parent = self.1.clone();
                runtime
                    .spawn(async move {
                        let _owner = owner;
                        open_session_worker(&registry, &parent, options).await
                    })
                    .await
                    .map_err(|error| error.to_string())?
            }
            _owner => open_session_worker(&registry, &self.1, options).await,
        }
    }
}

async fn open_session_worker(
    registry: &Arc<Registry>,
    parent: &str,
    options: WorkerOptions,
) -> Result<Arc<dyn HostWorker>> {
    let entry = registry.entry(parent).map_err(|error| error.message)?;
    check_parent(registry, parent, &entry)?;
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
        registry,
        Some((parent, &entry)),
        (!allowed.is_empty()).then_some(allowed.as_slice()),
        options,
    )
    .await
}

fn check(registry: &Registry, signal: Option<&CancellationToken>) -> Result<()> {
    registry.check().map_err(|error| error.message)?;
    if registry.draining.load(Ordering::Acquire)
        || registry.stopping.load(Ordering::Acquire)
        || signal.is_some_and(CancellationToken::is_cancelled)
    {
        return Err("Worker startup was interrupted.".into());
    }
    Ok(())
}

fn check_parent(registry: &Registry, parent: &str, expected: &Entry) -> Result<()> {
    let entry = registry.entry(parent).map_err(|error| error.message)?;
    if !std::ptr::eq(entry.as_ref(), expected) || entry.closing.load(Ordering::Acquire) {
        return Err("Session is closing.".into());
    }
    let root = registry
        .entry(entry.process_runtime.root_session())
        .map_err(|error| error.message)?;
    if root.closing.load(Ordering::Acquire) {
        return Err("Session is closing.".into());
    }
    Ok(())
}

fn assert_fresh(registry: &Registry, id: &str) -> Result<()> {
    if id.is_empty()
        || matches!(id, "." | "..")
        || id.contains('\0')
        || registry.host_workers.owns(id)
        || registry
            .input
            .store
            .lock()
            .unwrap()
            .find_session_metadata(id)
            .map_err(|error| error.to_string())?
            .is_some()
    {
        return Err("Worker transcript must have a fresh identity.".into());
    }
    Ok(())
}

async fn open(
    registry: &Arc<Registry>,
    parent: Option<(&str, &Entry)>,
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
    let id = options.transcript.session_id().to_owned();
    assert_fresh(registry, &id)?;
    let path = owned(
        options
            .transcript
            .session_file()
            .ok_or("Worker transcript must have a fresh identity.")?,
    )?;
    let session_dir = if let Some((parent, entry)) = parent {
        check_parent(registry, parent, entry)?;
        let root = registry
            .input
            .store
            .lock()
            .unwrap()
            .session_metadata(entry.process_runtime.root_session())
            .map_err(|error| error.to_string())?;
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
    if path == session_dir || !path.starts_with(session_dir) || options.transcript.is_persisted() {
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
    let models: Arc<dyn ModelRuntime> = if let Some((_, entry)) = parent {
        let parent = entry.model_registry.clone();
        Arc::new(WorkerModels {
            available: parent
                .get_available_for(Some(&options.model.provider))
                .await?,
            parent,
        })
    } else {
        registry.host_models()
    };
    let model = models
        .available_models(Some(&options.model.provider))
        .await?
        .into_iter()
        .find(|model| model.provider == options.model.provider && model.id == options.model.id)
        .cloned()
        .ok_or("Worker model is unavailable.")?;
    check(registry, options.signal.as_ref())?;
    let process_runtime = parent.map(|(_, entry)| {
        ProcessRuntime::new(
            registry,
            &id,
            entry.process_runtime.root_session(),
            options.runtime.clone(),
        )
    });
    let runtime = process_runtime
        .as_ref()
        .map_or_else(|| options.runtime.clone(), |runtime| runtime.clone());
    let mut session = SessionOptions::new(runtime, options.transcript, models);

    session.model = Some(model);
    session.thinking_level = options.thinking_level;
    session.settings = options.settings;
    session.skills = Some(vec![]);
    session.custom_tools = options.custom_tools;
    session.append_system_prompt = options.append_system_prompt;
    if let Some(hooks) = (registry.extensions)(WORKER_HOOKS) {
        // Provider hooks look up the registration by the runtime used to discover its models.
        let runtime = parent.map_or_else(
            || session.runtime.clone(),
            |(_, entry)| entry.process_runtime.clone(),
        );
        let mut binding = session.actions.binding(runtime);
        binding.agent_dir = agent.to_string_lossy().into_owned();
        session.runner.load(hooks.as_ref(), &[], binding).await?;
    }
    let actions = session.actions.clone();
    let engine = AgentSession::compose(session).await?;
    let signal = options.signal.unwrap_or_default();
    let (host, registration) = {
        let _opening = registry.opening.lock().await;
        check(registry, Some(&signal))?;
        assert_fresh(registry, &id)?;
        if let (Some((parent, entry)), Some(runtime)) = (parent, process_runtime) {
            check_parent(registry, parent, entry)?;
            let worker = WorkerRegistration {
                id,
                parent: parent.into(),
            };
            let args = WorkerEntry {
                path,
                runtime: options.runtime,
                process_runtime: runtime,
                actions: actions.clone(),
                allowed: &options.allowed_tools,
                engine: engine.clone(),
                parent: entry,
            };
            install(registry, &worker, args).map_err(|error| error.message)?;
            (CancellationToken::new(), Some(worker))
        } else {
            (registry.host_workers.admit(&engine), None)
        }
    };
    engine.activate().await;
    engine.apply_tools(&options.allowed_tools);
    if let Some(worker) = &registration {
        if signal.is_cancelled() {
            registry
                .close_registered_worker(&worker.id)
                .await
                .map_err(|error| error.message)?;
            return Err(ABORTED.into());
        }
        let active = engine.active_tools();
        if active.len() != options.allowed_tools.len()
            || options
                .allowed_tools
                .iter()
                .any(|name| !active.contains(name))
        {
            registry
                .close_registered_worker(&worker.id)
                .await
                .map_err(|error| error.message)?;
            return Err("Worker tool restrictions could not be installed.".into());
        }
    }
    Ok(Arc::new(Worker {
        host,
        registration,
        engine,
        actions,
        allowed: options.allowed_tools,
        signal,
        registry: Arc::downgrade(registry),
        thread: registry.session_threads.as_ref().map(|_| {
            (
                std::thread::current().id(),
                tokio::runtime::Handle::current(),
            )
        }),
    }))
}

#[derive(Clone)]
struct WorkerRegistration {
    id: String,
    parent: String,
}

struct WorkerEntry<'a> {
    path: PathBuf,
    runtime: Arc<dyn AgentRuntime>,
    process_runtime: Arc<ProcessRuntime>,
    actions: felan_engine::SessionHandle,
    allowed: &'a [String],
    engine: Arc<AgentSession>,
    parent: &'a Entry,
}

fn install(
    registry: &Arc<Registry>,
    worker: &WorkerRegistration,
    args: WorkerEntry<'_>,
) -> DaemonResult<()> {
    let WorkerEntry {
        path,
        runtime,
        process_runtime,
        actions,
        allowed,
        engine,
        parent,
    } = args;
    let id = &worker.id;
    let root = process_runtime.root_session();
    let cwd = engine.read_transcript(|transcript| {
        transcript
            .header()
            .and_then(|header| header["cwd"].as_str())
            .map(PathBuf::from)
            .unwrap_or_else(|| transcript.cwd().to_owned())
    });
    let owner = &registry.input.owner;
    let cwd = owner.target().canonical_cwd(&cwd)?;
    if owner.assert_owns_path(&path)? != path {
        return Err(crate::Error::new(
            "forbidden",
            "Worker transcript changed its canonical destination.",
        ));
    }
    if !path.try_exists()? {
        use std::os::unix::fs::OpenOptionsExt;
        let guard = felan_store::guard_owned_paths(owner, &[&path])?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(&path)?;
        engine.read_transcript(|transcript| transcript.write_to(&file))?;
        file.sync_all()?;
        felan_store::sync_owned_directory(
            owner,
            path.parent().ok_or_else(|| {
                crate::Error::new("invalid_request", "Worker transcript has no directory.")
            })?,
        )?;
        guard()?;
    }
    let catalog_models =
        Arc::new(tokio::sync::watch::channel(parent.catalog_models.borrow().clone()).0);
    let models = catalog_models.clone();
    let reader: ViewReader = Arc::new(move |engine| {
        let catalog = crate::session_lifecycle::catalog(
            engine,
            &[],
            &models.borrow(),
            &Default::default(),
            true,
        )?;
        Ok(SessionView::from_engine(engine, Arc::new(catalog)))
    });
    let view = reader(&engine)?;
    {
        let _policy = registry.policy_lane.lock().unwrap();
        let mut store = registry.input.store.lock().unwrap();
        let current = store.session_metadata(root)?;
        let mut profile = json!({"allowedTools":allowed});
        if let Some(paths) = current["profile"]["extensionPaths"]
            .as_array()
            .filter(|paths| !paths.is_empty())
        {
            profile["extensionPaths"] = json!(paths);
        }
        store.create_session(json!({
            "id":id,"root":root,"parent":worker.parent,"cwd":cwd,"piPath":path,"title":view.title,
            "state":"open","residency":"warm","run":{"state":"idle"},"policy":current["policy"],
            "branch":view.leaf.as_deref().unwrap_or(id),
            "observedTip":view.entries.last().map_or_else(||json!(id),|row|row["id"].clone()),
            "model":view.model,"thinking":view.thinking,"profile":profile
        }))?;
    }
    let (projection, frames) =
        LiveProjection::bind(id, engine.clone(), registry.input.store.clone(), reader)?;
    let slot = Arc::new(OnceLock::new());
    let port = Arc::new(crate::broker::SessionUi {
        entry: slot.clone(),
        registry: Arc::downgrade(registry),
        session: id.clone(),
    });
    let (barrier, mut sync) = mpsc::channel::<oneshot::Sender<()>>(8);
    let frames = Arc::new(Mutex::new(frames));
    let entry = Arc::new(Entry {
        last_detached: crate::lifecycle::now().into(),
        continuation_lane: Default::default(),
        title_lane: Default::default(),
        ui: crate::ui_vocabulary::UiVocabulary::new(port.clone()),
        services: Default::default(),
        context_ui: Arc::new(crate::context_ui::DaemonUi::new(port, slot.clone())),
        engine,
        execution_limits: parent.execution_limits,
        dynamic_savings: None,
        actions: Arc::new(OpeningActions {
            handle: actions,
            registering: false.into(),
        }),
        process_runtime,
        runtime,
        shells: tokio::sync::watch::channel(Default::default()).0,
        projection,
        model_registry: parent.model_registry.clone(),
        catalog_models,
        llama: None,
        scope: None,
        worker: Some(Default::default()),
        run_done: tokio::sync::watch::channel(true).0,
        held: false.into(),
        cancelling: false.into(),
        closing: false.into(),
        busy: Default::default(),
        attachments: Default::default(),
        history_listeners: registry.history_listeners.clone(),
        frames: frames.clone(),
        barrier,
        remote: registry.remote.get().cloned(),
    });
    let weak = Arc::downgrade(&entry);
    let _ = slot.set(weak.clone());
    let native = entry.attachments.native_flag();
    let live = weak.clone();
    let session = id.clone();
    entry.engine.subscribe_events(Arc::new(move |event| {
        if !native.load(Ordering::Acquire) {
            return;
        }
        let Some(entry) = live.upgrade() else { return };
        let _ = entry.publish_queued();
        let data = crate::server::native::event(event);
        entry.attachments.retain(|(out, seq)| {
            let Some(n) = seq else { return true };
            let sent = data.as_ref().is_ok_and(|data| {
                out.send(&crate::server::native::frame(&session, *n, data))
                    .is_ok()
            });
            *n += 1;
            if !sent {
                out.closed.cancel();
            }
            sent
        });
    }));
    let registry_weak = Arc::downgrade(registry);
    tokio::spawn(async move {
        loop {
            tokio::select! { biased;
                frame = std::future::poll_fn(|cx| frames.lock().unwrap().poll_recv(cx)) => match (weak.upgrade(), frame) {
                    (Some(entry), Some(Ok(frame))) => entry.publish(frame),
                    (_, Some(Err(_))) => {
                        if let Some(registry) = registry_weak.upgrade() {
                            registry.fenced.store(true, Ordering::Release);
                        }
                        break;
                    }
                    _ => break,
                },
                ack = sync.recv() => match ack { Some(ack) => { let _ = ack.send(()); }, None => break },
            }
        }
    });
    registry.install_entry(id.clone(), entry)?;
    if let Some(remote) = registry.remote.get() {
        remote.resident(id.clone());
    }
    Ok(())
}

/// The text of the error an aborted signal without a reason throws in the original.
const ABORTED: &str = "This operation was aborted";
#[derive(Clone)]
struct Worker {
    engine: Arc<AgentSession>,
    actions: SessionHandle,
    allowed: Vec<String>,
    signal: CancellationToken,
    host: CancellationToken,
    registry: Weak<Registry>,
    registration: Option<WorkerRegistration>,
    thread: Option<(std::thread::ThreadId, tokio::runtime::Handle)>,
}
#[async_trait]
impl HostWorker for Worker {
    async fn abort(&self) -> Result<()> {
        if let Some(thread) = self.remote_thread() {
            let engine = self.engine.clone();
            thread
                .spawn(async move { engine.abort().await })
                .await
                .map_err(|error| error.to_string())?;
        } else {
            self.engine.abort().await;
        }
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
    fn transcript_entries(&self) -> Result<Arc<Vec<Arc<SessionEntry>>>> {
        Ok(self.engine.read_transcript(Transcript::shared_entries))
    }
    fn append_custom_entry(&self, custom_type: &str, data: Option<Value>) -> Result<()> {
        self.actions.append_entry(custom_type, data)
    }
    fn thinking_level(&self) -> Result<String> {
        Ok(self.engine.state().thinking_level)
    }
    async fn prompt(&self, prompt: &str) -> Result<()> {
        if let Some(thread) = self.remote_thread() {
            let worker = self.clone();
            let prompt = prompt.to_owned();
            return thread
                .spawn(async move { worker.prompt_here(&prompt).await })
                .await
                .map_err(|error| error.to_string())?;
        }
        self.prompt_here(prompt).await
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
        if let Some(thread) = self.remote_thread() {
            let worker = self.clone();
            return thread
                .spawn(async move { worker.dispose_here().await })
                .await
                .map_err(|error| error.to_string())?;
        }
        self.dispose_here().await
    }
}

impl Worker {
    fn remote_thread(&self) -> Option<&tokio::runtime::Handle> {
        let (thread, runtime) = self.thread.as_ref()?;
        (*thread != std::thread::current().id()).then_some(runtime)
    }

    async fn prompt_here(&self, prompt: &str) -> Result<()> {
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
        if let Some(worker) = &self.registration {
            let parent = registry
                .entry(&worker.parent)
                .map_err(|error| error.message)?;
            check_parent(&registry, &worker.parent, &parent)?;
            let entry = registry.entry(&worker.id).map_err(|error| error.message)?;
            if entry.closing.load(Ordering::Acquire) {
                return Err("Session is closing.".into());
            }
            entry
                .projection
                .with_state(|p, _, _| {
                    p.set_origin(json!({"kind":"automation","source":"worker"}));
                    Ok(())
                })
                .map_err(|error| error.message)?;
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
    async fn dispose_here(&self) -> Result<()> {
        if let Some(worker) = &self.registration {
            return self
                .registry
                .upgrade()
                .ok_or("Session operation is unavailable.")?
                .close_registered_worker(&worker.id)
                .await
                .map_err(|error| error.message);
        }
        self.engine.request_close();
        self.engine
            .shutdown(felan_extension::hooks::ShutdownReason::Quit, None)
            .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use felan_extension::hooks::{SessionShutdown, SessionStart};
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use std::sync::atomic::AtomicUsize;

    struct ObserveHooks(Arc<AtomicUsize>);

    #[async_trait]
    impl Extension for ObserveHooks {
        fn name(&self) -> &str {
            "observe-worker-hooks"
        }

        async fn register(&self, init: &mut Init<'_>) -> Result<()> {
            let calls = self.0.clone();
            init.api.registration.on::<SessionStart>(move |_, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                Box::pin(async { Ok(None) })
            })?;
            let calls = self.0.clone();
            init.api.registration.on::<SessionShutdown>(move |_, _| {
                let calls = calls.clone();
                Box::pin(async move {
                    tokio::task::yield_now().await;
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(None)
                })
            })?;
            Ok(())
        }
    }

    #[tokio::test]
    async fn worker_hooks_receive_the_activation_runtime_and_finish_before_dispose_returns() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let runtime: Arc<dyn AgentRuntime> = Arc::new(
            HostAgentRuntime::new(
                root,
                HostAgentRuntimeOptions::new(root.join("session"), root.join("agent")),
            )
            .unwrap(),
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let hooks = WorkerHooks(Arc::new({
            let calls = calls.clone();
            let runtime = runtime.clone();
            move |actual| {
                assert!(Arc::ptr_eq(actual, &runtime));
                Box::new(ObserveHooks(calls.clone()))
            }
        }));
        let mut options = SessionOptions::new(
            runtime.clone(),
            felan_session::Transcript::in_memory(root).unwrap(),
            Arc::new(felan_models::ModelRegistry::load(root)),
        );
        let binding = options.actions.binding(runtime);
        options.runner.load(&hooks, &[], binding).await.unwrap();
        let actions = options.actions.clone();
        let worker = Worker {
            engine: AgentSession::create(options).await.unwrap(),
            actions,
            allowed: Vec::new(),
            host: Default::default(),
            signal: Default::default(),
            registry: Weak::new(),
            registration: None,
            thread: None,
        };
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        worker.dispose().await.unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
}
