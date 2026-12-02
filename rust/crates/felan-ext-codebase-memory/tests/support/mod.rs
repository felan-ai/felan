use async_trait::async_trait;
use felan_extension::{self as ext, services::*, ui::*, *};
use felan_runtime::{self as rt, *};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::Notify;

struct Store {
    root: PathBuf,
    files: Mutex<HashMap<PathBuf, Vec<u8>>>,
}
impl Store {
    fn new(root: String) -> Self {
        Self {
            root: root.into(),
            files: Default::default(),
        }
    }
}
#[async_trait]
impl AgentRuntimeStorage for Store {
    fn root(&self) -> &Path {
        &self.root
    }
    async fn read_file(&self, p: &Path, _: &FileReadOptions) -> rt::Result<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .get(p)
            .cloned()
            .ok_or_else(|| rt::Error::message("Missing"))
    }
    async fn write_file(&self, p: &Path, c: &[u8]) -> rt::Result<()> {
        self.files.lock().unwrap().insert(p.to_owned(), c.to_vec());
        Ok(())
    }
    async fn append_file(&self, p: &Path, c: &[u8]) -> rt::Result<()> {
        self.files
            .lock()
            .unwrap()
            .entry(p.into())
            .or_default()
            .extend(c);
        Ok(())
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
        Ok(vec![])
    }
    async fn mkdir(&self, _: &Path, _: bool) -> rt::Result<()> {
        Ok(())
    }
    async fn remove(&self, p: &Path, _: bool) -> rt::Result<()> {
        self.files.lock().unwrap().retain(|k, _| !k.starts_with(p));
        Ok(())
    }
}

pub struct Runtime {
    cwd: PathBuf,
    kind: RuntimeKind,
    agent: Store,
    session: Store,
    log: Arc<dyn rt::Logger>,
    pub probes: Mutex<VecDeque<Value>>,
    pub exchanges: Mutex<Vec<Value>>,
    pub reached: Notify,
    pub resume: Notify,
    drain: bool,
}
impl Runtime {
    pub fn new(case: &Value) -> Self {
        let spec = &case["spec"];
        let id = spec["id"].as_str().unwrap();
        Self {
            cwd: spec["root"].as_str().unwrap_or("/work/repo").into(),
            kind: if spec["kind"] == "docker" {
                RuntimeKind::Docker
            } else {
                RuntimeKind::Host
            },
            agent: Store::new(format!("/fixture/{id}/agent")),
            session: Store::new(format!("/fixture/{id}/session")),
            log: rt::create_silent_logger(),
            probes: Mutex::new(case["probes"].as_array().unwrap().clone().into()),
            exchanges: Mutex::new(case["exchanges"].as_array().unwrap().clone()),
            reached: Notify::new(),
            resume: Notify::new(),
            drain: id == "drain",
        }
    }
}
#[async_trait]
impl AgentRuntimePrivateRuntime for Runtime {
    async fn ensure_directory(&self, name: &str) -> rt::Result<PathBuf> {
        Ok(Path::new("/tmp").join(name))
    }
}
#[async_trait]
impl AgentRuntime for Runtime {
    fn kind(&self) -> RuntimeKind {
        self.kind
    }
    fn cwd(&self) -> &Path {
        &self.cwd
    }
    fn logger(&self) -> &dyn rt::Logger {
        self.log.as_ref()
    }
    fn private_runtime(&self) -> Option<&dyn AgentRuntimePrivateRuntime> {
        Some(self)
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        match scope {
            StorageScope::Agent => &self.agent,
            StorageScope::Session => &self.session,
        }
    }
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> rt::Result<ExecResult> {
        let mut probes = self.probes.lock().unwrap();
        let probe = probes
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected exec {command} {args:?}"));
        assert_eq!(command, probe["program"].as_str().unwrap());
        assert_eq!(json!(args), probe["args"]);
        assert_eq!(json!(options.cwd), probe["cwd"]);
        assert_eq!(json!(options.max_output_bytes), probe["maxOutputBytes"]);
        assert_eq!(json!(options.timeout), probe["timeout"]);
        Ok(serde_json::from_value(probe["result"].clone()).unwrap())
    }
    async fn shell(&self, command: &str, opts: &ShellOptions) -> rt::Result<ExecResult> {
        let reply = {
            let mut list = self.exchanges.lock().unwrap();
            let index = list
                .iter()
                .position(|v| v["command"] == command)
                .unwrap_or_else(|| panic!("unexpected shell: {command}; remaining: {list:?}"));
            list.remove(index)
        };
        assert_eq!(json!(opts.env), reply["env"]);
        assert_eq!(json!(opts.exec.cwd), reply["cwd"]);
        assert_eq!(json!(opts.exec.max_output_bytes), reply["maxOutputBytes"]);
        assert_eq!(opts.shell_flavor, ShellFlavor::Posix);
        if reply["timeout"] == "grep-budget" {
            assert!(opts.exec.timeout.is_some_and(|t| (1..=1500).contains(&t)));
        } else {
            assert_eq!(json!(opts.exec.timeout), reply["timeout"]);
        }
        if self.drain && command.contains("'index_repository'") {
            self.reached.notify_one();
            self.resume.notified().await;
        }
        Ok(serde_json::from_value(reply["result"].clone()).unwrap())
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> rt::Result<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> rt::Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> rt::Result<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> rt::Result<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> rt::Result<Option<String>> {
        Ok(None)
    }
}
#[derive(Default)]
pub struct Host {
    pub events: Mutex<Vec<Value>>,
    pub clears: Notify,
    pub lifetime: Mutex<Option<Arc<dyn RuntimeLifecycle>>>,
    pub releases: Arc<AtomicUsize>,
    pub installs: Mutex<Vec<String>>,
    pub outcome: String,
}
impl Host {
    fn notify_text(&self, l: UiStatusSeverity, s: &str) {
        self.events.lock().unwrap().push(json!(["notify", l, s]));
    }
}
#[async_trait]
impl ContextUi for Host {
    fn present(&self, c: PresentationChange<'_>) -> ext::Result<()> {
        match c {
            PresentationChange::Status(id, v) => {
                self.events.lock().unwrap().push(json!(["status", id, v]));
                if v.is_none() {
                    self.clears.notify_one();
                }
            }
            PresentationChange::Notify(l, s) => self.notify_text(l, s),
            _ => unreachable!(),
        }
        Ok(())
    }
    fn tools_expanded(&self) -> ext::Result<bool> {
        unreachable!()
    }
    async fn dialog(&self, _: Dialog, _: RequestOptions) -> ext::Result<Option<DialogAnswer>> {
        unreachable!()
    }
}
#[async_trait]
impl ExtensionUi for Host {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, l: UiStatusSeverity, s: &str) -> ext::Result<()> {
        self.notify_text(l, s);
        Ok(())
    }
    async fn status(&self, _: UiStatus) -> ext::Result<()> {
        unreachable!()
    }
    async fn remove_status(&self, _: &str) -> ext::Result<()> {
        unreachable!()
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> ext::Result<UiRequestResult> {
        unreachable!()
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> ext::Result<Arc<dyn ElementHandle>> {
        unreachable!()
    }
}
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn send_message(&self, _: hooks::CustomMessage, _: MessageOptions) -> ext::Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> ext::Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> ext::Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> ext::Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: felan_models::Model, _: bool) -> ext::Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> ext::Result<()> {
        unreachable!()
    }
}
impl RuntimeLifetime for Host {
    fn register(&self, l: Arc<dyn RuntimeLifecycle>) -> ext::Result<automation::Release> {
        self.lifetime.lock().unwrap().replace(l);
        let count = self.releases.clone();
        Ok(Box::new(move || {
            count.fetch_add(1, Ordering::AcqRel);
        }))
    }
}
#[async_trait]
impl RuntimeDependenciesService for Host {
    async fn install(&self, id: &str, _: Option<&CancellationToken>) -> ext::Result<InstallResult> {
        self.installs.lock().unwrap().push(id.into());
        Ok(match self.outcome.as_str() {
            "installed" => InstallResult::Installed,
            "cancelled" => InstallResult::Cancelled("fixture setup reply".into()),
            "unavailable" => InstallResult::Unavailable("fixture setup reply".into()),
            _ => unreachable!(),
        })
    }
}
