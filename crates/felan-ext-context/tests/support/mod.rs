use async_trait::async_trait;
use felan_extension::{
    ExtensionContext, HostActions, MessageOptions,
    hooks::CustomMessage,
    ui::{ContextUi, Dialog, DialogAnswer, PresentationChange, RequestOptions},
};
use felan_models::Model;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, ExecOptions, ExecResult, FileReadOptions, FileWriteOptions,
    HostAgentRuntime, HostAgentRuntimeOptions, ListFilesOptions, Logger, LoggerLevel,
    LoggerOptions, RuntimeKind, ShellOptions, StorageScope, create_logger,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub struct Trace {
    pub reads: Vec<Value>,
    pub statuses: Vec<Value>,
    pub notifications: Vec<Value>,
    pub stderr: Vec<Value>,
}

pub struct Host {
    pub trace: Arc<Mutex<Trace>>,
    runtime: HostAgentRuntime,
}

impl Host {
    pub fn new(root: &Path) -> Arc<Self> {
        let trace: Arc<Mutex<Trace>> = Default::default();
        let mut options = HostAgentRuntimeOptions::new(root.join("session"), root.join("agent"));
        std::fs::create_dir(&options.session_storage_root).unwrap();
        std::fs::create_dir(&options.agent_storage_root).unwrap();
        options.logger = Some(create_logger(LoggerOptions {
            destination: Some(Arc::new({
                let trace = trace.clone();
                move |record| {
                    assert_eq!(record.level, LoggerLevel::Error);
                    trace.lock().unwrap().stderr.push(json!(record.msg));
                    Ok(())
                }
            })),
            ..Default::default()
        }));
        Arc::new(Self {
            trace,
            runtime: HostAgentRuntime::new(root.join("workspace"), options).unwrap(),
        })
    }
}

#[async_trait]
impl AgentRuntime for Host {
    fn cwd(&self) -> &Path {
        self.runtime.cwd()
    }
    fn kind(&self) -> RuntimeKind {
        self.runtime.kind()
    }
    fn logger(&self) -> &dyn Logger {
        self.runtime.logger()
    }
    async fn read_file(
        &self,
        path: &Path,
        opts: &FileReadOptions,
    ) -> felan_runtime::Result<Vec<u8>> {
        self.trace.lock().unwrap().reads.push(json!(path));
        self.runtime.read_file(path, opts).await
    }
    fn storage(&self, _: StorageScope) -> &dyn AgentRuntimeStorage {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> felan_runtime::Result<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(
        &self,
        _: &Path,
        _: &[u8],
        _: &FileWriteOptions,
    ) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn list_files(
        &self,
        _: &Path,
        _: &ListFilesOptions,
    ) -> felan_runtime::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> felan_runtime::Result<()> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> felan_runtime::Result<Option<String>> {
        unreachable!()
    }
    async fn exec(
        &self,
        _: &str,
        _: &[String],
        _: &ExecOptions,
    ) -> felan_runtime::Result<ExecResult> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> felan_runtime::Result<ExecResult> {
        unreachable!()
    }
}

#[async_trait]
impl ContextUi for Host {
    fn present(&self, change: PresentationChange<'_>) -> felan_extension::Result<()> {
        let mut trace = self.trace.lock().unwrap();
        match change {
            PresentationChange::Status(key, value) => trace.statuses.push(json!([key, value])),
            PresentationChange::Notify(level, message) => {
                trace.notifications.push(json!([message, level]));
            }
            _ => unreachable!(),
        }
        Ok(())
    }
    fn tools_expanded(&self) -> felan_extension::Result<bool> {
        unreachable!()
    }
    async fn dialog(
        &self,
        _: Dialog,
        _: RequestOptions,
    ) -> felan_extension::Result<Option<DialogAnswer>> {
        unreachable!()
    }
}

#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        unreachable!()
    }
    fn refresh_tools(&self) -> felan_extension::Result<()> {
        Ok(())
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> felan_extension::Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> felan_extension::Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> felan_extension::Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> felan_extension::Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> felan_extension::Result<()> {
        unreachable!()
    }
}
