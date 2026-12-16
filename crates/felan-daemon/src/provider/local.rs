mod extension_services;
mod lifetime;
pub(crate) mod llama;
mod models;
mod setup;
mod subscriptions;
use super::*;
use crate::host_config::{MANAGER_PACKAGE, MANAGER_VERSION};
use felan_extension::{config::ConfigDefinition, providers::ModelProvider};
use felan_runtime::{Host, HostAgentRuntime, HostAgentRuntimeOptions, PathAccess};
pub use setup::{DependencyTiming, SetupDependencies, SetupDependency};
use std::{
    fs, io,
    path::Component,
    sync::{LazyLock, Mutex},
};

static MANIFEST: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(include_str!("local_manifest.json")).unwrap());
static CONFIGS: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(include_str!("extension_config.json")).unwrap());
pub const M1_EXTENSIONS: [&str; 3] = [
    "@felan-ai/ext-ask-user",
    "@felan-ai/ext-tasks",
    "@felan-ai/ext-background-bash",
];
#[derive(Clone)]
struct LocalFactory {
    spec: String,
    extensions: Arc<IndexSet<String>>,
    setup: LocalSetupOptions,
    host_ports: IndexMap<String, Arc<dyn ServicePort>>,
    configs: Arc<IndexMap<String, ConfigDefinition>>,
}
pub type LocalNativeModelProviderFactory =
    dyn Fn(Arc<dyn AgentRuntime>) -> Arc<dyn ModelProvider> + Send + Sync;

#[derive(Clone)]
pub struct LocalNativeModelProvider {
    pub setting: &'static str,
    pub name: &'static str,
    pub api_key_name: &'static str,
    pub api_key_env: &'static str,
    pub create: Arc<LocalNativeModelProviderFactory>,
}

#[derive(Clone, Default)]
pub struct LocalSetupOptions {
    pub dependencies: Option<Arc<dyn SetupDependencies>>,
    pub http: Option<Arc<crate::network::HttpSettings>>,
    pub native_model_provider: Option<LocalNativeModelProvider>,
    pub oauth_runtime: Option<Arc<dyn felan_auth::OAuthRuntime>>,
    pub llama_http: Option<fn() -> Result<reqwest::Client>>,
    pub secrets: Option<Arc<SecretBackend>>,
}
pub fn local_installation(
    extensions: impl IntoIterator<Item = String>,
    host_ports: IndexMap<String, Arc<dyn ServicePort>>,
) -> Result<(HostManager, Factories)> {
    local_installation_with_setup(extensions, host_ports, Default::default())
}
pub fn local_installation_with_dependencies(
    extensions: impl IntoIterator<Item = String>,
    host_ports: IndexMap<String, Arc<dyn ServicePort>>,
    dependencies: Arc<dyn SetupDependencies>,
) -> Result<(HostManager, Factories)> {
    local_installation_with_setup(
        extensions,
        host_ports,
        LocalSetupOptions {
            dependencies: Some(dependencies),
            ..Default::default()
        },
    )
}
pub fn local_installation_with_setup(
    extensions: impl IntoIterator<Item = String>,
    host_ports: IndexMap<String, Arc<dyn ServicePort>>,
    setup: LocalSetupOptions,
) -> Result<(HostManager, Factories)> {
    local_installation_with_builtin_configs(extensions, host_ports, setup, IndexMap::new())
}
pub fn local_installation_with_builtin_configs(
    extensions: impl IntoIterator<Item = String>,
    host_ports: IndexMap<String, Arc<dyn ServicePort>>,
    setup: LocalSetupOptions,
    configs: IndexMap<String, ConfigDefinition>,
) -> Result<(HostManager, Factories)> {
    let mut exports = IndexMap::new();
    let mut factories = Factories::new();
    let extensions = Arc::new(extensions.into_iter().collect());
    // A schema recorded from the TypeScript package wins. A crate's own definition serves a
    // package the recorded table does not have.
    let configs = Arc::new(
        configs
            .into_iter()
            .filter(|(package, _)| CONFIGS.get(package).is_none())
            .collect::<IndexMap<_, _>>(),
    );
    for spec in MANIFEST.as_object().unwrap().keys() {
        exports.insert(spec.clone(), format!("felan-daemon/local/v1/{spec}"));
        factories.insert(
            spec.clone(),
            Arc::new(LocalFactory {
                spec: spec.clone(),
                extensions: Arc::clone(&extensions),
                setup: setup.clone(),
                host_ports: host_ports.clone(),
                configs: configs.clone(),
            }),
        );
    }
    Ok((
        HostManager {
            package: MANAGER_PACKAGE.into(),
            version: MANAGER_VERSION.into(),
            default_config: Some(include_str!("host.json")),
            reported_config_digest: Default::default(),
            exports,
            reported_digest: Default::default(),
        },
        factories,
    ))
}
struct LocalRuntime;
impl RuntimeProvider for LocalRuntime {
    fn create_runtime(&self, r: RuntimeRequest) -> Result<Arc<dyn AgentRuntime>> {
        self.create_session_runtime(r, None)
    }
    fn accepts_local_classifier(&self) -> bool {
        true
    }
    fn create_session_runtime(
        &self,
        r: RuntimeRequest,
        classifier: Option<Arc<dyn Classifier>>,
    ) -> Result<Arc<dyn AgentRuntime>> {
        let mut o = HostAgentRuntimeOptions::new(r.session_storage, r.agent_storage);
        o.agent_dir = Some(r.agent_dir);
        o.path_access = PathAccess::Host;
        o.classifier = classifier;
        o.host = Some(Host {
            name: "Felan".into(),
            version: MANAGER_VERSION.into(),
        });
        #[cfg(unix)]
        {
            Ok(Arc::new(
                HostAgentRuntime::new(r.cwd, o).map_err(|e| fail(e.to_string()))?,
            ))
        }
        #[cfg(not(unix))]
        {
            let _ = o;
            Err(fail("Local runtime is unavailable."))
        }
    }
}
struct LocalSessionRuntime {
    setup: LocalSetupOptions,
    models: std::sync::OnceLock<models::LocalModels>,
    adapters: models::Adapters,
    host_ports: IndexMap<String, Arc<dyn ServicePort>>,
    initialized: std::sync::OnceLock<PathBuf>,
    environments: Mutex<Vec<std::sync::Weak<SessionEnvironment>>>,
    runtime: Arc<dyn RuntimeProvider>,
    extensions: Arc<IndexSet<String>>,
    configs: Arc<IndexMap<String, ConfigDefinition>>,
    exempt: Vec<String>,
}
fn canonical(p: &Path) -> Result<PathBuf> {
    match p.canonicalize() {
        Ok(p) => Ok(p),
        Err(e) if e.kind() == io::ErrorKind::NotFound => match (p.parent(), p.file_name()) {
            (Some(base), Some(leaf)) => Ok(canonical(base)?.join(leaf)),
            _ => Err(e.into()),
        },
        Err(e) => Err(e.into()),
    }
}
pub(crate) fn session_directory_path(path: PathBuf, cwd: &Path, home: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let path = if text == "~" {
        home.to_owned()
    } else if text.starts_with("~/") || text.starts_with("~\\") {
        home.join(&text[2..])
    } else {
        cwd.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            normalized.pop();
        } else {
            normalized.push(component);
        }
    }
    normalized
}

fn absolute(p: &Path) -> Result<()> {
    if !p.is_absolute()
        || p.as_os_str().as_encoded_bytes().len() > 4096
        || p.as_os_str().as_encoded_bytes().contains(&0)
    {
        return Err(fail(
            "Profile paths must be absolute, at most 4096 bytes and contain no NUL",
        ));
    }
    Ok(())
}
fn settings(agent: &Path) -> Value {
    crate::network::read_settings(agent)
}
pub(crate) fn mkdir_private(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}
impl LocalSessionRuntime {
    fn load_models(
        &self,
        agent_dir: &Path,
        host: bool,
        llama: bool,
    ) -> Result<models::LocalModels> {
        self.initialize(agent_dir)?;
        let cwd = std::env::current_dir()?;
        let runtime = self.runtime.create_runtime(RuntimeRequest {
            cwd,
            agent_dir: agent_dir.into(),
            session_storage: agent_dir.join("storage/setup"),
            agent_storage: agent_dir.join("storage/agent"),
        })?;
        let provider = if host {
            self.setup
                .native_model_provider
                .as_ref()
                .filter(|p| settings(agent_dir)["builtinExtensions"][p.setting] != false)
        } else {
            None
        };
        let mut adapters = self.adapters.clone();
        if llama {
            adapters = adapters.with_private_catalog();
        }
        models::LocalModels::load(agent_dir, runtime, provider, adapters)
    }
    fn initialize(&self, dir: &Path) -> Result<()> {
        if self.initialized.get_or_init(|| dir.to_owned()) != dir {
            return Err(fail(
                "The process agent directory is fixed; restart to change it",
            ));
        }
        Ok(())
    }
    fn check_environment(&self, env: &Arc<SessionEnvironment>) -> Result<()> {
        let weak = Arc::downgrade(env);
        if !self
            .environments
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.ptr_eq(&weak))
        {
            return Err(fail(
                "Session environment was not resolved by this runtime.",
            ));
        }
        Ok(())
    }
}
#[async_trait]
impl SessionRuntimeProvider for LocalSessionRuntime {
    fn create_host_services(&self, input: HostServicesRequest) -> Result<HostServices> {
        input.owner.assert_current()?;
        let request = Arc::new(input);
        let configuration = self
            .host_ports
            .get("configuration")
            .cloned()
            .unwrap_or_else(|| {
                Arc::new(configuration::HostConfiguration {
                    input: request.clone(),
                    configs: self.configs.clone(),
                })
            });
        let setup = self.host_ports.get("setup").cloned().or_else(|| {
            let models = self.models.get()?.clone();
            Some(Arc::new(setup::Setup::new(
                request.clone(),
                models,
                self.setup.clone(),
            )))
        });
        let subscriptions = self.host_ports.get("subscriptions").cloned().or_else(|| {
            let models = self.models.get()?.clone();
            Some(Arc::new(subscriptions::HostSubscriptions::new(
                Arc::new(models),
                Arc::new(felan_auth::HttpRuntime::new().ok()?),
                Default::default(),
                Default::default(),
            )))
        });
        let auth = Arc::new(
            self.models
                .get()
                .cloned()
                .map(Ok)
                .unwrap_or_else(|| self.load_models(&request.agent_dir, true, false))?,
        );
        let voice = Some(Arc::new(crate::host_voice::LocalHostVoice::new(
            request.models.clone(),
            auth,
        )) as Arc<dyn crate::host_voice::HostVoice>);
        Ok(HostServices {
            request,
            configuration,
            setup,
            subscriptions,
            voice,
            prepare_root: self.host_ports.get("prepareRoot").cloned(),
        })
    }

    fn create_model_runtime(&self, agent_dir: &Path) -> Result<Arc<dyn ModelRuntime>> {
        Ok(Arc::new(self.load_models(agent_dir, false, false)?))
    }

    fn create_host_model_runtime(&self, agent_dir: &Path) -> Result<Arc<dyn ModelRuntime>> {
        let models = self.load_models(agent_dir, true, false)?;
        let _ = self.models.set(models.clone());
        Ok(Arc::new(models))
    }
    fn resolve_environment(&self, r: EnvironmentRequest) -> Result<Arc<SessionEnvironment>> {
        absolute(&r.cwd)?;
        absolute(&r.agent_dir)?;
        if let Some(p) = &r.session_dir {
            absolute(p)?;
        }
        self.initialize(&r.agent_dir)?;
        let cwd = r.cwd.canonicalize()?;
        if !cwd.is_dir() {
            return Err(fail("Session cwd must be a directory"));
        }
        let agent_dir = canonical(&r.agent_dir)?;
        let mut diagnostics = Vec::new();
        let configured = r.session_dir.or_else(|| {
            let settings = settings(&agent_dir);
            let value = settings.get("sessionDir")?;
            if let Some(s) = value.as_str().filter(|s|!s.is_empty() && !s.contains('\0')) { return Some(PathBuf::from(s)); }
            diagnostics.push(json!({"type":"warning", "message":"Invalid configured session directory; using the default."}));
            None
        });
        let dir = configured.unwrap_or_else(|| agent_dir.join("sessions"));
        let session_dir = canonical(&session_directory_path(dir, &cwd, &r.home_dir))?;
        let session_storage_base = canonical(&agent_dir.join("storage/sessions"))?;
        let agent_storage_root = canonical(&agent_dir.join("storage/agent"))?;
        let memory = canonical(&agent_dir.join("memory/v1"))?;
        let writable_roots = IndexSet::from([
            session_dir.clone(),
            session_storage_base.clone(),
            agent_storage_root.clone(),
            canonical(&agent_dir.join("executions"))?,
            memory.clone(),
        ])
        .into_iter()
        .collect();
        let worker_roots = vec![
            memory,
            agent_storage_root.clone(),
            session_storage_base.clone(),
        ];
        let environment = Arc::new(SessionEnvironment {
            home_dir: r.home_dir,
            cwd,
            agent_dir,
            session_dir,
            session_storage_base,
            agent_storage_root,
            writable_roots,
            worker_roots,
            diagnostics,
        });
        let mut envs = self.environments.lock().unwrap();
        envs.retain(|e| e.strong_count() != 0);
        envs.push(Arc::downgrade(&environment));
        Ok(environment)
    }
    fn configuration(&self, packages: &[String]) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        for p in packages {
            if !self.extensions.contains(p) {
                return Err(Error::new(
                    "ERR_MODULE_NOT_FOUND",
                    format!("Extension {p} is not compiled into this host."),
                ));
            }
            if let Some(def) = self.configs.get(p) {
                out.push(configuration::schema(def));
            } else if let Some(v) = CONFIGS.get(p) {
                out.push(v.clone());
            }
        }
        Ok(out)
    }
    fn validate_configuration(
        &self,
        env: &Arc<SessionEnvironment>,
        allow: &[String],
        overrides: &[Value],
    ) -> Result<()> {
        self.check_environment(env)?;
        let settings = settings(&env.agent_dir);
        let packages = configuration::packages(allow.to_vec(), &settings)?;
        configuration::resolve(
            &self.configuration(&packages)?,
            &self.configs,
            &settings,
            overrides,
        )?;
        Ok(())
    }
    async fn prepare(&self, r: SessionCompositionRequest) -> Result<SessionComposition> {
        let env = r.environment;
        self.check_environment(&env)?;
        let settings = settings(&env.agent_dir);
        let packages = configuration::packages(r.packages, &settings)?;
        let config = configuration::resolve(
            &self.configuration(&packages)?,
            &self.configs,
            &settings,
            &r.overrides,
        )?;
        let mut diagnostics = env.diagnostics.clone();
        diagnostics.extend(config.warnings);
        if let Some(http) = &self.setup.http {
            diagnostics.extend(
                http.check(&settings)?
                    .into_iter()
                    .map(|message| json!({"type":"warning", "message":message})),
            );
        }
        let dynamic_thinking = if r.thinking_level.is_some() {
            false
        } else if let Some(v) = settings.get("felanThinking") {
            if !v.is_object() {
                return Err(fail("felanThinking must be an object"));
            }
            match v.get("dynamic") {
                Some(d) => d
                    .as_bool()
                    .ok_or_else(|| fail("felanThinking.dynamic must be a boolean"))?,
                None => true,
            }
        } else {
            true
        };
        let append_system_prompt = match fs::read_to_string(env.agent_dir.join("APPEND_SYSTEM.md"))
        {
            Ok(s) => Some(s.trim().to_string())
                .filter(|s| !s.is_empty())
                .into_iter()
                .collect(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let skill_paths = IndexSet::from([
            env.cwd.join(".agents/skills"),
            env.home_dir.join(".agents/skills"),
        ])
        .into_iter()
        .filter(|p| p.exists())
        .collect();
        if matches!(r.root_id.as_str(), "" | "." | "..") {
            return Err(fail("Invalid root session ID."));
        }
        let segment = r
            .root_id
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect::<String>();
        let storage = env.session_storage_base.join(segment);
        mkdir_private(&storage)?;
        mkdir_private(&env.agent_storage_root)?;
        let llama_enabled = r.parent_id.is_none() && settings["piExtensions"]["llamaCpp"] == true;
        let mut models = self.load_models(&env.agent_dir, false, llama_enabled)?;
        models.set_websocket_timeout(&settings)?;
        let llama = if llama_enabled {
            models.enable_llama(&env.agent_dir)?;
            Some(llama::Router::new(
                env.agent_dir.clone(),
                env.home_dir.clone(),
                self.setup.llama_http,
                models.clone(),
            ))
        } else {
            None
        };
        let models = Arc::new(models);
        let classifier = if self.runtime.accepts_local_classifier() {
            let configured = models::classifier_setting(&settings)?;
            let (classifier, warnings) = models.classifier(&configured).await;
            diagnostics.extend(
                warnings
                    .into_iter()
                    .map(|message| json!({"type":"warning", "message":message})),
            );
            classifier
        } else {
            None
        };
        let runtime = self.runtime.create_session_runtime(
            RuntimeRequest {
                cwd: env.cwd.clone(),
                agent_dir: env.agent_dir.clone(),
                session_storage: storage,
                agent_storage: env.agent_storage_root.clone(),
            },
            classifier,
        )?;
        let mut paths = vec!["<inline:@felan-ai/agent-core/runtime-tools>".into()];
        paths.extend(packages.iter().map(|p| format!("<inline:{p}>")));
        Ok(SessionComposition {
            runtime,
            model_runtime: Some(models.clone()),
            image_models: Some(models),
            llama,
            packages,
            trusted_inline_paths: paths,
            approval_exempt_tools: self.exempt.clone(),
            overrides: config.overrides,
            extension_configs: config.values,
            dynamic_thinking,
            append_system_prompt,
            skill_paths,
            model: r.model,
            thinking_level: r.thinking_level,
            diagnostics,
        })
    }
}
struct Gate {
    active: Mutex<bool>,
    count: tokio::sync::watch::Sender<usize>,
    signal: CancellationToken,
    lifetimes: Arc<lifetime::Lifetimes>,
}
impl Gate {
    fn enter(&self) -> Result<InFlight<'_>> {
        let active = self.active.lock().unwrap();
        if !*active || self.signal.is_cancelled() {
            return Err(fail(
                "The calling session cannot use session services right now.",
            ));
        }
        self.count.send_modify(|c| *c += 1);
        Ok(InFlight(self))
    }
    async fn drain(&self) {
        *self.active.lock().unwrap() = false;
        let _ = self.count.subscribe().wait_for(|c| *c == 0).await;
    }
}
struct InFlight<'a>(&'a Gate);
impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.count.send_modify(|c| *c -= 1);
    }
}
#[async_trait]
impl ProviderHooks for Arc<Gate> {
    fn busy(&self) -> bool {
        *self.count.borrow() > 0 || self.lifetimes.busy()
    }
    async fn activate(&self) -> Result<()> {
        *self.active.lock().unwrap() = true;
        Ok(())
    }
    async fn settle(&self, mode: Mode) -> Result<()> {
        self.lifetimes.settle(mode).await?;
        self.drain().await;
        Ok(())
    }
    async fn dispose(&self) -> Result<()> {
        self.lifetimes.dispose().await?;
        self.drain().await;
        Ok(())
    }
}
struct LocalService {
    maintenance: Option<Arc<HostMaintenance>>,
    key: String,
    gate: Arc<Gate>,
    port: Option<Arc<dyn ServicePort>>,
    session: Option<Arc<SessionInputs>>,
    options: Option<Value>,
    secrets: Option<Arc<SecretBackend>>,
}
#[async_trait]
impl ServicePort for LocalService {
    fn extension(self: Arc<Self>, key: &str) -> Option<felan_extension::services::ProvidedService> {
        use felan_extension::services::*;
        match key {
            "felan.models@1" if self.session.is_some() => {
                Some(ProvidedService::new(&MODELS_SERVICE, self))
            }
            "felan.host.models@1" => Some(ProvidedService::new(&HOST_MODELS_SERVICE, self)),
            "felan.usage@1" => Some(ProvidedService::new(&USAGE_SERVICE, self)),
            "felan.secrets@1" if self.session.is_some() => {
                Some(ProvidedService::new(&SECRETS_SERVICE, self))
            }
            "felan.runtime.dependencies@1" => {
                Some(ProvidedService::new(&RUNTIME_DEPENDENCIES_SERVICE, self))
            }
            "felan.runtime.lifetime@1" => Some(ProvidedService::new(
                &RUNTIME_LIFETIME_SERVICE,
                self.gate.lifetimes.clone(),
            )),
            _ => self.port.clone()?.extension(key),
        }
    }
    async fn call(&self, op: &str, p: Value, signal: CancellationToken) -> Result<Value> {
        let _call = self.gate.enter()?;
        if signal.is_cancelled() {
            return Err(fail("Operation cancelled."));
        }
        let unsupported =
            || Error::new("unsupported", "Session operation or format is unsupported.");
        match self.key.as_str() {
            "felan.sessions.history@1"
                if !matches!(op, "current" | "list" | "history" | "checkpoint") =>
            {
                return Err(unsupported());
            }
            "felan.secrets@1" => {
                let backend = self
                    .secrets
                    .as_ref()
                    .ok_or_else(|| secrets::secret_error("unavailable"))?;
                let child = signal.child_token();
                let _abort = child.clone().drop_guard();
                let operation = backend.request(op, p, self.options.as_ref(), child.clone());
                tokio::pin!(operation);
                return tokio::select! {
                    biased;
                    _ = self.gate.signal.cancelled() => {
                        child.cancel();
                        let _ = operation.await;
                        Err(secrets::secret_error("unavailable"))
                    }
                    result = &mut operation => result,
                };
            }
            "felan.runtime.dependencies@1" if op == "install" => {
                let result = felan_extension::services::RuntimeDependenciesService::install(
                    self,
                    p["id"].as_str().unwrap_or_default(),
                    Some(&signal),
                )
                .await
                .map_err(fail)?;
                return Ok(setup::dependency_result_value(result));
            }
            "felan.runtime.dependencies@1" if op == "installing" => {
                return Ok(json!(
                    felan_extension::services::RuntimeDependenciesService::installing(
                        self,
                        p["id"].as_str().unwrap_or_default(),
                    )
                    .await
                ));
            }
            "felan.memory.scheduler@1" if op == "status" && self.port.is_none() => {
                return Ok(json!([]));
            }
            "felan.usage@1" if op == "querySavings" && self.port.is_none() => {
                return usage::query(&*self.session.as_ref().unwrap().runtime, &p, signal).await;
            }
            "felan.models@1" | "felan.host.models@1" if op == "getAvailable" => {
                let session = self.session.as_ref();
                let catalog = session
                    .map(|s| s.models.clone())
                    .or_else(|| self.maintenance.as_ref()?.model_runtime())
                    .ok_or_else(|| {
                        fail("Host models are unavailable before activation or while settling.")
                    })?;
                let provider = p["provider"].as_str();
                let models = catalog.available_models(provider).await.map_err(fail)?;
                let allowed = session.and_then(|s| s.allowed_models.as_deref());
                let view = felan_catalog::host::ModelsView::new(allowed)
                    .list_text(models, provider)
                    .map_err(|e| fail(e.to_string()))?;
                return Ok(json!(view));
            }
            _ => {}
        }
        let port = self.port.as_ref().ok_or_else(unsupported)?;
        let child = signal.child_token();
        let result = tokio::select! {biased;_=self.gate.signal.cancelled()=>Err(fail("Provider scope is disposing.")),_=signal.cancelled()=>Err(fail("Operation cancelled.")),r=port.call(op,p,child.clone())=>r};
        child.cancel();
        result
    }
}
#[async_trait]
impl ProviderFactory for LocalFactory {
    fn declaration(&self) -> Declaration {
        let v = &MANIFEST[&self.spec];
        let list = |k: &str| {
            v[k].as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect()
        };
        Declaration {
            scope: if v["scope"] == "session" {
                ProviderScope::Session
            } else {
                ProviderScope::Daemon
            },
            provides: list("provides"),
            requires: list("requires"),
            optional: list("optional"),
            options: v
                .get("options")
                .map(|v| serde_json::from_value(v.clone()).unwrap()),
        }
    }
    async fn create(&self, c: CreateContext) -> Result<Instance> {
        let gate = Arc::new(Gate {
            active: Mutex::new(false),
            count: tokio::sync::watch::channel(0).0,
            signal: c.signal,
            lifetimes: Default::default(),
        });
        if self.spec.ends_with("/providers/secrets")
            && c.options
                .as_ref()
                .and_then(|o| o["namespaces"].as_array())
                .is_some_and(|a| {
                    a.iter()
                        .any(|n| !secrets::valid_identifier(n.as_str().unwrap(), 64))
                })
        {
            return Err(secrets::secret_error("invalid"));
        }
        let mut implementations = Services::new();
        for k in self.declaration().provides {
            let s = match k.as_str() {
                RUNTIME => Service::Runtime(Arc::new(LocalRuntime)),
                SESSION_RUNTIME => {
                    let Some(Service::Runtime(runtime)) = c.dependencies.get(RUNTIME) else {
                        return Err(fail("Missing host runtime."));
                    };
                    let exempt = c
                        .options
                        .as_ref()
                        .and_then(|o| o["approvalExemptTools"].as_array())
                        .into_iter()
                        .flatten()
                        .map(|v| v.as_str().unwrap().to_string())
                        .collect::<IndexSet<_>>()
                        .into_iter()
                        .collect();
                    Service::SessionRuntime(Arc::new(LocalSessionRuntime {
                        host_ports: self.host_ports.clone(),
                        setup: self.setup.clone(),
                        models: Default::default(),
                        adapters: models::Adapters::new(self.setup.http.clone()),
                        initialized: Default::default(),
                        environments: Default::default(),
                        runtime: runtime.clone(),
                        extensions: self.extensions.clone(),
                        configs: self.configs.clone(),
                        exempt,
                    }))
                }
                _ => {
                    let inputs = c.session.as_ref();
                    let ports = inputs.map_or(&self.host_ports, |s| &s.ports);
                    let port = ports
                        .get(if k == "felan.sessions.history@1" {
                            "felan.sessions@1"
                        } else {
                            &k
                        })
                        .cloned();
                    if port.is_none() {
                        match k.as_str() {
                            "felan.host.workers@1" | "felan.platform@1" => continue,
                            "felan.sessions@1" => {
                                return Err(Error::new(
                                    "inaccessible",
                                    "Session operation is inaccessible.",
                                ));
                            }
                            "felan.browser.authorization@1" => {
                                return Err(fail(
                                    "Browser authorization requires a session execution port.",
                                ));
                            }
                            _ => {}
                        }
                    }
                    Service::Data(Arc::new(LocalService {
                        maintenance: match c.dependencies.get(MAINTENANCE) {
                            Some(Service::Maintenance(m)) => Some(m.clone()),
                            _ => None,
                        },
                        key: k.clone(),
                        port,
                        gate: gate.clone(),
                        session: c.session.clone(),
                        options: c.options.clone(),
                        secrets: inputs
                            .and_then(|s| s.secrets.clone())
                            .or_else(|| self.setup.secrets.clone()),
                    }))
                }
            };
            implementations.insert(k, s);
        }
        Ok(Instance {
            implementations,
            hooks: Box::new(gate),
            inline_extensions: Vec::new(),
        })
    }
}
