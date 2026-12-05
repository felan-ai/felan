use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, CancellationToken, ExecOptions, ExecResult, FileReadOptions,
    FileWriteOptions, HostAgentRuntime, HostAgentRuntimeOptions, ListFilesOptions, Logger,
    PathAccess, Result, RuntimeFileInfo, RuntimeFileSnapshot, RuntimeFiles, RuntimeKind,
    ShellOptions, StorageScope,
};

#[derive(Default)]
pub(super) struct ReadGate {
    pub entered: CancellationToken,
    pub release: CancellationToken,
    pub finished: CancellationToken,
}

pub(super) struct RuntimeProbe {
    host: HostAgentRuntime,
    with_files: bool,
    gate: Mutex<Option<(PathBuf, usize, Arc<ReadGate>)>>,
}

impl RuntimeProbe {
    pub fn new(path: &Path, with_files: bool) -> Self {
        let mut options = HostAgentRuntimeOptions::new(path.join("session"), path.join("agent"));
        options.path_access = PathAccess::Host;
        options.agent_dir = Some(path.join("agent"));
        Self {
            host: HostAgentRuntime::new(path, options).unwrap(),
            with_files,
            gate: Mutex::default(),
        }
    }

    pub fn hold_snapshot(&self, path: PathBuf, skip: usize) -> Arc<ReadGate> {
        let gate = Arc::new(ReadGate::default());
        assert!(
            self.gate
                .lock()
                .unwrap()
                .replace((path, skip, gate.clone()))
                .is_none()
        );
        gate
    }
}

#[async_trait]
impl AgentRuntime for RuntimeProbe {
    fn kind(&self) -> RuntimeKind {
        self.host.kind()
    }
    fn cwd(&self) -> &Path {
        self.host.cwd()
    }
    fn logger(&self) -> &dyn Logger {
        self.host.logger()
    }
    fn files(&self) -> Option<&dyn RuntimeFiles> {
        self.with_files.then_some(self)
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        self.host.storage(scope)
    }
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> Result<ExecResult> {
        self.host.exec(command, args, options).await
    }
    async fn shell(&self, command: &str, options: &ShellOptions) -> Result<ExecResult> {
        self.host.shell(command, options).await
    }
    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>> {
        self.host.read_file(path, options).await
    }
    async fn write_file(
        &self,
        path: &Path,
        content: &[u8],
        options: &FileWriteOptions,
    ) -> Result<()> {
        self.host.write_file(path, content, options).await
    }
    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        self.host.list_files(path, options).await
    }
    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()> {
        self.host.mkdir(path, recursive).await
    }
    async fn remove(&self, path: &Path, recursive: bool) -> Result<()> {
        self.host.remove(path, recursive).await
    }
    async fn read_agent_file(&self, path: &Path) -> Result<Vec<u8>> {
        self.host.read_agent_file(path).await
    }
    fn get_environment_variable(&self, name: &str) -> Result<Option<String>> {
        self.host.get_environment_variable(name)
    }
}

#[async_trait]
impl RuntimeFiles for RuntimeProbe {
    async fn inspect(&self, path: &Path) -> Result<RuntimeFileInfo> {
        self.host.inspect(path).await
    }
    async fn canonical_path(&self, path: &Path) -> Result<PathBuf> {
        self.host.canonical_path(path).await
    }
    async fn move_file(&self, source: &Path, target: &Path) -> Result<()> {
        self.host.move_file(source, target).await
    }
    async fn remove_empty_directory(&self, path: &Path) -> Result<()> {
        self.host.remove_empty_directory(path).await
    }
    async fn touch(&self, path: &Path, modified_at: f64) -> Result<()> {
        self.host.touch(path, modified_at).await
    }
    async fn ensure_private_directory(&self, path: &Path, recursive: bool) -> Result<()> {
        self.host.ensure_private_directory(path, recursive).await
    }
    async fn snapshot(&self, path: &Path, max_bytes: usize) -> Result<RuntimeFileSnapshot> {
        let gate = {
            let mut slot = self.gate.lock().unwrap();
            match slot.as_mut() {
                Some((target, remaining, _)) if target == path && *remaining == 0 => {
                    slot.take().map(|(_, _, gate)| gate)
                }
                Some((target, remaining, _)) if target == path => {
                    *remaining -= 1;
                    None
                }
                _ => None,
            }
        };
        let result = self.host.snapshot(path, max_bytes).await;
        if let Some(gate) = gate {
            gate.entered.cancel();
            gate.release.cancelled().await;
            gate.finished.cancel();
        }
        result
    }
    async fn append(
        &self,
        path: &Path,
        content: &[u8],
        expected: Option<&RuntimeFileInfo>,
    ) -> Result<()> {
        self.host.append(path, content, expected).await
    }
}
