use async_trait::async_trait;
use felan_runtime::*;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
#[derive(Default)]
pub(super) struct WriteGate {
    pub started: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}

pub(super) struct Runtime {
    pub host: HostAgentRuntime,
    pub faults: Value,
    pub writes: Mutex<Vec<(PathBuf, bool)>>,
    pub mkdir_called: AtomicBool,
    pub write_gate: Option<Arc<WriteGate>>,
}
#[async_trait]
impl AgentRuntime for Runtime {
    fn cwd(&self) -> &Path {
        self.host.cwd()
    }
    fn kind(&self) -> RuntimeKind {
        self.host.kind()
    }
    fn logger(&self) -> &dyn Logger {
        self.host.logger()
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        self.host.storage(scope)
    }
    async fn exec(&self, _: &str, _: &[String], _: &ExecOptions) -> Result<ExecResult> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> Result<ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> Result<Vec<u8>> {
        self.host.read_file(p, o).await
    }
    async fn write_file(&self, p: &Path, b: &[u8], o: &FileWriteOptions) -> Result<()> {
        self.writes.lock().unwrap().push((p.into(), o.exclusive));
        if p.to_str() == self.faults["write"].as_str() {
            return Err(Error::message("fixture write failed"));
        }
        if let Some(gate) = &self.write_gate {
            gate.started.notify_one();
            gate.release.notified().await;
        }
        self.host.write_file(p, b, o).await
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, p: &Path, r: bool) -> Result<()> {
        self.mkdir_called.store(true, Ordering::Relaxed);
        self.host.mkdir(p, r).await
    }
    async fn remove(&self, p: &Path, r: bool) -> Result<()> {
        if self.faults["remove"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| v.as_str() == p.to_str())
        {
            return Err(Error::message("fixture remove failed"));
        }
        self.host.remove(p, r).await
    }
    async fn read_agent_file(&self, _: &Path) -> Result<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> Result<Option<String>> {
        unreachable!()
    }
}
