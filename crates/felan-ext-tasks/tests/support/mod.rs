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
use tempfile::TempDir;
use tokio::sync::Notify;
pub struct Runtime {
    pub dir: Arc<TempDir>,
    storage: LocalRuntimeStorage,
    logger: Arc<dyn Logger>,
    pub published: Mutex<Vec<Value>>,
    pub pause_write: AtomicBool,
    pub entered: Notify,
    pub resume: Notify,
}
impl Runtime {
    pub fn new() -> Arc<Self> {
        Self::at(Arc::new(
            tempfile::Builder::new()
                .prefix("felan-task-test-")
                .tempdir_in("/tmp")
                .unwrap(),
        ))
    }
    pub fn at(dir: Arc<TempDir>) -> Arc<Self> {
        Arc::new(Self {
            storage: create_local_runtime_storage(dir.path()),
            dir,
            logger: create_silent_logger(),
            published: Default::default(),
            pause_write: false.into(),
            entered: Notify::new(),
            resume: Notify::new(),
        })
    }
}
impl AgentRuntimeTasks for Runtime {
    fn changed(&self, tasks: &[AgentRuntimeTask]) {
        self.published
            .lock()
            .unwrap()
            .push(serde_json::to_value(tasks).unwrap())
    }
}
#[async_trait]
impl AgentRuntimeStorage for Runtime {
    fn root(&self) -> &Path {
        self.storage.root()
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> Result<Vec<u8>> {
        self.storage.read_file(p, o).await
    }
    async fn mkdir(&self, p: &Path, r: bool) -> Result<()> {
        self.storage.mkdir(p, r).await
    }
    async fn write_file(&self, p: &Path, v: &[u8]) -> Result<()> {
        if self.pause_write.swap(false, Ordering::SeqCst) {
            self.entered.notify_one();
            self.resume.notified().await;
        }
        self.storage.write_file(p, v).await
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> Result<()> {
        unreachable!()
    }
}
#[async_trait]
impl AgentRuntime for Runtime {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        self.dir.path()
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        assert_eq!(scope, StorageScope::Session);
        self
    }
    fn tasks(&self) -> Option<&dyn AgentRuntimeTasks> {
        Some(self)
    }
    fn logger(&self) -> &dyn Logger {
        &*self.logger
    }
    async fn exec(&self, _: &str, _: &[String], _: &ExecOptions) -> Result<ExecResult> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> Result<ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> Result<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> Result<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> Result<Option<String>> {
        unreachable!()
    }
}
