#![cfg(unix)]
use async_trait::async_trait;
use felan_ext_claude_code::ClaudeCodeExtension;
use felan_extension::{
    Binding, ExtensionContext, HostActions, LoadResult, MessageOptions, Result, Runner,
    hooks::{self, CustomMessage},
};
use felan_models::{Context, Model, ModelRegistry, StreamFn, StreamOptions};
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use futures::StreamExt;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, sync::Arc, time::Duration};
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
fn node() -> bool {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("Skipping Claude helper replay: Node is unavailable");
        false
    } else {
        true
    }
}
fn read(path: &Path) -> Value {
    felan_json::parse(&fs::read_to_string(path).unwrap()).unwrap()
}
fn seed(dir: &Path) {
    let lock = felan_json::parse(include_str!("../src/agent-sdk-package-lock.json")).unwrap();
    let mut deps = lock["packages"][""]["dependencies"]
        .as_object()
        .unwrap()
        .clone();
    let platform = format!(
        "@anthropic-ai/claude-agent-sdk-{}-{}{}",
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        },
        if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        },
        if cfg!(target_env = "musl") {
            "-musl"
        } else {
            ""
        }
    );
    deps.insert(platform.clone(), json!("0.3.322"));
    for (n, v) in deps {
        let p = dir.join("node_modules").join(&n);
        fs::create_dir_all(&p).unwrap();
        fs::write(
            p.join("package.json"),
            felan_json::to_string(&json!({"version":v})),
        )
        .unwrap();
        if n == platform {
            fs::write(p.join("claude"), []).unwrap();
        }
    }
}
fn install(agent: &Path) {
    let dir = agent.join("claude-code/agent-sdk-0.3.322");
    seed(&dir);
    fs::write(
        dir.join("recovery-sdk.mjs"),
        include_bytes!("recovery-sdk.mjs"),
    )
    .unwrap();
    fs::write(dir.join("live-sdk.mjs"), include_bytes!("live-sdk.mjs")).unwrap();
    fs::write(dir.join("records.mjs"), include_bytes!("records.mjs")).unwrap();
    fs::write(
        dir.join("felan-claude-agent-sdk.mjs"),
        include_bytes!("fake-sdk.mjs"),
    )
    .unwrap();
}
#[tokio::test]
async fn original_provider_through_stdio() {
    if !node() {
        return;
    }
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path();
    let agent = root.join("agent");
    install(&agent);
    let runtime = HostAgentRuntime::new(
        root,
        HostAgentRuntimeOptions::new(root.join("session"), &agent),
    )
    .unwrap();
    let runtime: Arc<dyn felan_runtime::AgentRuntime> = Arc::new(runtime);
    let extension = ClaudeCodeExtension::default();
    let mut worker = Runner::default();
    worker
        .load(
            &extension.worker_for(&runtime),
            &[],
            Binding::new(runtime.clone(), Arc::new(Actions)),
        )
        .await
        .unwrap();
    assert!(!worker.has_handlers::<hooks::SessionStart>());
    let mut runner = Runner::default();
    assert!(matches!(
        runner
            .load(
                &extension,
                &[],
                Binding::new(runtime.clone(), Arc::new(Actions))
            )
            .await
            .unwrap(),
        LoadResult::Loaded
    ));
    let mut worker = Runner::default();
    worker
        .load(
            &extension.worker_for(&runtime),
            &[],
            Binding::new(runtime.clone(), Arc::new(Actions)),
        )
        .await
        .unwrap();
    assert!(worker.has_handlers::<hooks::SessionStart>());
    assert!(worker.commands().is_empty());
    let registry = runner.model_registry(Arc::new(ModelRegistry::load(&agent)));
    let model = registry
        .find("claude-code", "claude-haiku-4-5")
        .expect("scripted model");
    assert_eq!(
        registry
            .get_api_key_and_headers(&model, &Default::default())
            .await
            .unwrap()
            .api_key
            .as_deref(),
        Some("not-used")
    );
    assert!(runner.tools().is_empty());
    assert_eq!(runner.commands().len(), 1);
    let mut hooks = vec![];
    macro_rules! check {($($h:ident),*)=>{$(if runner.has_handlers::<hooks::$h>(){hooks.push(<hooks::$h as hooks::Hook>::NAME);})*};}
    check!(
        SessionStart,
        SessionBeforeCompact,
        SessionBeforeTree,
        BeforeAgentStart,
        AgentStart,
        TurnStart,
        SessionShutdown,
        ModelSelect,
        SessionCompact,
        SessionTree
    );
    assert_eq!(
        json!(hooks),
        felan_json::parse(include_str!("provider-cases.json")).unwrap()[0]["hooks"]
    );
    for c in felan_json::parse(include_str!("streams.json"))
        .unwrap()
        .as_array()
        .unwrap()
    {
        let name = c["name"].as_str().unwrap();
        let msgs = if let Some(fixture) = c["fixture"].as_str() {
            let p = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../packages/ext-claude-code/test/upstream/fixtures/sdk-streams")
                .join(format!("{fixture}.jsonl"));
            json!(
                fs::read_to_string(p)
                    .unwrap()
                    .lines()
                    .map(|l| felan_json::parse(l).unwrap())
                    .collect::<Vec<_>>()
            )
        } else {
            c["messages"].clone()
        };
        fs::write(root.join("messages.json"), felan_json::to_string(&msgs)).unwrap();
        let ctx: Context = serde_json::from_value(c["context"].clone()).unwrap();
        let mut o: StreamOptions = serde_json::from_value(c["options"].clone()).unwrap();
        let responses = Arc::new(std::sync::Mutex::new(vec![]));
        let sink = responses.clone();
        let reject = name == "callback-error";
        o.on_response = Some(Arc::new(move |status, headers, model| {
            sink.lock()
                .unwrap()
                .push(json!({"response":{"status":status,"headers":headers},"model":model.id}));
            Box::pin(async move {
                if reject {
                    Err("consumer bug".into())
                } else {
                    Ok(())
                }
            })
        }));
        let id = o.session_id.clone().unwrap();
        if let Some(capture) = c.get("capture") {
            let opts = serde_json::from_value(capture.clone()).unwrap();
            let key = ctx.system_prompt.clone().unwrap();
            let mut event = hooks::BeforeAgentStart::new(
                hooks::Trigger::User {
                    prompt: "question".into(),
                    images: None,
                },
                opts,
                Arc::new(move |_| Ok(key.clone())),
            );
            assert!(
                runner
                    .before_agent_start(&mut event, &ExtensionContext::default())
                    .await
                    .is_empty()
            );
        }
        let mut stream = registry.stream(&model, &ctx, o).unwrap();
        let (events, msg) = tokio::time::timeout(Duration::from_secs(30), async {
            let mut events = vec![];
            while let Some(e) = stream.next().await {
                let mut v = json!(e);
                let o = v.as_object_mut().unwrap();
                for k in ["partial", "error", "message"] {
                    o.remove(k);
                }
                events.push(v);
            }
            let mut msg = json!(stream.result().await.unwrap());
            msg.as_object_mut().unwrap().remove("timestamp");
            assert!(
                msg.as_object_mut()
                    .unwrap()
                    .remove("durationMs")
                    .is_some_and(|v| v.is_u64())
            );
            (
                events,
                felan_json::parse(&felan_json::to_string(&msg)).unwrap(),
            )
        })
        .await
        .expect("Claude helper reply");
        assert_eq!(msg, c["result"], "{name} final");
        assert_eq!(json!(events), c["events"], "{name} events");
        assert_eq!(
            json!(*responses.lock().unwrap()),
            c["responses"],
            "{name} onResponse"
        );
        assert_eq!(
            read(&root.join("sdk-request.json")),
            c["request"],
            "{name} SDK options and prompt"
        );
        runner
            .notify(
                &mut hooks::SessionShutdown {
                    reason: hooks::ShutdownReason::Quit,
                    target_session_file: None,
                },
                &ExtensionContext {
                    session_id: id,
                    ..Default::default()
                },
            )
            .await;
    }
    fs::write(root.join("live-script"), []).unwrap();
    let ctx = ExtensionContext {
        session_id: "checked-session".into(),
        cwd: root.to_string_lossy().into(),
        ..Default::default()
    };
    worker
        .notify(
            &mut hooks::SessionStart {
                reason: hooks::StartReason::New,
                previous_session_file: None,
            },
            &ctx,
        )
        .await;
    let case = felan_json::parse(include_str!("live.json")).unwrap();
    for turn in case["turns"].as_array().unwrap() {
        let c: Context = serde_json::from_value(turn["context"].clone()).unwrap();
        let o = serde_json::from_value(turn["opts"].clone()).unwrap();
        let mut result = json!(
            tokio::time::timeout(Duration::from_secs(30), registry.complete(&model, &c, o))
                .await
                .expect("live turn reply")
                .unwrap()
        );
        result.as_object_mut().unwrap().remove("timestamp");
        result.as_object_mut().unwrap().remove("durationMs");
        assert_eq!(
            felan_json::parse(&felan_json::to_string(&result)).unwrap(),
            turn["result"]
        );
    }
    worker
        .notify(
            &mut hooks::SessionShutdown {
                reason: hooks::ShutdownReason::Quit,
                target_session_file: None,
            },
            &ctx,
        )
        .await;
    let trace = fs::read_to_string(root.join("live-trace")).unwrap();
    assert_eq!(
        json!(
            trace
                .lines()
                .map(|l| felan_json::parse(l).unwrap())
                .collect::<Vec<_>>()
        ),
        case["trace"]
    );
    for case in felan_json::parse(include_str!("recovery.json"))
        .unwrap()
        .as_array()
        .unwrap()
    {
        let name = case["name"].as_str().unwrap();
        let cwd = root.join(name);
        fs::create_dir(&cwd).unwrap();
        let ctx = ExtensionContext {
            session_id: format!("recovery-{name}"),
            cwd: cwd.to_string_lossy().into(),
            ..Default::default()
        };
        worker
            .notify(
                &mut hooks::SessionStart {
                    reason: hooks::StartReason::New,
                    previous_session_file: None,
                },
                &ctx,
            )
            .await;
        fs::write(root.join("recovery-script"), name).unwrap();
        fs::write(root.join("recovery-trace"), []).unwrap();
        for turn in case["turns"].as_array().unwrap() {
            let c = serde_json::from_value(turn["context"].clone()).unwrap();
            let o: StreamOptions = serde_json::from_value(turn["opts"].clone()).unwrap();
            let cancel = o.signal.clone();
            let mut stream = registry.stream(&model, &c, o).unwrap();
            let (events, result) = tokio::time::timeout(Duration::from_secs(30), async {
                let mut events = vec![];
                while let Some(event) = stream.next().await {
                    let mut event = json!(event);
                    for key in ["partial", "error", "message"] {
                        event.as_object_mut().unwrap().remove(key);
                    }
                    if turn["abort"] == true && event["type"] == "text_delta" {
                        cancel.cancel();
                    }
                    events.push(event);
                }
                let mut result = json!(stream.result().await.unwrap());
                result.as_object_mut().unwrap().remove("timestamp");
                result.as_object_mut().unwrap().remove("durationMs");
                (
                    json!(events),
                    felan_json::parse(&felan_json::to_string(&result)).unwrap(),
                )
            })
            .await
            .unwrap_or_else(|_| panic!("{name} helper timed out"));
            assert_eq!(events, turn["events"], "{name} events");
            let mut expected = turn["result"].clone();
            if turn["abort"] == true {
                // The Pi bridge leaves its SDK block index on an unfinished text block.
                assert_eq!(
                    expected["content"][0]
                        .as_object_mut()
                        .unwrap()
                        .remove("index"),
                    Some(json!(0))
                );
            }
            assert_eq!(result, expected, "{name} result");
        }
        worker
            .notify(
                &mut hooks::SessionShutdown {
                    reason: hooks::ShutdownReason::Quit,
                    target_session_file: None,
                },
                &ctx,
            )
            .await;
        let rows: Vec<_> = fs::read_to_string(root.join("recovery-trace"))
            .unwrap()
            .lines()
            .map(|l| felan_json::parse(l).unwrap())
            .collect();
        assert_eq!(json!(rows), case["trace"], "{name} trace");
    }
}

struct FakeNpm<'a> {
    runtime: HostAgentRuntime,
    scenario: &'a str,
    calls: std::sync::Mutex<Vec<Value>>,
}
use felan_runtime as rt;
use std::path::PathBuf;
#[async_trait]
impl rt::AgentRuntime for FakeNpm<'_> {
    fn kind(&self) -> rt::RuntimeKind {
        rt::RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        self.runtime.cwd()
    }
    fn logger(&self) -> &dyn rt::Logger {
        self.runtime.logger()
    }
    fn files(&self) -> Option<&dyn rt::RuntimeFiles> {
        self.runtime.files()
    }
    fn storage(&self, scope: rt::StorageScope) -> &dyn rt::AgentRuntimeStorage {
        self.runtime.storage(scope)
    }
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        opts: &rt::ExecOptions,
    ) -> rt::Result<rt::ExecResult> {
        let cwd = opts.cwd.as_ref().unwrap();
        let rel = if cwd == self.cwd() {
            "workspace"
        } else {
            assert!(
                cwd.starts_with(
                    self.storage(rt::StorageScope::Agent)
                        .root()
                        .join("claude-code")
                )
            );
            assert!(
                cwd.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("agent-sdk-0.3.322.staging-")
            );
            "staging"
        };
        self.calls
            .lock()
            .unwrap()
            .push(json!({"command":command,"args":args,"cwd":rel,"timeout":opts.timeout}));
        let failure = self.scenario == "no-npm" || self.scenario == "ci-fails" && args[0] == "ci";
        if !failure && args[0] == "ci" {
            assert_eq!(
                fs::read(cwd.join("package-lock.json")).unwrap(),
                include_bytes!("../src/agent-sdk-package-lock.json")
            );
            seed(cwd);
        }
        Ok(rt::ExecResult {
            code: if failure { 1 } else { 0 },
            stderr: "\x1b[33mOffline\x1b[0m\nfixture".into(),
            stdout: "".into(),
            killed: false,
            truncated: None,
        })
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
        Ok(None)
    }
}
#[tokio::test]
async fn original_managed_install_matrix() {
    for case in felan_json::parse(include_str!("managed.json"))
        .unwrap()
        .as_array()
        .unwrap()
    {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let root = temp.path();
        let agent = root.join("agent");
        fs::create_dir(&agent).unwrap();
        let runtime = HostAgentRuntime::new(
            root,
            HostAgentRuntimeOptions::new(root.join("session"), &agent),
        )
        .unwrap();
        let rt = FakeNpm {
            runtime,
            scenario: case["scenario"].as_str().unwrap(),
            calls: Default::default(),
        };
        let status = std::sync::Mutex::new(vec![]);
        let result =
            ClaudeCodeExtension::install(&rt, |s| status.lock().unwrap().push(s.to_owned())).await;
        let reply = match result {
            Ok(p) => {
                assert_eq!(ClaudeCodeExtension::inspect(&rt).await.unwrap(), p);
                assert_eq!(
                    ClaudeCodeExtension::install(&rt, |_| panic!("reinstalled"))
                        .await
                        .unwrap(),
                    p
                );
                json!({"available":true,"version":"0.3.322"})
            }
            Err(e) => json!({"available":false,"reason":e}),
        };
        assert_eq!(reply, case["result"]);
        assert_eq!(json!(status.into_inner().unwrap()), case["status"]);
        assert_eq!(json!(rt.calls.into_inner().unwrap()), case["calls"]);
    }
}

#[test]
fn original_helper_matrix() {
    if !node() {
        return;
    }
    let output = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/helper-cases.mjs"))
        .arg("--replay")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn original_inspection_matrix() {
    let rows = felan_json::parse(include_str!("inspect.json")).unwrap();
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        v => v,
    };
    let suffix = if cfg!(target_env = "musl") {
        "-musl"
    } else {
        ""
    };
    let binary = format!("@anthropic-ai/claude-agent-sdk-{os}-{arch}{suffix}");
    for case in rows["cases"].as_array().unwrap() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let root = temp.path();
        let agent = root.join("agent");
        for row in rows["files"]
            .as_array()
            .unwrap()
            .iter()
            .chain(case["edits"].as_array().unwrap())
        {
            let path = agent.join(row[0].as_str().unwrap().replace("$platform", &binary));
            if let Some(data) = row[1].as_str() {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, data).unwrap();
            } else {
                fs::remove_file(path).unwrap();
            }
        }
        let runtime = HostAgentRuntime::new(
            root,
            HostAgentRuntimeOptions::new(root.join("session"), &agent),
        )
        .unwrap();
        let expected = &case["result"];
        match ClaudeCodeExtension::inspect(&runtime).await {
            Ok(entry) => assert_eq!(entry, agent.join(expected["entryPath"].as_str().unwrap())),
            Err(err) => assert_eq!(
                err,
                expected["reason"]
                    .as_str()
                    .unwrap()
                    .replace("$platform", &binary)
                    .replace("$host", &format!("{os}/{arch}{suffix}")),
                "{}",
                case["name"]
            ),
        }
    }
}
