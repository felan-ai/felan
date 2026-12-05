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
    fs::write(dir.join("race-sdk.mjs"), include_bytes!("race-sdk.mjs")).unwrap();
    fs::write(dir.join("live-sdk.mjs"), include_bytes!("live-sdk.mjs")).unwrap();
    fs::write(dir.join("records.mjs"), include_bytes!("records.mjs")).unwrap();
    fs::write(
        dir.join("felan-claude-agent-sdk.mjs"),
        include_bytes!("fake-sdk.mjs"),
    )
    .unwrap();
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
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
                .join("../../packages/ext-claude-code/test/upstream/fixtures/sdk-streams")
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
        let id = o.session_id.clone().unwrap_or_default();
        let worker_cwd = root.join("worker");
        let worker_check = root.join("sdk-check-worker");
        let (hooks_runner, cwd) = if c["worker"] == true {
            fs::create_dir(&worker_cwd).unwrap();
            fs::write(&worker_check, []).unwrap();
            (&worker, worker_cwd.as_path())
        } else {
            (&runner, root)
        };
        let notices = Arc::new(CapturedNotices::default());
        let session = ExtensionContext {
            session_id: id,
            cwd: cwd.to_string_lossy().into(),
            ui: Some(notices.clone()),
            ..Default::default()
        };
        if let Some(reason) = c["lifecycle"].as_str() {
            hooks_runner
                .notify(
                    &mut hooks::SessionStart {
                        reason: race_start_reason(reason),
                        previous_session_file: None,
                    },
                    &session,
                )
                .await;
        }
        let request_path = root.join("sdk-request.json");
        if request_path.exists() {
            fs::remove_file(&request_path).unwrap();
        }
        if let Some(capture) = c.get("capture") {
            let opts = serde_json::from_value(capture.clone()).unwrap();
            let key = c["captureKey"]
                .as_str()
                .map(str::to_owned)
                .or(ctx.system_prompt.clone())
                .unwrap();
            let mut event = hooks::BeforeAgentStart::new(
                hooks::Trigger::User {
                    prompt: "question".into(),
                    images: None,
                },
                opts,
                Arc::new(move |_| Ok(key.clone())),
            );
            assert!(
                hooks_runner
                    .before_agent_start(&mut event, &session)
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
        let mut expected = c["result"].clone();
        if name == "routing-captured-refusal" {
            let error = expected["errorMessage"].as_str().unwrap();
            if let Some(short) = error.strip_suffix(
                " CLAUDE_BRIDGE_DEBUG=1 writes the full prompt to\n  <agent>/claude-bridge.log.",
            ) {
                expected["errorMessage"] = json!(short);
            }
        }
        assert_eq!(msg, expected, "{name} final");
        assert_eq!(json!(events), c["events"], "{name} events");
        assert_eq!(
            json!(*responses.lock().unwrap()),
            c["responses"],
            "{name} onResponse"
        );
        assert_eq!(
            if request_path.exists() {
                read(&request_path)
            } else {
                Value::Null
            },
            c["request"],
            "{name} SDK options and prompt"
        );
        if name.starts_with("routing-") && c["result"]["stopReason"] == "error" {
            let records = race_trace(&agent.join("claude-bridge-diag.log"));
            let record = records.last().unwrap();
            assert_eq!(record["label"], "prompt_capture_unresolved");
            assert_eq!(record["error"], expected["errorMessage"]);
        }
        if let Some(expected) = c.get("notices") {
            assert_eq!(
                json!(*notices.0.lock().unwrap()),
                *expected,
                "{name} notices"
            );
        }
        hooks_runner
            .notify(
                &mut hooks::SessionShutdown {
                    reason: hooks::ShutdownReason::Quit,
                    target_session_file: None,
                },
                &session,
            )
            .await;
        if c["worker"] == true {
            fs::remove_file(worker_check).unwrap();
        }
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
    kind: rt::RuntimeKind,
    storage_calls: std::sync::Mutex<Vec<rt::StorageScope>>,
    scenario: &'a str,
    calls: std::sync::Mutex<Vec<Value>>,
}
use felan_runtime as rt;
use std::path::PathBuf;
#[async_trait]
impl rt::AgentRuntime for FakeNpm<'_> {
    fn kind(&self) -> rt::RuntimeKind {
        self.kind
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
        self.storage_calls.lock().unwrap().push(scope);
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
            kind: rt::RuntimeKind::Host,
            storage_calls: Default::default(),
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
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn original_helper_matrix() {
    replay_helper("helper-cases.mjs");
}

fn replay_helper(name: &str) {
    if !node() {
        return;
    }
    let output = Command::new("node")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join(name),
        )
        .arg("--replay")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn original_logging_paths_and_helper_logs() {
    replay_helper("logging.mjs");
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn original_probe_transcript() {
    replay_helper("probe.mjs");
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn original_tool_mailbox() {
    replay_helper("queue.mjs");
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

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn original_provider_races() {
    if !node() {
        return;
    }
    let cases = felan_json::parse(include_str!("races.json")).unwrap();
    let cases = cases.as_array().unwrap();
    let rewrite_control = cases
        .iter()
        .find(|case| case["name"] == "rewrite-siblings")
        .unwrap()["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["finish"] == "after-A")
        .unwrap();
    for case in cases {
        tokio::time::timeout(Duration::from_secs(20), replay_race(case, rewrite_control))
            .await
            .unwrap_or_else(|_| panic!("{} timed out", case["name"]));
    }
}

async fn replay_race(case: &Value, rewrite_control: &Value) {
    use felan_extension::ExecutionContribution;
    use felan_models::{AssistantMessageEventStream, CancellationToken};
    use futures::FutureExt;
    use std::collections::HashMap;
    use tokio::sync::{mpsc, oneshot};
    let name = case["name"].as_str().unwrap();
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path();
    let agent = root.join("agent");
    install(&agent);
    let runtime: Arc<dyn rt::AgentRuntime> = Arc::new(
        HostAgentRuntime::new(
            root,
            HostAgentRuntimeOptions::new(root.join("session"), &agent),
        )
        .unwrap(),
    );
    let extension = ClaudeCodeExtension::default();
    fs::write(root.join("race-script"), name).unwrap();
    let mut runner = Runner::default();
    runner
        .load(&extension, &[], Binding::new(runtime, Arc::new(Actions)))
        .await
        .unwrap();
    let runner = Arc::new(runner);
    let registry = runner.model_registry(Arc::new(ModelRegistry::load(&agent)));
    let id = if name == "effort-report" {
        "claude-opus-5-5"
    } else {
        "claude-haiku-4-5"
    };
    let model = registry.find("claude-code", id).unwrap();
    let trace = root.join("race-trace");
    fs::write(&trace, []).unwrap();
    let mut contexts = HashMap::<&str, ExtensionContext>::new();
    let mut streams = HashMap::<&str, (AssistantMessageEventStream, CancellationToken)>::new();
    let mut signals = HashMap::<&str, CancellationToken>::new();
    let mut finished_signals = HashMap::<&str, CancellationToken>::new();
    let mut retirement = None;
    let (report, mut reports) = mpsc::unbounded_channel::<(String, Value, oneshot::Sender<()>)>();
    let mut usage = HashMap::<&str, String>::new();
    for action in case["actions"].as_array().unwrap() {
        if let Some(id) = action["start"].as_str() {
            let cwd = root.join(action["cwd"].as_str().unwrap());
            fs::create_dir(&cwd).unwrap();
            let ctx = ExtensionContext {
                session_id: id.into(),
                cwd: cwd.to_string_lossy().into(),
                ..Default::default()
            };
            let reason = race_start_reason(action["reason"].as_str().unwrap());
            runner
                .notify(
                    &mut hooks::SessionStart {
                        reason,
                        previous_session_file: None,
                    },
                    &ctx,
                )
                .await;
            contexts.insert(id, ctx);
        } else if let Some(id) = action["shutdown"].as_str() {
            runner
                .notify(
                    &mut hooks::SessionShutdown {
                        reason: hooks::ShutdownReason::Quit,
                        target_session_file: None,
                    },
                    &contexts.remove(id).unwrap(),
                )
                .await;
        } else if let Some(key) = action["begin"].as_str() {
            let context: Context = serde_json::from_value(action["context"].clone()).unwrap();
            let mut opts: StreamOptions = serde_json::from_value(action["opts"].clone()).unwrap();
            if let Some(id) = action["signal"].as_str() {
                opts.signal = signals[id].clone();
            }
            if action["collectEvents"] == true {
                let report = report.clone();
                let key = key.to_owned();
                opts.on_response = Some(Arc::new(move |status, headers, model| {
                    let report = report.clone();
                    let key = key.clone();
                    Box::pin(async move {
                        let (ack, wait) = oneshot::channel();
                        report.send((key, json!({"response":{"status":status,"headers":headers},"model":model.id}), ack)).unwrap();
                        wait.await.unwrap();
                        Ok(())
                    })
                }));
            }
            let signal = opts.signal.clone();
            streams.insert(
                key,
                (registry.stream(&model, &context, opts).unwrap(), signal),
            );
        } else if let Some(key) = action["report"].as_str() {
            let (owner, item, ack) = reports.recv().await.unwrap();
            assert_eq!(owner, key, "{name} response owner");
            assert_eq!(item["response"], action["response"], "{name} response");
            assert_eq!(item["model"], action["model"], "{name} response model");
            let mut events: Vec<String> = usage.remove(key).into_iter().collect();
            let (stream, _) = streams.get_mut(key).unwrap();
            while let Some(Some(event)) = stream.next().now_or_never() {
                events.push(json!(event)["type"].as_str().unwrap().into());
            }
            assert_eq!(json!(events), action["events"], "{name} events before ack");
            let utilization =
                item["response"]["headers"]["anthropic-ratelimit-unified-5h-utilization"]
                    .as_str()
                    .unwrap();
            usage.insert(key, format!("usage {utilization}"));
            ack.send(()).unwrap();
        } else if let Some(key) = action["finish"].as_str() {
            let (mut stream, signal) = streams.remove(key).unwrap();
            finished_signals.insert(key, signal);
            if action.get("events").is_some() {
                let mut events: Vec<String> = usage.remove(key).into_iter().collect();
                while let Some(event) = stream.next().await {
                    events.push(json!(event)["type"].as_str().unwrap().into());
                }
                assert_eq!(json!(events), action["events"], "{name}/{key} events");
            }
            let mut result = json!(stream.result().await.unwrap());
            result.as_object_mut().unwrap().remove("timestamp");
            result.as_object_mut().unwrap().remove("durationMs");
            let result = felan_json::parse(&felan_json::to_string(&result)).unwrap();
            if name == "rewrite-late-result" && key == "after-A" {
                // The original reuses a query context, so a discarded process can add text to its replacement.
                assert_eq!(action["result"]["content"][0]["text"], "Abandoned answer");
                assert_eq!(result, rewrite_control["result"], "{name}/{key}");
                eprintln!(
                    "Declared difference: the discarded query cannot emit text into the replacement stream"
                );
            } else {
                assert_eq!(result, action["result"], "{name}/{key}");
            }
        } else if let Some(key) = action["abort"].as_str() {
            streams
                .get(key)
                .map(|(_, signal)| signal)
                .or_else(|| finished_signals.get(key))
                .unwrap()
                .cancel();
        } else if let Some(key) = action["reuseSignal"].as_str() {
            signals.insert(
                action["id"].as_str().unwrap(),
                finished_signals[key].clone(),
            );
        } else if let Some(key) = action["release"].as_str() {
            if key != "effort" {
                fs::write(root.join(format!("race-release-{key}")), []).unwrap();
            }
            if let Some(retirement) = retirement.take() {
                let retirement: tokio::task::JoinHandle<()> = retirement;
                retirement.await.unwrap();
            }
        } else if let Some(key) = action["reached"].as_str() {
            loop {
                let rows = race_trace(&trace);
                if if key == "spawn" && name.starts_with("summary") {
                    rows.iter().filter(|row| row.get(key).is_some()).count() == 2
                } else {
                    rows.iter().any(|row| {
                        row.get(key).is_some_and(|item| {
                            action.get("value").is_none_or(|value| item == value)
                        })
                    })
                } {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        } else if let Some(id) = action["rewrite"].as_str() {
            runner
                .notify(
                    &mut hooks::SessionCompact {
                        compaction_entry: json!({}),
                        from_extension: false,
                        reason: hooks::CompactReason::Manual,
                        will_retry: false,
                    },
                    contexts.get(id).unwrap_or(&ExtensionContext::default()),
                )
                .await;
        } else if let Some(id) = action["retire"].as_str() {
            let runner = runner.clone();
            let ctx = contexts[id].clone();
            let mut other = model.clone();
            "anthropic".clone_into(&mut other.provider);
            retirement = Some(tokio::spawn(async move {
                runner
                    .notify(
                        &mut hooks::ModelSelect {
                            model: other,
                            previous_model: None,
                            source: hooks::ModelSelectSource::Set,
                        },
                        &ctx,
                    )
                    .await;
            }));
        } else if let Some(hook) = action["summary"].as_str() {
            let id = action["id"].as_str().unwrap();
            let signal = CancellationToken::new();
            if hook == "session_before_compact" {
                let _ = runner
                    .session_before(
                        &mut hooks::SessionBeforeCompact {
                            preparation: hooks::CompactionPreparation {
                                first_kept_entry_id: String::new(),
                                messages_to_summarize: vec![],
                                turn_prefix_messages: vec![],
                                is_split_turn: false,
                                tokens_before: 0.,
                                previous_summary: None,
                                file_ops: Default::default(),
                                settings: hooks::CompactionSettings {
                                    enabled: true,
                                    reserve_tokens: 0.,
                                    keep_recent_tokens: 0.,
                                },
                            },
                            branch_entries: vec![],
                            custom_instructions: None,
                            reason: hooks::CompactReason::Manual,
                            will_retry: false,
                            signal: signal.clone(),
                        },
                        &contexts[id],
                    )
                    .await;
            } else {
                let _ = runner
                    .session_before(
                        &mut hooks::SessionBeforeTree {
                            preparation: hooks::TreePreparation {
                                target_id: String::new(),
                                old_leaf_id: None,
                                common_ancestor_id: None,
                                entries_to_summarize: vec![],
                                user_wants_summary: true,
                                custom_instructions: None,
                                replace_instructions: None,
                                label: None,
                            },
                            signal: signal.clone(),
                        },
                        &contexts[id],
                    )
                    .await;
            }
            signals.insert(id, signal);
        } else if let Some(expected) = action["native"].as_bool() {
            assert_eq!(
                extension.supports_native_thinking_updates(&model),
                expected,
                "{name}"
            );
        } else {
            panic!("{name} unexpected action {action}");
        }
    }
    assert!(streams.is_empty());
    let actual = race_trace(&trace);
    let expected = case["trace"].as_array().unwrap().clone();
    let normalize = |mut rows: Vec<Value>| {
        if name.starts_with("summary") {
            for row in &mut rows {
                row.as_object_mut().unwrap().remove("spawn");
            }
            rows.sort_by_cached_key(felan_json::to_string);
        } else if name.starts_with("rewrite") {
            rows.sort_by_key(|row| row.get("tool").is_some());
        }
        rows
    };
    assert_eq!(normalize(actual), normalize(expected), "{name} SDK trace");
}

fn race_trace(path: &Path) -> Vec<Value> {
    let data = fs::read_to_string(path).unwrap();
    data.split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| felan_json::parse(line).unwrap())
        .collect()
}

fn race_start_reason(reason: &str) -> hooks::StartReason {
    match reason {
        "new" => hooks::StartReason::New,
        "resume" => hooks::StartReason::Resume,
        "fork" => hooks::StartReason::Fork,
        reason => panic!("unexpected start reason {reason}"),
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn original_provider_authentication() {
    if !node() {
        return;
    }
    let keys = [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
    ];
    if std::env::var_os("FELAN_CLAUDE_AUTH_REPLAY").is_none() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "original_provider_authentication", "--nocapture"])
            .env("HOME", temp.path())
            .env("FELAN_AGENT_DIR", temp.path().join("agent"))
            .env("FELAN_CLAUDE_AUTH_REPLAY", "1")
            .env_remove("CLAUDE_BRIDGE_DEBUG")
            .env_remove("CLAUDE_BRIDGE_RECORD_STREAM")
            .env("FELAN_BRIDGE_TEST_ENV", "preserved")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "daemon-value")
            .envs(keys.map(|key| (key, format!("test-{key}"))))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let cases = felan_json::parse(include_str!("auth.json")).unwrap();
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path();
    let agent = root.join("agent");
    install(&agent);
    let runtime = Arc::new(
        HostAgentRuntime::new(
            root,
            HostAgentRuntimeOptions::new(root.join("session"), &agent),
        )
        .unwrap(),
    );
    let before: std::collections::BTreeMap<_, _> = std::env::vars_os().collect();
    for inherit in [false, true] {
        let extension = ClaudeCodeExtension::default();
        let mut runner = Runner::default();
        runner
            .load(
                &extension,
                &[felan_extension::config::ConfigOverride {
                    extension_id: "claude-code".into(),
                    values: serde_json::from_value(
                        json!({"inheritAnthropicEnvironment":inherit,"autoMemoryEnabled":inherit}),
                    )
                    .unwrap(),
                    source: "test".into(),
                }],
                Binding::new(runtime.clone(), Arc::new(Actions)),
            )
            .await
            .unwrap();
        let registry = runner.model_registry(Arc::new(ModelRegistry::load(&agent)));
        let model = registry.find("claude-code", "claude-haiku-4-5").unwrap();
        let session = ExtensionContext {
            session_id: "auth".into(),
            cwd: root.to_string_lossy().into(),
            ..Default::default()
        };
        for (i, c) in cases
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .filter(|(_, c)| c["inherit"] == inherit)
        {
            let live = c["live"] == true;
            if live {
                runner
                    .notify(
                        &mut hooks::SessionStart {
                            reason: hooks::StartReason::New,
                            previous_session_file: None,
                        },
                        &session,
                    )
                    .await;
            }
            fs::write(
                root.join("auth-script"),
                felan_json::to_string(&c["script"]),
            )
            .unwrap();
            let context = serde_json::from_value(c["context"].clone()).unwrap();
            let options = StreamOptions {
                session_id: live.then(|| session.session_id.clone()),
                reasoning: Some("high".into()),
                ..Default::default()
            };
            let mut stream = registry.stream(&model, &context, options).unwrap();
            let (events, result) = tokio::time::timeout(Duration::from_secs(30), async {
                let mut events = vec![];
                while let Some(event) = stream.next().await {
                    events.push(json!(event)["type"].clone());
                }
                (events, json!(stream.result().await.unwrap()))
            })
            .await
            .unwrap();
            assert_eq!(json!(events), c["events"], "case {i} events");
            for k in ["content", "stopReason", "errorMessage"] {
                assert_eq!(result[k], c[k], "case {i} {k}");
            }
            let options = read(&root.join("auth-options"));
            assert_eq!(options["env"], c["env"], "case {i} environment");
            assert_eq!(
                options["autoMemory"], c["autoMemory"],
                "case {i} auto-memory"
            );
            if live {
                runner
                    .notify(
                        &mut hooks::SessionShutdown {
                            reason: hooks::ShutdownReason::Quit,
                            target_session_file: None,
                        },
                        &session,
                    )
                    .await;
            }
        }
    }
    assert!(std::env::vars_os().collect::<std::collections::BTreeMap<_, _>>() == before);
}

#[path = "activation/replay.rs"]
mod activation;

#[derive(Default)]
struct CapturedNotices(std::sync::Mutex<Vec<Value>>);
#[async_trait]
impl felan_extension::ui::ContextUi for CapturedNotices {
    fn present(&self, change: felan_extension::ui::PresentationChange<'_>) -> Result<()> {
        if let felan_extension::ui::PresentationChange::Notify(level, text) = change {
            self.0
                .lock()
                .unwrap()
                .push(json!({"text":text,"level":level}));
        }
        Ok(())
    }
    fn tools_expanded(&self) -> Result<bool> {
        Ok(false)
    }
    async fn dialog(
        &self,
        _: felan_extension::ui::Dialog,
        _: felan_extension::ui::RequestOptions,
    ) -> Result<Option<felan_extension::ui::DialogAnswer>> {
        unreachable!()
    }
}
