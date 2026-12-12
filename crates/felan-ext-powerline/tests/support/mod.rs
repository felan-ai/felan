use async_trait::async_trait;
use felan_runtime::*;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
pub struct Runtime {
    logger: Arc<dyn Logger>,
    host: Host,
    pub count: AtomicUsize,
    pub hold: bool,
    pub release: tokio::sync::Notify,
    pub all_calls_finished: tokio::sync::Notify,
    pub signal: std::sync::Mutex<Option<CancellationToken>>,
    commands: Vec<Value>,
    pub changed: Arc<tokio::sync::Notify>,
}
impl Runtime {
    pub fn new(commands: Vec<Value>, changed: Arc<tokio::sync::Notify>) -> Self {
        Self {
            logger: create_silent_logger(),
            host: Host {
                name: "fixture".into(),
                version: "1.2.3".into(),
            },
            count: 0.into(),
            hold: false,
            release: Default::default(),
            all_calls_finished: Default::default(),
            signal: Default::default(),
            commands,
            changed,
        }
    }
}
#[async_trait]
impl AgentRuntime for Runtime {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Daytona
    }
    fn cwd(&self) -> &Path {
        Path::new("/fixture")
    }
    fn host(&self) -> Option<&Host> {
        Some(&self.host)
    }
    fn logger(&self) -> &dyn Logger {
        self.logger.as_ref()
    }
    fn storage(&self, _: StorageScope) -> &dyn AgentRuntimeStorage {
        unreachable!()
    }
    async fn exec(&self, cmd: &str, args: &[String], opt: &ExecOptions) -> Result<ExecResult> {
        let i = self.count.fetch_add(1, Ordering::SeqCst);
        let call = &self.commands[i];
        assert_eq!(
            json!([cmd, args, opt.cwd, opt.timeout, opt.signal.is_some()]),
            json!(&call.as_array().unwrap()[..5])
        );
        *self.signal.lock().unwrap() = opt.signal.clone();
        self.changed.notify_one();
        if self.hold {
            self.release.notified().await;
        }
        if i + 1 == self.commands.len() {
            self.all_calls_finished.notify_one();
        }
        let failure = call.get(6).and_then(Value::as_str);
        if failure == Some("throw") {
            return Err(Error::message("git unavailable"));
        }
        Ok(ExecResult {
            code: i32::from(failure == Some("fail")),
            killed: failure == Some("kill"),
            stderr: String::new(),
            stdout: call[5].as_str().unwrap().into(),
            truncated: None,
        })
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
    async fn shell(&self, _: &str, _: &ShellOptions) -> Result<ExecResult> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> Result<Option<String>> {
        unreachable!()
    }
}
