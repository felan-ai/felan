use async_trait::async_trait;
use felan_models::CancellationToken;
use felan_runtime::{
    AgentRuntime, AgentRuntimePrivateRuntime, AgentRuntimeProcesses, AgentRuntimeStorage,
    AgentRuntimeTasks, AgentRuntimeTerminals, Classifier, Error, ExecOptions, ExecResult,
    FileReadOptions, FileWriteOptions, Host, ListFilesOptions, Logger, PassiveOperation, Result,
    RuntimeFiles, RuntimeKind, ShellOptions, StorageScope,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// A runtime whose `exec` and `shell` stop when a setup job is cancelled. An installer that
/// takes no signal runs its commands through it and is interrupted with the job.
pub(super) struct CancellableRuntime {
    inner: Arc<dyn AgentRuntime>,
    signal: CancellationToken,
}

impl CancellableRuntime {
    pub(super) fn wrap(
        inner: Arc<dyn AgentRuntime>,
        signal: CancellationToken,
    ) -> Arc<dyn AgentRuntime> {
        Arc::new(Self { inner, signal })
    }

    /// The job's signal combined with the caller's own, for one command.
    fn bind(&self, options: &mut ExecOptions) -> Result<Option<tokio::task::JoinHandle<()>>> {
        if self.signal.is_cancelled() {
            return Err(Error::message("This operation was aborted"));
        }
        let combined = self.signal.child_token();
        let forward = options.signal.replace(combined.clone()).map(|caller| {
            tokio::spawn(async move {
                caller.cancelled().await;
                combined.cancel();
            })
        });
        Ok(forward)
    }
}

#[async_trait]
impl AgentRuntime for CancellableRuntime {
    fn kind(&self) -> RuntimeKind {
        self.inner.kind()
    }
    fn cwd(&self) -> &Path {
        self.inner.cwd()
    }
    fn host(&self) -> Option<&Host> {
        self.inner.host()
    }
    fn user_home(&self) -> Option<&Path> {
        self.inner.user_home()
    }
    fn classifier(&self) -> Option<&dyn Classifier> {
        self.inner.classifier()
    }
    fn logger(&self) -> &dyn Logger {
        self.inner.logger()
    }
    fn processes(&self) -> Option<&dyn AgentRuntimeProcesses> {
        self.inner.processes()
    }
    fn private_runtime(&self) -> Option<&dyn AgentRuntimePrivateRuntime> {
        self.inner.private_runtime()
    }
    fn terminals(&self) -> Option<&dyn AgentRuntimeTerminals> {
        self.inner.terminals()
    }
    fn files(&self) -> Option<&dyn RuntimeFiles> {
        self.inner.files()
    }
    fn tasks(&self) -> Option<&dyn AgentRuntimeTasks> {
        self.inner.tasks()
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        self.inner.storage(scope)
    }
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> Result<ExecResult> {
        let mut options = options.clone();
        let forward = self.bind(&mut options)?;
        let result = self.inner.exec(command, args, &options).await;
        if let Some(task) = forward {
            task.abort();
        }
        result
    }
    async fn shell(&self, command: &str, options: &ShellOptions) -> Result<ExecResult> {
        let mut options = options.clone();
        let forward = self.bind(&mut options.exec)?;
        let result = self.inner.shell(command, &options).await;
        if let Some(task) = forward {
            task.abort();
        }
        result
    }
    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>> {
        self.inner.read_file(path, options).await
    }
    async fn write_file(
        &self,
        path: &Path,
        content: &[u8],
        options: &FileWriteOptions,
    ) -> Result<()> {
        self.inner.write_file(path, content, options).await
    }
    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        self.inner.list_files(path, options).await
    }
    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()> {
        self.inner.mkdir(path, recursive).await
    }
    async fn remove(&self, path: &Path, recursive: bool) -> Result<()> {
        self.inner.remove(path, recursive).await
    }
    async fn read_agent_file(&self, path: &Path) -> Result<Vec<u8>> {
        self.inner.read_agent_file(path).await
    }
    fn get_environment_variable(&self, name: &str) -> Result<Option<String>> {
        self.inner.get_environment_variable(name)
    }
    async fn passive(&self, operation: PassiveOperation<'_>) -> Result<()> {
        self.inner.passive(operation).await
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use std::time::{Duration, Instant};

    fn runtime(path: &Path) -> Arc<dyn AgentRuntime> {
        Arc::new(HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap())
    }

    #[tokio::test]
    async fn cancelling_the_job_stops_a_running_command() {
        let fixture = tempfile::tempdir().unwrap();
        let signal = CancellationToken::new();
        let wrapped = CancellableRuntime::wrap(runtime(fixture.path()), signal.clone());
        let started = Instant::now();
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            signal.cancel();
        };
        let args = ["-c".to_owned(), "sleep 30".to_owned()];
        let options = ExecOptions::default();
        let (result, ()) = tokio::join!(wrapped.exec("/bin/sh", &args, &options), cancel);
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the command outlived the cancelled job"
        );
        assert!(result.map_or(true, |output| output.killed || output.code != 0));
        let after = wrapped.exec("/bin/sh", &args, &options).await;
        assert_eq!(
            after.err().map(|error| error.to_string()).as_deref(),
            Some("This operation was aborted")
        );
    }

    #[tokio::test]
    async fn the_callers_own_signal_still_stops_its_command() {
        let fixture = tempfile::tempdir().unwrap();
        let wrapped = CancellableRuntime::wrap(runtime(fixture.path()), CancellationToken::new());
        let caller = CancellationToken::new();
        let options = ExecOptions {
            signal: Some(caller.clone()),
            ..Default::default()
        };
        let started = Instant::now();
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            caller.cancel();
        };
        let args = ["-c".to_owned(), "sleep 30".to_owned()];
        let (result, ()) = tokio::join!(wrapped.exec("/bin/sh", &args, &options), cancel);
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(result.map_or(true, |output| output.killed || output.code != 0));
    }
}
