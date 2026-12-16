mod configuration;
pub(crate) mod local;
pub use local::llama::Router as LocalLlamaRouter;
mod secrets;
pub(crate) mod usage;
use crate::{
    Error, Result,
    host_config::{HostComposition, HostConfig, HostManager},
    lifecycle::Mode,
};
use async_trait::async_trait;
use felan_extension::{
    providers::ModelRuntime,
    services::{AssistantImages, ImageModelInfo, ImagesContext},
};
use felan_models::{CancellationToken, ModelReference};
use felan_runtime::{AgentRuntime, Classifier};
use indexmap::{IndexMap, IndexSet};
pub use local::*;
pub use secrets::{SecretBackend, SecretStorage};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub const RUNTIME: &str = "felan.runtime@1";
pub const SESSION_RUNTIME: &str = "felan.session-runtime@1";
pub const MAINTENANCE: &str = "felan.host.maintenance@1";
pub(crate) fn fail(s: impl Into<String>) -> Error {
    Error::new("unavailable", s)
}
#[derive(Clone, Debug)]
pub struct RuntimeRequest {
    pub cwd: PathBuf,
    pub agent_dir: PathBuf,
    pub session_storage: PathBuf,
    pub agent_storage: PathBuf,
}
pub trait RuntimeProvider: Send + Sync {
    fn create_runtime(&self, request: RuntimeRequest) -> Result<Arc<dyn AgentRuntime>>;
    fn accepts_local_classifier(&self) -> bool {
        false
    }
    fn create_session_runtime(
        &self,
        request: RuntimeRequest,
        _classifier: Option<Arc<dyn Classifier>>,
    ) -> Result<Arc<dyn AgentRuntime>> {
        self.create_runtime(request)
    }
}
#[derive(Clone, Debug)]
pub struct EnvironmentRequest {
    pub cwd: PathBuf,
    pub agent_dir: PathBuf,
    pub home_dir: PathBuf,
    pub session_dir: Option<PathBuf>,
}
#[derive(Clone, Debug)]
pub struct SessionEnvironment {
    pub home_dir: PathBuf,
    pub cwd: PathBuf,
    pub agent_dir: PathBuf,
    pub session_dir: PathBuf,
    pub session_storage_base: PathBuf,
    pub agent_storage_root: PathBuf,
    pub writable_roots: Vec<PathBuf>,
    pub worker_roots: Vec<PathBuf>,
    pub diagnostics: Vec<Value>,
}
#[derive(Clone, Debug)]
pub struct SessionCompositionRequest {
    pub environment: Arc<SessionEnvironment>,
    pub root_id: String,
    pub parent_id: Option<String>,
    pub packages: Vec<String>,
    pub overrides: Vec<Value>,
    pub model: Option<Value>,
    pub thinking_level: Option<String>,
}
#[async_trait]
pub trait ImageModels: Send + Sync {
    async fn available_images(
        &self,
        provider: Option<&str>,
        signal: &CancellationToken,
    ) -> felan_extension::Result<Vec<ImageModelInfo>>;
    async fn generate_images(
        &self,
        reference: &ModelReference,
        context: ImagesContext,
        signal: &CancellationToken,
    ) -> felan_extension::Result<AssistantImages>;
}
pub struct SessionComposition {
    pub skill_paths: Vec<PathBuf>,
    pub append_system_prompt: Vec<String>,
    pub dynamic_thinking: bool,
    pub extension_configs: Value,
    pub runtime: Arc<dyn AgentRuntime>,
    pub model_runtime: Option<Arc<dyn ModelRuntime>>,
    pub image_models: Option<Arc<dyn ImageModels>>,
    pub llama: Option<LocalLlamaRouter>,
    pub packages: Vec<String>,
    pub trusted_inline_paths: Vec<String>,
    pub approval_exempt_tools: Vec<String>,
    pub overrides: Vec<Value>,
    pub model: Option<Value>,
    pub thinking_level: Option<String>,
    pub diagnostics: Vec<Value>,
}
pub struct HostServicesRequest {
    pub target: crate::target::ResolvedDaemonTarget,
    pub owner: Arc<dyn felan_store::Ownership>,
    pub agent_dir: PathBuf,
    pub home_dir: PathBuf,
    pub runtime: Arc<dyn AgentRuntime>,
    pub models: Arc<dyn ModelRuntime>,
    pub definitions: Vec<Value>,
    pub dependency_installs: felan_protocol::DependencyInstalls,
}
pub struct HostServices {
    pub request: Arc<HostServicesRequest>,
    pub configuration: Arc<dyn ServicePort>,
    pub setup: Option<Arc<dyn ServicePort>>,
    pub subscriptions: Option<Arc<dyn ServicePort>>,
    pub voice: Option<Arc<dyn crate::host_voice::HostVoice>>,
    pub prepare_root: Option<Arc<dyn ServicePort>>,
}
#[async_trait]
pub trait SessionRuntimeProvider: Send + Sync {
    fn create_host_services(&self, request: HostServicesRequest) -> Result<HostServices>;
    fn create_model_runtime(&self, agent_dir: &Path) -> Result<Arc<dyn ModelRuntime>>;
    fn create_host_model_runtime(&self, agent_dir: &Path) -> Result<Arc<dyn ModelRuntime>> {
        self.create_model_runtime(agent_dir)
    }
    fn resolve_environment(&self, request: EnvironmentRequest) -> Result<Arc<SessionEnvironment>>;
    fn validate_configuration(
        &self,
        environment: &Arc<SessionEnvironment>,
        packages: &[String],
        overrides: &[Value],
    ) -> Result<()>;
    fn configuration(&self, packages: &[String]) -> Result<Vec<Value>>;
    async fn prepare(&self, request: SessionCompositionRequest) -> Result<SessionComposition>;
}
pub type RefreshModelAvailability =
    Arc<dyn Fn(CancellationToken) -> futures::future::BoxFuture<'static, Result<()>> + Send + Sync>;

pub type ApproveDependency = Arc<
    dyn Fn(Value, CancellationToken) -> futures::future::BoxFuture<'static, Option<bool>>
        + Send
        + Sync,
>;

#[async_trait]
pub trait ServicePort: Send + Sync {
    fn bind_dependency_approval(&self, _approve: ApproveDependency) {}
    async fn start_dependency_installs(&self) {}
    fn bind_model_availability(&self, _refresh: RefreshModelAvailability) {}
    fn refreshed_model_runtime(&self) -> Option<Arc<dyn ModelRuntime>> {
        None
    }
    fn disconnected(&self, _client: &str) {}
    async fn activate_host(&self, _runtime: Arc<dyn AgentRuntime>) {}
    fn session_extension(&self) -> Option<Arc<dyn felan_extension::Extension>> {
        None
    }
    async fn subscription_usage(
        &self,
        _model: &felan_models::ModelReference,
        _signal: &CancellationToken,
    ) -> Option<felan_extension::services::SubscriptionUsage> {
        None
    }

    fn set_draining(&self, _draining: bool) {}
    async fn drain(&self) -> Result<()> {
        Ok(())
    }

    fn extension(
        self: Arc<Self>,
        _key: &str,
    ) -> Option<felan_extension::services::ProvidedService> {
        None
    }
    async fn call(
        &self,
        operation: &str,
        params: Value,
        signal: CancellationToken,
    ) -> Result<Value>;
}
#[derive(Clone)]
pub enum Service {
    Extension(felan_extension::services::ProvidedService),
    Maintenance(Arc<HostMaintenance>),
    Runtime(Arc<dyn RuntimeProvider>),
    SessionRuntime(Arc<dyn SessionRuntimeProvider>),
    Data(Arc<dyn ServicePort>),
}
pub struct HostMaintenance {
    pub port: Arc<dyn ServicePort>,
    pub models: std::sync::OnceLock<Arc<dyn ModelRuntime>>,
    pub(crate) model_setup: std::sync::OnceLock<Arc<dyn ServicePort>>,
}
impl HostMaintenance {
    pub(crate) fn model_runtime(&self) -> Option<Arc<dyn ModelRuntime>> {
        self.model_setup
            .get()
            .and_then(|setup| setup.refreshed_model_runtime())
            .or_else(|| self.models.get().cloned())
    }
}
pub type Services = IndexMap<String, Service>;
pub type SessionConfigWriter = Arc<
    dyn Fn(&str, serde_json::Map<String, Value>) -> futures::future::BoxFuture<'static, Result<()>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct SessionInputs {
    pub session_id: String,
    pub root_id: String,
    pub runtime: Arc<dyn AgentRuntime>,
    pub models: Arc<dyn ModelRuntime>,
    pub session_models: Arc<std::sync::OnceLock<Arc<felan_extension::providers::SessionModels>>>,
    pub image_models: Option<Arc<dyn ImageModels>>,
    pub ports: IndexMap<String, Arc<dyn ServicePort>>,
    pub secrets: Option<Arc<SecretBackend>>,
    pub allowed_models: Option<Vec<felan_models::ModelReference>>,
    pub update_extension_config: Option<SessionConfigWriter>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderScope {
    Daemon,
    Session,
}
pub struct Declaration {
    pub scope: ProviderScope,
    pub provides: Vec<String>,
    pub requires: Vec<String>,
    pub optional: Vec<String>,
    pub options: Option<felan_protocol::Schema>,
}
pub struct CreateContext {
    pub dependencies: Services,
    pub options: Option<Value>,
    pub signal: CancellationToken,
    pub session: Option<Arc<SessionInputs>>,
}
#[async_trait]
pub trait ProviderFactory: Send + Sync {
    fn declaration(&self) -> Declaration;
    async fn create(&self, context: CreateContext) -> Result<Instance>;
}
#[async_trait]
pub trait ProviderHooks: Send + Sync {
    fn busy(&self) -> bool {
        false
    }
    async fn activate(&self) -> Result<()> {
        Ok(())
    }
    async fn settle(&self, _mode: Mode) -> Result<()> {
        Ok(())
    }
    async fn dispose(&self) -> Result<()>;
}
pub struct Instance {
    pub implementations: Services,
    pub hooks: Box<dyn ProviderHooks>,
    pub inline_extensions: Vec<String>,
}
struct Module {
    identity: String,
    factory: Arc<dyn ProviderFactory>,
    declaration: Declaration,
    options: Option<Value>,
}
pub struct ProviderPlan {
    pub composition: HostComposition,
    order: Vec<Module>,
    mandatory: IndexSet<String>,
}
pub type Factories = IndexMap<String, Arc<dyn ProviderFactory>>;
impl ProviderPlan {
    pub fn resolve(
        config: &HostConfig,
        manager: &HostManager,
        factories: &Factories,
        required: &[&str],
    ) -> Result<Self> {
        let composition = manager.resolve(config)?;
        let mut keys = IndexMap::new();
        let mut groups: IndexMap<&str, Vec<&Value>> = IndexMap::new();
        for row in config.services() {
            let spec = row["use"].as_str().unwrap();
            let key = format!(
                "{}@{}",
                row["id"].as_str().unwrap(),
                felan_json::to_string(&row["major"])
            );
            if key == MAINTENANCE {
                return Err(fail("Host maintenance is provided by the daemon."));
            }
            keys.insert(key, spec);
            groups.entry(spec).or_default().push(row);
        }
        let mut mandatory: IndexSet<String> = required.iter().map(|s| s.to_string()).collect();
        for k in required {
            if !keys.contains_key(*k) {
                return Err(fail(format!(
                    "Required daemon service {k} has no configured provider."
                )));
            }
        }
        let mut modules = IndexMap::new();
        for (spec, rows) in &groups {
            let identity = &manager.exports[*spec];
            let factory = factories.get(*spec).ok_or_else(|| {
                fail(format!(
                    "Configured provider {identity} must default-export a service provider."
                ))
            })?;
            let d = factory.declaration();
            if d.provides.is_empty()
                || [&d.provides, &d.requires, &d.optional].iter().any(|a| {
                    let mut seen = std::collections::HashSet::new();
                    a.iter().any(|k| !valid_contract(k) || !seen.insert(k))
                })
                || d.optional.iter().any(|k| d.requires.contains(k))
            {
                return Err(fail("Service provider contract declarations are invalid."));
            }
            if let Some(k) = required
                .iter()
                .find(|k| keys[**k] == *spec && d.scope == ProviderScope::Session)
            {
                return Err(fail(format!(
                    "Required daemon service {k} has a session-scoped provider."
                )));
            }
            if rows.len() != d.provides.len()
                || d.provides.iter().any(|k| keys.get(k) != Some(spec))
            {
                return Err(fail(format!(
                    "Configured provider {identity} contract declarations do not match host.json."
                )));
            }
            let first = rows[0].get("options");
            if rows.iter().any(|r| {
                r.get("options").map(felan_json::to_string) != first.map(felan_json::to_string)
            }) {
                return Err(fail(format!(
                    "Provider {identity} has conflicting options across its configured contracts."
                )));
            }
            let options = match (&d.options, first) {
                (Some(schema), v) => Some(felan_protocol::parse_schema(
                    schema,
                    v.unwrap_or(&json!({})),
                )?),
                (None, None) => None,
                _ => {
                    return Err(fail(format!(
                        "Provider {identity} does not accept options."
                    )));
                }
            };
            mandatory.extend(d.requires.iter().cloned());
            modules.insert(
                *spec,
                Module {
                    identity: identity.clone(),
                    factory: factory.clone(),
                    declaration: d,
                    options,
                },
            );
        }
        let mut edges = IndexMap::new();
        for (name, m) in &modules {
            let d = &m.declaration;
            let mut deps = IndexSet::new();
            for k in d.requires.iter().chain(&d.optional) {
                if k == MAINTENANCE {
                    continue;
                }
                if let Some(spec) = keys.get(k) {
                    if d.scope == ProviderScope::Daemon
                        && modules[*spec].declaration.scope == ProviderScope::Session
                    {
                        return Err(fail(format!(
                            "Daemon provider {} cannot depend on session service {k}.",
                            m.identity
                        )));
                    }
                    deps.insert(*spec);
                } else if d.requires.contains(k) {
                    return Err(fail(format!(
                        "Provider {} requires unconfigured service {k}.",
                        m.identity
                    )));
                }
            }
            edges.insert(*name, deps);
        }
        fn visit<'a>(
            name: &'a str,
            edges: &IndexMap<&str, IndexSet<&'a str>>,
            visiting: &mut IndexSet<&'a str>,
            done: &mut IndexSet<&'a str>,
        ) -> Result<()> {
            if done.contains(name) {
                return Ok(());
            }
            if !visiting.insert(name) {
                return Err(fail("Configured service provider dependency cycle."));
            }
            for dep in &edges[name] {
                visit(dep, edges, visiting, done)?;
            }
            visiting.shift_remove(name);
            done.insert(name);
            Ok(())
        }
        let mut done = IndexSet::new();
        let mut visiting = IndexSet::new();
        for name in edges.keys() {
            visit(name, &edges, &mut visiting, &mut done)?;
        }
        Ok(Self {
            composition,
            order: done
                .into_iter()
                .map(|k| modules.shift_remove(k).unwrap())
                .collect(),
            mandatory,
        })
    }
    async fn populate(
        &self,
        scope: &mut ManagedScope,
        session: Option<Arc<SessionInputs>>,
        startup: &CancellationToken,
    ) -> Result<()> {
        let cancelled = || Error::new("AbortError", "Provider startup was cancelled.");
        if startup.is_cancelled() {
            return Err(cancelled());
        }
        if session
            .as_ref()
            .is_some_and(|s| s.session_id.trim().is_empty() || s.root_id.trim().is_empty())
        {
            return Err(fail("Provider session context is invalid."));
        }
        for m in &self.order {
            let d = &m.declaration;
            if (d.scope == ProviderScope::Session) != session.is_some() {
                continue;
            }
            if scope.signal.is_cancelled() || startup.is_cancelled() {
                return Err(cancelled());
            }
            let dependencies = d
                .requires
                .iter()
                .chain(&d.optional)
                .filter_map(|k| scope.services.get(k).map(|s| (k.clone(), s.clone())))
                .collect();
            let creating = m.factory.create(CreateContext {
                dependencies,
                options: m.options.clone(),
                signal: scope.signal.clone(),
                session: session.clone(),
            });
            tokio::pin!(creating);
            let instance = tokio::select! {
                biased;
                _ = startup.cancelled() => {scope.signal.cancel();creating.await?}
                result = &mut creating => result?,
            };
            let services = instance.implementations.clone();
            scope.instances.push((instance, [false; 2]));
            if services.keys().any(|k| !d.provides.contains(k)) {
                return Err(fail(format!(
                    "Provider {} did not implement exactly its declared contracts.",
                    m.identity
                )));
            }
            if d.provides
                .iter()
                .any(|k| self.mandatory.contains(k) && !services.contains_key(k))
            {
                return Err(fail(format!(
                    "Provider {} omitted a required contract.",
                    m.identity
                )));
            }
            scope.services.extend(services);
            if scope.signal.is_cancelled() || startup.is_cancelled() {
                return Err(cancelled());
            }
        }
        Ok(())
    }
}
fn valid_contract(k: &str) -> bool {
    use std::sync::LazyLock;
    static ID: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[a-z][a-z0-9]*(?:[.-][a-z0-9]+)*$").unwrap());
    k.split_once('@').is_some_and(|(id, major)| {
        id.len() <= 128
            && ID.is_match(id)
            && major
                .parse::<u16>()
                .is_ok_and(|n| n > 0 && n.to_string() == major)
    })
}
#[derive(Default)]
pub struct ManagedScope {
    services: Services,
    instances: Vec<(Instance, [bool; 2])>,
    signal: CancellationToken,
    activation: Option<Result<()>>,
    disposed: bool,
}
impl ManagedScope {
    pub fn new(services: Services) -> Self {
        Self {
            services,
            ..Self::default()
        }
    }
    pub fn services(&self) -> &Services {
        &self.services
    }
    pub fn bind_extension_services(
        &self,
        registry: &felan_extension::services::Services,
    ) -> Result<()> {
        for (key, service) in &self.services {
            let provider = match service {
                Service::Extension(provider) => Some(provider.clone()),
                Service::Data(port) => port.clone().extension(key),
                _ => None,
            };
            if let Some(provider) = provider {
                if provider.key.to_string() != *key {
                    return Err(fail(
                        "Extension service does not match its declared contract.",
                    ));
                }
                provider.install(registry).map_err(fail)?;
            }
        }
        Ok(())
    }
    pub fn inline_extensions(&self) -> impl Iterator<Item = &str> {
        self.instances
            .iter()
            .flat_map(|(i, _)| i.inline_extensions.iter().map(String::as_str))
    }
    pub fn busy(&self) -> bool {
        self.instances.iter().any(|(i, _)| i.hooks.busy())
    }
    pub async fn activate(&mut self) -> Result<()> {
        if self.disposed {
            return Err(fail("Provider scope is disposed."));
        }
        if self.signal.is_cancelled() {
            return Err(fail("Provider scope is disposing."));
        }
        if let Some(r) = &self.activation {
            return r.clone();
        }
        let r = async {
            for (i, _) in &self.instances {
                if self.signal.is_cancelled() {
                    return Err(fail("Provider scope is disposing."));
                }
                i.hooks.activate().await?;
                if self.signal.is_cancelled() {
                    return Err(fail("Provider scope is disposing."));
                }
            }
            Ok(())
        }
        .await;
        self.activation = Some(r);
        self.activation.clone().unwrap()
    }
    pub async fn settle(&mut self, mode: Mode) -> Result<()> {
        if self.disposed {
            return Ok(());
        }
        let force = mode == Mode::Force;
        if force {
            self.signal.cancel();
        } else if self.signal.is_cancelled() {
            return Err(fail("Provider scope is disposing."));
        }
        for (i, done) in self.instances.iter_mut().rev() {
            if !done[force as usize] {
                i.hooks.settle(mode).await?;
                done[force as usize] = true;
            }
        }
        Ok(())
    }
    pub async fn dispose(&mut self) -> Result<()> {
        self.signal.cancel();
        while let Some((i, _)) = self.instances.last() {
            i.hooks
                .dispose()
                .await
                .map_err(|_| fail("Provider disposal failed."))?;
            self.instances.pop();
        }
        self.services.clear();
        self.disposed = true;
        Ok(())
    }
}

pub type SharedScope = Arc<tokio::sync::Mutex<ManagedScope>>;
struct OpenedScope {
    lifetime: CancellationToken,
    scope: SharedScope,
    opening: bool,
    failed: bool,
}
#[derive(Default)]
struct Scopes {
    closing: bool,
    sessions: IndexMap<uuid::Uuid, OpenedScope>,
}
pub struct LoadedProviders {
    pub plan: ProviderPlan,
    pub maintenance: Arc<HostMaintenance>,
    daemon: SharedScope,
    lifetime: CancellationToken,
    scopes: std::sync::Mutex<Scopes>,
}
impl LoadedProviders {
    pub fn new(plan: ProviderPlan, maintenance: Arc<dyn ServicePort>) -> Self {
        let maintenance = Arc::new(HostMaintenance {
            port: maintenance,
            models: Default::default(),
            model_setup: Default::default(),
        });
        let scope = ManagedScope::new(IndexMap::from([(
            MAINTENANCE.into(),
            Service::Maintenance(maintenance.clone()),
        )]));
        Self {
            plan,
            maintenance,
            lifetime: scope.signal.clone(),
            daemon: Arc::new(tokio::sync::Mutex::new(scope)),
            scopes: Default::default(),
        }
    }
    pub async fn create(&self) -> Result<()> {
        self.create_cancellable(&CancellationToken::new()).await
    }
    pub async fn create_cancellable(&self, startup: &CancellationToken) -> Result<()> {
        self.plan
            .populate(&mut *self.daemon.lock().await, None, startup)
            .await
    }
    pub async fn services(&self) -> Services {
        self.daemon.lock().await.services.clone()
    }
    pub async fn activate(&self) -> Result<()> {
        if self.scopes.lock().unwrap().closing {
            return Err(fail("Configured providers are shutting down."));
        }
        self.daemon.lock().await.activate().await
    }
    pub async fn busy(&self) -> bool {
        self.daemon.lock().await.busy()
    }
    pub async fn open_session(&self, inputs: SessionInputs) -> Result<(uuid::Uuid, SharedScope)> {
        self.open_session_cancellable(inputs, &CancellationToken::new())
            .await
    }
    pub async fn open_session_cancellable(
        &self,
        inputs: SessionInputs,
        startup: &CancellationToken,
    ) -> Result<(uuid::Uuid, SharedScope)> {
        let scope = ManagedScope::new(self.services().await);
        let lifetime = scope.signal.clone();
        let scope = Arc::new(tokio::sync::Mutex::new(scope));
        let id = uuid::Uuid::new_v4();
        {
            let mut all = self.scopes.lock().unwrap();
            if all.closing {
                return Err(fail("Configured providers are shutting down."));
            }
            all.sessions.insert(
                id,
                OpenedScope {
                    lifetime,
                    scope: scope.clone(),
                    opening: true,
                    failed: false,
                },
            );
        }
        let r = self
            .plan
            .populate(&mut *scope.lock().await, Some(Arc::new(inputs)), startup)
            .await;
        {
            let mut all = self.scopes.lock().unwrap();
            let rec = all.sessions.get_mut(&id).unwrap();
            rec.opening = false;
            rec.failed = r.is_err();
        }
        if let Err(e) = r {
            self.close_session(id)
                .await
                .map_err(|_| fail("Provider startup failed and cleanup is blocked."))?;
            return Err(e);
        }
        Ok((id, scope))
    }
    pub async fn close_session(&self, id: uuid::Uuid) -> Result<()> {
        let scope = self.scopes.lock().unwrap().sessions.get(&id).map(|s| {
            s.lifetime.cancel();
            s.scope.clone()
        });
        if let Some(s) = scope {
            s.lock().await.dispose().await?;
            self.scopes.lock().unwrap().sessions.shift_remove(&id);
        }
        Ok(())
    }
    pub async fn settle(&self, mode: Mode) -> Result<()> {
        let sessions = {
            let mut all = self.scopes.lock().unwrap();
            if all.sessions.values().any(|s| s.opening) {
                return Err(fail("Session providers are still starting."));
            }
            all.closing = true;
            all.sessions
                .values()
                .rev()
                .map(|s| s.scope.clone())
                .collect::<Vec<_>>()
        };
        for s in sessions {
            s.lock().await.settle(mode).await?;
        }
        self.daemon.lock().await.settle(mode).await
    }
    pub async fn dispose(&self) -> Result<()> {
        let ids = {
            let mut all = self.scopes.lock().unwrap();
            if all.sessions.values().any(|s| !s.failed) {
                return Err(fail(
                    "Session provider scopes must be explicitly disposed before daemon providers.",
                ));
            }
            all.closing = true;
            all.sessions.keys().rev().copied().collect::<Vec<_>>()
        };
        for id in ids {
            self.close_session(id).await?;
        }
        self.lifetime.cancel();
        self.daemon.lock().await.dispose().await
    }
}
