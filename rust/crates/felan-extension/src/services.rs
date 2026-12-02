use crate::Result;
use async_trait::async_trait;
use felan_models::{
    AssistantMessage, AssistantMessageEventStream, Context, ModelCost, ModelReference,
};
use felan_runtime::{AgentRuntime, CancellationToken, Classifier, HostAgentRuntimeOptions};
use felan_session::SessionEntry;
use indexmap::IndexMap;
use serde_json::Value;
use std::{
    any::Any,
    borrow::Cow,
    collections::HashMap,
    marker::PhantomData,
    sync::{Arc, Mutex},
};
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ServiceKey {
    id: Cow<'static, str>,
    major: u16,
}
impl ServiceKey {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn major(&self) -> u16 {
        self.major
    }
}
impl std::fmt::Display for ServiceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}", self.id, self.major)
    }
}
pub struct ServiceContract<T: ?Sized> {
    key: ServiceKey,
    kind: PhantomData<fn() -> Arc<T>>,
}
impl<T: ?Sized> ServiceContract<T> {
    const fn builtin(id: &'static str) -> Self {
        Self {
            key: ServiceKey {
                id: Cow::Borrowed(id),
                major: 1,
            },
            kind: PhantomData,
        }
    }
    pub fn new(id: &str, major: i64) -> Result<Self> {
        if id.len() > 128
            || !id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            || !id.split(['.', '-']).all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            })
        {
            return Err("Service contract IDs must be bounded lowercase identifiers.".into());
        }
        if !(1..=65535).contains(&major) {
            return Err("Service contract major versions must be positive safe integers.".into());
        }
        Ok(Self {
            key: ServiceKey {
                id: Cow::Owned(id.into()),
                major: major as u16,
            },
            kind: PhantomData,
        })
    }
    pub fn key(&self) -> ServiceKey {
        self.key.clone()
    }
}
#[derive(Default)]
struct Scope {
    values: HashMap<ServiceKey, Arc<dyn Any + Send + Sync>>,
    revoked: bool,
}
#[derive(Clone, Default)]
pub struct Services {
    scope: Arc<Mutex<Scope>>,
    parent: Option<Arc<Self>>,
}
impl Services {
    fn active(&self) -> Result<std::sync::MutexGuard<'_, Scope>> {
        let s = self.scope.lock().unwrap();
        if s.revoked {
            Err("Service registry has been revoked.".into())
        } else {
            Ok(s)
        }
    }
    pub fn set<T: ?Sized + Send + Sync + 'static>(
        &self,
        contract: &ServiceContract<T>,
        implementation: Arc<T>,
    ) -> Result<()> {
        let mut s = self.active()?;
        if s.values.contains_key(&contract.key) {
            return Err(format!(
                "Service {} already has a provider in this scope.",
                contract.key
            ));
        }
        s.values.insert(contract.key(), Arc::new(implementation));
        Ok(())
    }
    fn lookup(&self, key: &ServiceKey) -> Result<Option<Arc<dyn Any + Send + Sync>>> {
        if let Some(v) = self.active()?.values.get(key) {
            return Ok(Some(v.clone()));
        }
        match &self.parent {
            Some(p) => p.lookup(key),
            None => Ok(None),
        }
    }
    pub fn get<T: ?Sized + Send + Sync + 'static>(
        &self,
        c: &ServiceContract<T>,
    ) -> Result<Option<Arc<T>>> {
        self.lookup(&c.key)?
            .map(|v| {
                v.downcast_ref::<Arc<T>>()
                    .cloned()
                    .ok_or_else(|| format!("Service {} has an incompatible provider type.", c.key))
            })
            .transpose()
    }
    pub fn fork(&self) -> Result<Self> {
        drop(self.active()?);
        Ok(Self {
            parent: Some(Arc::new(self.clone())),
            ..Default::default()
        })
    }
    pub fn revoke(&self) {
        let mut s = self.scope.lock().unwrap();
        s.revoked = true;
        s.values.clear();
    }
}
#[derive(Clone, Default)]
pub struct Requirements {
    pub required: Vec<ServiceKey>,
    pub optional: Vec<ServiceKey>,
}
impl Requirements {
    pub fn missing(&self, services: &Services) -> Result<Option<ServiceKey>> {
        for key in &self.required {
            if services.lookup(key)?.is_none() {
                return Ok(Some(key.clone()));
            }
        }
        Ok(None)
    }
    pub fn bind(self, services: Services) -> Result<ServiceAccess> {
        for key in &self.required {
            if self.optional.contains(key) {
                return Err(format!(
                    "Service {key} cannot be both required and optional."
                ));
            }
        }
        Ok(ServiceAccess {
            requirements: self,
            services,
        })
    }
}
#[derive(Clone)]
pub struct ServiceAccess {
    requirements: Requirements,
    services: Services,
}
impl ServiceAccess {
    pub fn get<T: ?Sized + Send + Sync + 'static>(
        &self,
        c: &ServiceContract<T>,
    ) -> Result<Option<Arc<T>>> {
        let required = self.requirements.required.contains(&c.key);
        if !required && !self.requirements.optional.contains(&c.key) {
            return Err(format!("Extension did not declare service {}.", c.key));
        }
        let v = self.services.get(c)?;
        if required && v.is_none() {
            return Err(format!(
                "Required service {} has no configured provider.",
                c.key
            ));
        }
        Ok(v)
    }
}
pub trait HostRuntimeService: Send + Sync {
    fn create(&self, cwd: &str, options: HostAgentRuntimeOptions) -> Result<Arc<dyn AgentRuntime>>;
}
pub const HOST_RUNTIME_SERVICE: ServiceContract<dyn HostRuntimeService> =
    ServiceContract::builtin("felan.runtime");
pub enum InstallResult {
    Installed,
    Cancelled(String),
    Unavailable(String),
}
#[async_trait]
pub trait RuntimeDependenciesService: Send + Sync {
    async fn install(&self, id: &str, signal: Option<&CancellationToken>) -> Result<InstallResult>;
}
pub const RUNTIME_DEPENDENCIES_SERVICE: ServiceContract<dyn RuntimeDependenciesService> =
    ServiceContract::builtin("felan.runtime.dependencies");
pub struct SecretAddress {
    pub namespace: String,
    pub key: String,
}
pub struct SecretRecord {
    pub value: String,
    pub version: String,
}
#[derive(thiserror::Error, Debug, Clone, Copy)]
pub enum SecretError {
    #[error("Secret request is invalid.")]
    Invalid,
    #[error("Secret storage is unavailable.")]
    Unavailable,
    #[error("Secret version conflict.")]
    Conflict,
}
pub const SECRET_NAMESPACE_BYTES: usize = 64;
pub const SECRET_KEY_BYTES: usize = 128;
pub const SECRET_VALUE_BYTES: usize = 64 * 1024;
pub const SECRET_VERSION_BYTES: usize = 128;
#[async_trait]
pub trait SecretsService: Send + Sync {
    async fn read(
        &self,
        address: &SecretAddress,
        signal: Option<&CancellationToken>,
    ) -> std::result::Result<Option<SecretRecord>, SecretError>;
    async fn write(
        &self,
        address: &SecretAddress,
        value: &str,
        expected_version: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> std::result::Result<SecretRecord, SecretError>;
    async fn remove(
        &self,
        address: &SecretAddress,
        expected_version: &str,
        signal: Option<&CancellationToken>,
    ) -> std::result::Result<(), SecretError>;
}
pub const SECRETS_SERVICE: ServiceContract<dyn SecretsService> =
    ServiceContract::builtin("felan.secrets");
#[derive(Clone, Default)]
pub struct ModelCallOptions {
    pub signal: Option<CancellationToken>,
    pub max_tokens: Option<f64>,
    pub reasoning: Option<String>,
    pub timeout_ms: Option<u64>,
    pub max_retries: Option<u32>,
    pub cache_retention: Option<String>,
    pub session_id: Option<String>,
}
pub struct TextModelInfo {
    pub id: String,
    pub name: String,
    pub api: String,
    pub provider: String,
    pub input: Vec<String>,
    pub cost: ModelCost,
    pub reasoning: bool,
    pub thinking_level_map: Option<IndexMap<String, Option<String>>>,
    pub context_window: f64,
    pub max_tokens: f64,
}
pub struct ImageModelInfo {
    pub id: String,
    pub name: String,
    pub api: String,
    pub provider: String,
    pub input: Vec<String>,
    pub output: Vec<String>,
    pub cost: ModelCost,
}
pub struct ImagesContext {
    pub input: Vec<felan_models::ContentBlock>,
}
pub enum ImagesStopReason {
    Stop,
    Error,
    Aborted,
}
pub struct AssistantImages {
    pub api: String,
    pub provider: String,
    pub model: String,
    pub output: Vec<felan_models::ContentBlock>,
    pub response_id: Option<String>,
    pub usage: Option<felan_models::Usage>,
    pub stop_reason: ImagesStopReason,
    pub error_message: Option<String>,
    pub timestamp: i64,
}
pub enum SubscriptionErrorCode {
    NoCredentials,
    CompanionUnavailable,
    FetchFailed,
    HttpError,
}
pub enum SubscriptionUsage {
    Data(Value),
    Error {
        code: SubscriptionErrorCode,
        http_status: Option<u16>,
        retry_after_ms: Option<u64>,
    },
}
#[async_trait]
pub trait ModelsService: Send + Sync {
    fn classifier(&self) -> Option<&dyn Classifier> {
        None
    }
    async fn subscription_usage(
        &self,
        _: &ModelReference,
        _: Option<&CancellationToken>,
    ) -> Result<Option<SubscriptionUsage>> {
        Ok(None)
    }
    async fn get_available(
        &self,
        provider: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>>;
    async fn complete_simple(
        &self,
        model: &ModelReference,
        ctx: Context,
        opts: ModelCallOptions,
    ) -> Result<AssistantMessage>;
    fn stream_simple(
        &self,
        model: &ModelReference,
        ctx: Context,
        opts: ModelCallOptions,
    ) -> AssistantMessageEventStream;
    async fn get_available_images(
        &self,
        provider: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>>;
    async fn generate_images(
        &self,
        model: &ModelReference,
        ctx: ImagesContext,
        signal: Option<&CancellationToken>,
    ) -> Result<AssistantImages>;
}
pub const MODELS_SERVICE: ServiceContract<dyn ModelsService> =
    ServiceContract::builtin("felan.models");
#[derive(Default)]
pub struct PageOptions {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub signal: Option<CancellationToken>,
}
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}
#[derive(Clone)]
pub struct SessionRef {
    pub id: String,
    pub root: String,
    pub parent: Option<String>,
}
pub enum HistoryState {
    Open,
    Closed,
}
pub enum HistoryDiagnostic {
    Inaccessible,
    Oversize,
    Unsupported,
}
pub enum HistoryScope {
    Root,
    Project,
    Visible,
}
pub struct HistoryInfo {
    pub session: SessionRef,
    pub title: String,
    pub cwd: String,
    pub updated_at: i64,
    pub state: HistoryState,
    pub diagnostic: Option<HistoryDiagnostic>,
}
#[derive(Clone)]
pub struct Revision {
    pub session_id: String,
    pub revision: String,
    pub branch: Option<String>,
}
pub struct HistoryPage {
    pub at: Revision,
    pub entries: Vec<SessionEntry>,
    pub started_at: Option<String>,
    pub next_cursor: Option<String>,
}
pub struct Checkpoint {
    pub at: Revision,
    pub byte_length: u64,
    pub transcript_digest: String,
}
pub struct ExecutionInput {
    pub prompt: String,
    pub append_system_prompt: Option<String>,
    pub model: Option<ModelReference>,
    pub thinking: Option<String>,
    pub description: String,
    pub max_turns: Option<u32>,
    pub timeout_ms: Option<u64>,
    pub label: Option<String>,
    pub allow_children: Option<bool>,
    pub excluded_tools: Option<Vec<String>>,
    pub notify_on_completion: Option<bool>,
}
pub enum ExecutionState {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}
pub struct ExecutionResult {
    pub text: String,
    pub error: Option<String>,
    pub truncated: bool,
}
pub struct ExecutionUsage {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub cache_write_1h: f64,
    pub cost: f64,
}
pub struct Execution {
    pub id: String,
    pub parent: Option<String>,
    pub label: Option<String>,
    pub description: Option<String>,
    pub created_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub completion_pending: Option<bool>,
    pub model: Option<ModelReference>,
    pub usage: Option<ExecutionUsage>,
    pub session: Option<SessionRef>,
    pub state: ExecutionState,
    pub result: Option<ExecutionResult>,
}
pub enum SessionsEvent {
    History(String),
    Execution(String),
}
#[async_trait]
pub trait SessionsHistory: Send + Sync {
    fn current(&self) -> SessionRef;
    async fn list(
        &self,
        scope: HistoryScope,
        options: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>>;
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        options: PageOptions,
    ) -> SessionResult<HistoryPage>;
    async fn checkpoint(
        &self,
        id: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint>;
}
#[async_trait]
pub trait SessionsService: SessionsHistory {
    async fn set_title_if_missing(
        &self,
        title: &str,
        request_id: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<bool>;
    async fn create(
        &self,
        input: ExecutionInput,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Execution>;
    async fn executions(
        &self,
        include_descendants: bool,
        options: PageOptions,
    ) -> SessionResult<Page<Execution>>;
    async fn execution(
        &self,
        id: &str,
        acknowledge: bool,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Execution>;
    async fn steer(
        &self,
        id: &str,
        message: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<()>;
    async fn cancel(
        &self,
        id: &str,
        reason: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<()>;
    fn subscribe(
        &self,
        listener: Arc<dyn Fn(SessionsEvent) + Send + Sync>,
    ) -> Box<dyn Fn() + Send + Sync>;
}
pub const SESSIONS_HISTORY_SERVICE: ServiceContract<dyn SessionsHistory> =
    ServiceContract::builtin("felan.sessions.history");
pub const SESSIONS_SERVICE: ServiceContract<dyn SessionsService> =
    ServiceContract::builtin("felan.sessions");
#[derive(Debug, Clone, Copy)]
pub enum SessionErrorCode {
    Invalid,
    Inaccessible,
    Unavailable,
    Stale,
    Oversize,
    Unsupported,
}
impl SessionErrorCode {
    fn message(&self) -> &'static str {
        match self {
            Self::Invalid => "Session request or data is invalid.",
            Self::Inaccessible => "Session operation is inaccessible.",
            Self::Unavailable => "The calling session cannot use session services right now.",
            Self::Stale => "Session state or snapshot is stale.",
            Self::Oversize => "Session data exceeds its size limit.",
            Self::Unsupported => "Session operation or format is unsupported.",
        }
    }
}
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct SessionError {
    pub code: SessionErrorCode,
    pub message: String,
}
impl SessionError {
    pub fn new(code: SessionErrorCode, message: Option<String>) -> Self {
        Self {
            message: message.unwrap_or_else(|| code.message().into()),
            code,
        }
    }
}
pub type SessionResult<T> = std::result::Result<T, SessionError>;

pub mod history_limits {
    pub const FILE_BYTES: usize = 64 * 1024 * 1024;
    pub const PAGE_BYTES: usize = 12 * 1024 * 1024;
    pub const PAGE_ENTRIES: usize = 256;
}
pub mod execution_limits {
    pub const MAX_TURNS: u32 = 100;
    pub const TIMEOUT_MS: u64 = 86_400_000;
    pub const PROMPT_BYTES: usize = 128 * 1024;
    pub const APPEND_SYSTEM_PROMPT_BYTES: usize = 128 * 1024;
    pub const DESCRIPTION_BYTES: usize = 512;
    pub const STEER_BYTES: usize = 32 * 1024;
    pub const CANCEL_REASON_BYTES: usize = 4096;
    pub const TITLE_BYTES: usize = 4096;
    pub const REQUEST_ID_BYTES: usize = 128;
    pub const RESULT_TEXT_BYTES: usize = 64 * 1024;
    pub const RESULT_ERROR_BYTES: usize = 4096;
}
