#![cfg(unix)]

use async_trait::async_trait;
use felan_ext_claude_code::ClaudeCodeExtension;
use felan_extension::{
    Binding, Extension, ExtensionContext, HostActions, MessageOptions, Result, Runner,
    config::ConfigOverride,
    hooks::{self, CustomMessage},
    ui::*,
};
use felan_models::{Model, ModelRegistry};
use felan_runtime as rt;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

struct Actions;
#[async_trait]
impl HostActions for Actions {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}

struct Notices {
    root: String,
    data: Mutex<Vec<Value>>,
}
#[async_trait]
impl ExtensionUi for Notices {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, level: UiStatusSeverity, text: &str) -> Result<()> {
        self.data
            .lock()
            .unwrap()
            .push(json!({"text":text.replace(&self.root,"$fixture"),"level":level}));
        Ok(())
    }
    async fn status(&self, _: UiStatus) -> Result<()> {
        unreachable!()
    }
    async fn remove_status(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        unreachable!()
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        unreachable!()
    }
}

struct Runtime(rt::RuntimeKind, rt::HostAgentRuntime);
#[async_trait]
impl rt::AgentRuntime for Runtime {
    fn kind(&self) -> rt::RuntimeKind {
        self.0
    }
    fn cwd(&self) -> &Path {
        self.1.cwd()
    }
    fn logger(&self) -> &dyn rt::Logger {
        self.1.logger()
    }
    fn storage(&self, scope: rt::StorageScope) -> &dyn rt::AgentRuntimeStorage {
        self.1.storage(scope)
    }
    async fn exec(&self, _: &str, _: &[String], _: &rt::ExecOptions) -> rt::Result<rt::ExecResult> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &rt::ShellOptions) -> rt::Result<rt::ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, _: &Path, _: &rt::FileReadOptions) -> rt::Result<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &rt::FileWriteOptions) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &rt::ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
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
        unreachable!()
    }
}

fn fixture(root: &Path, input: &Value, log: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let name = input["path"].as_str().unwrap();
    if name == "absent" {
        return root.join(name);
    }
    let node = std::env::split_paths(&std::env::var_os("PATH").expect("Node on PATH"))
        .map(|dir| dir.join("node"))
        .find(|path| path.is_absolute() && path.is_file())
        .expect("Node on PATH");
    let path = root.join(name);
    let q = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let f = |key: &str, default| q(input[key].as_str().unwrap_or(default));
    let source = format!(
        "#!/bin/sh\nFAKE_CLAUDE_RECORD={} FAKE_CLAUDE_MODE={} FAKE_CLAUDE_REJECT_FLAG={} FAKE_CLAUDE_VERSION={} exec {} {} \"$@\"\n",
        q(log.to_str().unwrap()),
        f("mode", ""),
        f("reject", ""),
        f("version", "2.1.332"),
        q(node.to_str().unwrap()),
        q(root.join("fake-claude.mjs").to_str().unwrap())
    );
    fs::write(&path, source).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn original_cli_activation_matrix() {
    let expected = felan_json::parse(include_str!("cli-activation.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("fake-claude.mjs"),
        include_bytes!("fake-claude.mjs"),
    )
    .unwrap();
    let agent = root.join("agent");
    fs::create_dir(&agent).unwrap();
    let extension = ClaudeCodeExtension::default();
    assert!(extension.service_requirements().optional.is_empty());
    for case in expected.as_array().unwrap() {
        let input = &case["input"];
        let name = input["name"].as_str().unwrap();
        let log_path = root.join(format!("{name}.jsonl"));
        let configured = fixture(root, input, &log_path);
        let logs = Arc::new(Mutex::new(Vec::new()));
        let log_sink = logs.clone();
        let mut options = rt::HostAgentRuntimeOptions::new(root.join("session"), &agent);
        options.logger = Some(rt::create_logger(rt::LoggerOptions {
            level: rt::LoggerLevel::Debug,
            destination: Some(Arc::new(move |row| {
                log_sink
                    .lock()
                    .unwrap()
                    .push(json!({"level":row.level,"message":row.msg}));
                Ok(())
            })),
            ..Default::default()
        }));
        let runtime: Arc<dyn rt::AgentRuntime> = Arc::new(Runtime(
            if input["kind"] == "docker" {
                rt::RuntimeKind::Docker
            } else {
                rt::RuntimeKind::Host
            },
            rt::HostAgentRuntime::new(root, options).unwrap(),
        ));
        let notices = Arc::new(Notices {
            root: root.to_str().unwrap().into(),
            data: Mutex::new(Vec::new()),
        });
        let mut binding = Binding::new(runtime.clone(), Arc::new(Actions));
        binding.ui = notices.clone();
        let config = ConfigOverride {
            extension_id: "claude-code".into(),
            source: "fixture".into(),
            values: [("pathToClaudeCodeExecutable".into(), json!(configured))]
                .into_iter()
                .collect(),
        };
        let mut runner = Runner::default();
        runner.load(&extension, &[config], binding).await.unwrap();
        let commands = runner.commands();
        assert_eq!(commands.len(), 1);
        (commands[0].command.handler)("status", &Default::default())
            .await
            .unwrap();
        let registry = runner.model_registry(Arc::new(ModelRegistry::load(&agent)));
        let models = registry
            .get_all()
            .into_iter()
            .filter(|m| m.provider == "claude-code")
            .map(|m| m.id)
            .collect::<Vec<_>>();
        let providers = if models.is_empty() {
            json!([])
        } else {
            json!([{"name":"claude-code","models":models}])
        };
        assert_eq!(
            providers,
            case["providers"],
            "{name}: provider; logs: {:?}",
            *logs.lock().unwrap()
        );
        let registered = !models.is_empty();
        let mut worker = Runner::default();
        worker
            .load(
                &extension.worker_for(&runtime),
                &[],
                Binding::new(runtime.clone(), Arc::new(Actions)),
            )
            .await
            .unwrap();
        assert_eq!(
            worker.has_handlers::<hooks::SessionStart>(),
            registered,
            "{name}: worker"
        );
        assert!(worker.commands().is_empty());
        assert_eq!(
            runner.has_handlers::<hooks::SessionBeforeCompact>(),
            registered,
            "{name}: hooks"
        );
        let mkdirs = case["mkdirs"].as_array().unwrap();
        assert_eq!(
            runtime
                .storage(rt::StorageScope::Agent)
                .root()
                .join("claude-code/workspace")
                .is_dir(),
            !mkdirs.is_empty(),
            "{name}: workspace"
        );
        let probes = fs::read_to_string(log_path)
            .unwrap_or_default()
            .lines()
            .map(|line| felan_json::parse(line).unwrap())
            .filter(|row| {
                row["args"]
                    .as_array()
                    .is_some_and(|args| args.iter().any(|arg| arg == "--print"))
            })
            .count();
        assert_eq!(json!(probes), case["probes"], "{name}: probes");
        assert_eq!(json!(*logs.lock().unwrap()), case["logs"], "{name}: logs");
        assert_eq!(
            json!(*notices.data.lock().unwrap()),
            case["notifications"],
            "{name}: status"
        );
    }
}
