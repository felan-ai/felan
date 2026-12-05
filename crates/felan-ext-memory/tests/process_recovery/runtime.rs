use std::path::{Path, PathBuf};

use async_trait::async_trait;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, ExecOptions, ExecResult, FileReadOptions, FileWriteOptions,
    HostAgentRuntime, ListFilesOptions, Logger, Result, RuntimeFileInfo, RuntimeFileSnapshot,
    RuntimeFiles, RuntimeKind, ShellOptions, StorageScope,
};

pub(super) struct CrashRuntime {
    pub host: HostAgentRuntime,
    pub boundary: String,
}

#[async_trait]
impl AgentRuntime for CrashRuntime {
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
        Some(self)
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
impl RuntimeFiles for CrashRuntime {
    async fn inspect(&self, path: &Path) -> Result<RuntimeFileInfo> {
        self.host.inspect(path).await
    }
    async fn canonical_path(&self, path: &Path) -> Result<PathBuf> {
        self.host.canonical_path(path).await
    }
    async fn move_file(&self, source: &Path, target: &Path) -> Result<()> {
        self.host.move_file(source, target).await?;
        let field = match (
            self.boundary.as_str(),
            target.file_name().and_then(|name| name.to_str()),
        ) {
            ("before-ack", Some("commit.json")) => "phase",
            ("after-ack", Some("state.json")) => "processed",
            _ => return Ok(()),
        };
        let bytes = self
            .host
            .read_file(target, &FileReadOptions::default())
            .await?;
        let data = felan_json::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
        if (field == "phase" && data[field] == "published")
            || (field == "processed"
                && data[field]
                    .as_object()
                    .is_some_and(|records| !records.is_empty()))
        {
            super::stop_at_boundary().await;
        }
        Ok(())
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
        self.host.snapshot(path, max_bytes).await
    }
    async fn append(
        &self,
        path: &Path,
        content: &[u8],
        expected: Option<&RuntimeFileInfo>,
    ) -> Result<()> {
        self.host.append(path, content, expected).await?;
        if self.boundary == "between-turns"
            && path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            && std::str::from_utf8(content).unwrap().lines().any(|line| {
                let entry = felan_json::parse(line).unwrap();
                entry["type"] == "message"
                    && entry["message"]["content"][0]["text"] == super::FIRST_TURN
            })
        {
            super::stop_at_boundary().await;
        }
        Ok(())
    }
}
