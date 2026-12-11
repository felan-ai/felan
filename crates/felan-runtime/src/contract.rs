use crate::Logger;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};
pub use tokio_util::sync::CancellationToken;

/// The message of the error a snapshot returns when the file was replaced or written during the
/// read. A caller that reads a file other tasks replace by rename can take the snapshot again.
pub const FILE_CHANGED_WHILE_READING: &str = "File changed while reading";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Message(String),
    #[error("{message}")]
    System { code: String, message: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
impl Error {
    pub fn message(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }
    pub fn code(&self) -> Option<String> {
        match self {
            Self::System { code, .. } => Some(code.clone()),
            #[cfg(unix)]
            Self::Io(e) => e
                .raw_os_error()
                .map(|n| format!("{:?}", nix::errno::Errno::from_raw(n))),
            _ => None,
        }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
pub type Environment = BTreeMap<String, String>;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RuntimeKind {
    Host,
    Docker,
    Daytona,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum StorageScope {
    #[default]
    Session,
    Agent,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum ShellFlavor {
    #[default]
    Default,
    Posix,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum PathAccess {
    #[default]
    Workspace,
    Host,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum TerminationSignal {
    #[default]
    #[serde(rename = "SIGTERM")]
    Term,
    #[serde(rename = "SIGKILL")]
    Kill,
}
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Host {
    pub name: String,
    pub version: String,
}
#[derive(Clone, Debug, Default)]
pub struct ExecOptions {
    pub cwd: Option<PathBuf>,
    pub timeout: Option<u64>,
    pub signal: Option<CancellationToken>,
    pub max_buffer: Option<usize>,
    pub max_output_bytes: Option<usize>,
}
#[derive(Clone, Debug, Default)]
pub struct ShellOptions {
    pub exec: ExecOptions,
    pub env: Environment,
    pub shell_flavor: ShellFlavor,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecResult {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    pub killed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}
#[derive(Clone, Debug, Default)]
pub struct StdioProcessOptions {
    pub cwd: Option<PathBuf>,
    pub env: Environment,
    /// Keeps the process out of the session's process list. For a helper that is part of an
    /// extension's implementation and has no counterpart process in the TypeScript host.
    pub unlisted: bool,
}
#[derive(Clone, Debug, Default)]
pub struct ShellProcessOptions {
    pub cwd: Option<PathBuf>,
    pub env: Environment,
    pub shell: Option<String>,
    pub shell_flavor: ShellFlavor,
    pub login: Option<bool>,
    pub stdin: bool,
}
#[derive(Clone, Debug, Default)]
pub struct TerminalOptions {
    pub process: ShellProcessOptions,
    pub id: Option<String>,
}
#[derive(Clone, Debug, Default)]
pub struct ProcessReadOptions {
    pub wait_ms: u64,
    pub max_bytes: Option<usize>,
    pub signal: Option<CancellationToken>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessSnapshot {
    pub output: Vec<u8>,
    pub next_offset: u64,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<TerminationSignal>,
}
#[async_trait]
pub trait AgentRuntimeProcess: Send + Sync {
    fn pid(&self) -> Option<u32>;
    async fn read(
        &self,
        after_offset: u64,
        options: &ProcessReadOptions,
    ) -> Result<ProcessSnapshot>;
    async fn write(&self, content: &[u8]) -> Result<()>;
    async fn interrupt(&self) -> Result<()>;
    async fn terminate(&self, signal: TerminationSignal) -> Result<()>;
    async fn dispose(&self) -> Result<()>;
}
#[async_trait]
pub trait AgentRuntimeStdioProcess: AgentRuntimeProcess {
    async fn read_stdout(
        &self,
        after_offset: u64,
        options: &ProcessReadOptions,
    ) -> Result<ProcessSnapshot>;
    async fn read_stderr(
        &self,
        after_offset: u64,
        options: &ProcessReadOptions,
    ) -> Result<ProcessSnapshot>;
    async fn close_input(&self) -> Result<()>;
}
#[async_trait]
pub trait AgentRuntimeProcesses: Send + Sync {
    async fn start_shell(
        &self,
        command: &str,
        options: &ShellProcessOptions,
    ) -> Result<Arc<dyn AgentRuntimeProcess>>;
    async fn start_stdio(
        &self,
        command: &str,
        args: &[String],
        options: &StdioProcessOptions,
    ) -> Result<Arc<dyn AgentRuntimeStdioProcess>>;
}
#[async_trait]
pub trait AgentRuntimeTerminals: Send + Sync {
    fn attach(&self, _id: &str) -> Option<Arc<dyn AgentRuntimeProcess>> {
        None
    }
    async fn start_shell(
        &self,
        command: &str,
        options: &TerminalOptions,
    ) -> Result<Arc<dyn AgentRuntimeProcess>>;
}
#[async_trait]
pub trait AgentRuntimePrivateRuntime: Send + Sync {
    async fn ensure_directory(&self, namespace: &str) -> Result<PathBuf>;
}
#[derive(Default, Debug, Clone)]
pub struct FileReadOptions {
    pub max_bytes: Option<usize>,
}
#[derive(Default, Debug, Clone)]
pub struct FileWriteOptions {
    pub exclusive: bool,
    pub no_follow: bool,
    pub read_only: bool,
}
#[derive(Default, Debug, Clone)]
pub struct ListFilesOptions {
    pub recursive: bool,
    pub include_directories: bool,
    pub include_other: bool,
    pub max_depth: Option<usize>,
    pub pattern: Option<String>,
    pub ignore: Vec<String>,
    pub limit: Option<usize>,
    pub signal: Option<CancellationToken>,
}
#[async_trait]
pub trait AgentRuntimeStorage: Send + Sync {
    fn root(&self) -> &Path;
    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>>;
    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<()>;
    /// Publishes a whole file. The local host uses a same-directory rename, not a disk sync.
    /// `temporary_prefix` is a single filename component for temporary files left after a kill.
    /// The default calls `write_file` and does not guarantee atomic replacement.
    async fn replace_file(
        &self,
        path: &Path,
        content: &[u8],
        _temporary_prefix: &str,
    ) -> Result<()> {
        self.write_file(path, content).await
    }
    async fn append_file(&self, path: &Path, content: &[u8]) -> Result<()>;
    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>>;
    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()>;
    async fn remove(&self, path: &Path, recursive: bool) -> Result<()>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    File,
    Directory,
    Symlink,
    Other,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeFileInfo {
    pub kind: FileKind,
    pub identity: String,
    pub size: u64,
    pub modified_at: f64,
}
#[derive(Debug, Serialize)]
pub struct RuntimeFileSnapshot {
    pub info: RuntimeFileInfo,
    pub content: Vec<u8>,
    pub truncated: bool,
}
#[async_trait]
pub trait RuntimeFiles: Send + Sync {
    async fn inspect(&self, path: &Path) -> Result<RuntimeFileInfo>;
    async fn canonical_path(&self, path: &Path) -> Result<PathBuf>;
    async fn move_file(&self, source: &Path, target: &Path) -> Result<()>;
    async fn remove_empty_directory(&self, path: &Path) -> Result<()>;
    async fn touch(&self, path: &Path, modified_at: f64) -> Result<()>;
    async fn ensure_private_directory(&self, path: &Path, recursive: bool) -> Result<()>;
    async fn snapshot(&self, path: &Path, max_bytes: usize) -> Result<RuntimeFileSnapshot>;
    async fn append(
        &self,
        path: &Path,
        content: &[u8],
        expected: Option<&RuntimeFileInfo>,
    ) -> Result<()>;
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    InProgress,
    Blocked,
    Completed,
    Cancelled,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRuntimeTask {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acceptance_criteria: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    pub status: TaskStatus,
    pub blocked_by: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
}
pub trait AgentRuntimeTasks: Send + Sync {
    fn changed(&self, tasks: &[AgentRuntimeTask]);
}
pub type ClassifierQuestions = indexmap::IndexMap<String, ClassifierQuestion>;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ClassifierQuestion {
    Choice {
        instructions: String,
        criteria: indexmap::IndexMap<String, String>,
    },
    Bool {
        instructions: String,
        criteria: BoolCriteria,
    },
    Score {
        instructions: String,
        criteria: Vec<String>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BoolCriteria {
    #[serde(rename = "true")]
    pub when_true: String,
    #[serde(rename = "false")]
    pub when_false: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ClassifierAnswer {
    Choice {
        choice: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        probabilities: Option<indexmap::IndexMap<String, f64>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
    },
    Bool {
        probability: f64,
    },
    Score {
        score: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifierUsage {
    pub requests: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifierEvaluationMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<ClassifierUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<f64>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClassifierEvaluation {
    pub answers: indexmap::IndexMap<String, ClassifierAnswer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<ClassifierEvaluationMetadata>,
}
#[async_trait]
pub trait Classifier: Send + Sync {
    fn can_evaluate(&self, _state: &Value, _questions: &ClassifierQuestions) -> bool {
        true
    }
    async fn classify(
        &self,
        state: &Value,
        questions: &ClassifierQuestions,
        signal: Option<&CancellationToken>,
    ) -> Result<ClassifierEvaluation>;
}
pub struct HostAgentRuntimeOptions {
    pub session_storage_root: PathBuf,
    pub agent_storage_root: PathBuf,
    pub agent_dir: Option<PathBuf>,
    pub path_access: PathAccess,
    pub host: Option<Host>,
    pub posix_shell: Option<String>,
    pub logger: Option<Arc<dyn Logger>>,
    pub classifier: Option<Arc<dyn Classifier>>,
}
impl HostAgentRuntimeOptions {
    pub fn new(
        session_storage_root: impl Into<PathBuf>,
        agent_storage_root: impl Into<PathBuf>,
    ) -> Self {
        Self {
            session_storage_root: session_storage_root.into(),
            agent_storage_root: agent_storage_root.into(),
            agent_dir: None,
            path_access: PathAccess::Workspace,
            host: None,
            posix_shell: None,
            logger: None,
            classifier: None,
        }
    }
}
pub type PassiveOperation<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
#[async_trait]
pub trait AgentRuntime: Send + Sync {
    fn kind(&self) -> RuntimeKind;
    fn cwd(&self) -> &Path;
    fn host(&self) -> Option<&Host> {
        None
    }
    fn user_home(&self) -> Option<&Path> {
        None
    }
    fn classifier(&self) -> Option<&dyn Classifier> {
        None
    }
    fn logger(&self) -> &dyn Logger;
    fn processes(&self) -> Option<&dyn AgentRuntimeProcesses> {
        None
    }
    fn private_runtime(&self) -> Option<&dyn AgentRuntimePrivateRuntime> {
        None
    }
    fn terminals(&self) -> Option<&dyn AgentRuntimeTerminals> {
        None
    }
    fn files(&self) -> Option<&dyn RuntimeFiles> {
        None
    }
    fn tasks(&self) -> Option<&dyn AgentRuntimeTasks> {
        None
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage;
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> Result<ExecResult>;
    async fn shell(&self, command: &str, options: &ShellOptions) -> Result<ExecResult>;
    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>>;
    async fn write_file(
        &self,
        path: &Path,
        content: &[u8],
        options: &FileWriteOptions,
    ) -> Result<()>;
    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>>;
    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()>;
    async fn remove(&self, path: &Path, recursive: bool) -> Result<()>;
    async fn read_agent_file(&self, path: &Path) -> Result<Vec<u8>>;
    fn get_environment_variable(&self, name: &str) -> Result<Option<String>>;
    async fn passive(&self, operation: PassiveOperation<'_>) -> Result<()> {
        operation.await
    }
}

pub async fn passive<T: Send>(
    runtime: &dyn AgentRuntime,
    operation: impl Future<Output = Result<T>> + Send,
) -> Result<T> {
    let mut output = None;
    runtime
        .passive(Box::pin(async {
            output = Some(operation.await?);
            Ok(())
        }))
        .await?;
    output.ok_or_else(|| Error::message("Passive runtime operation did not run"))
}
