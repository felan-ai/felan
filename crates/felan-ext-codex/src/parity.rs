use super::*;
#[cfg(unix)]
#[path = "fixture_runtime.rs"]
mod fixture_runtime;
#[path = "request_tests.rs"]
mod request;
use felan_extension::{
    Binding, ExtensionContext, Runner,
    config::{ConfigOverride, resolve_configs},
    hooks::*,
};
use serde_json::json;

fn parse(input: &str) -> Value {
    felan_json::parse(input).unwrap()
}
fn same(a: &Value, b: &Value) {
    assert_eq!(felan_json::to_string(a), felan_json::to_string(b));
}
fn model(v: &Value) -> Model {
    serde_json::from_value(json!({"provider":v["provider"],"id":v["id"],"api":v["api"],"name":v["id"],"baseUrl":"https://invalid.example", "reasoning":true, "input":["text"], "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":16000,"maxTokens":2048})).unwrap()
}
#[test]
fn configuration() {
    let schema = policy::definition();
    schema.validate().unwrap();
    let source = "settings.json.extensionConfig.codex";
    for row in parse(include_str!("../tests/config.json"))
        .as_array()
        .unwrap()
    {
        let validated = CodexExtension::validate_config(&row["input"], source);
        if let Some(value) = row.get("value") {
            same(&Value::Object(validated.unwrap()), value);
        } else {
            assert_eq!(validated.unwrap_err(), row["error"]);
        }
        if let Some(input) = row["input"].as_object() {
            let resolved = resolve_configs(
                std::slice::from_ref(&schema),
                &[ConfigOverride {
                    extension_id: "codex".into(),
                    source: source.into(),
                    values: input.clone(),
                }],
            );
            if input.contains_key("x") || row.get("error").is_some() {
                assert!(resolved.is_err());
            } else {
                assert_eq!(
                    Value::Object(resolved.unwrap().shift_remove("codex").unwrap()),
                    row["value"]
                );
            }
        }
    }
    assert!(schema.fields["priority"].optional);
    assert!(schema.fields["priority"].default.is_none());
    assert_eq!(
        schema.fields["fast"].deprecated.as_deref(),
        parse(include_str!("config.json"))["fields"]["fast"]["deprecated"].as_str()
    );
}
fn index<'a>(f: &'a Value, key: &str, row: &Value, i: &str) -> &'a Value {
    &f[key][row[i].as_u64().unwrap() as usize]
}
#[test]
fn policy_and_native_options() {
    let f = parse(include_str!("../tests/policy.json"));
    assert!(!policy::eligible(None));
    for row in f["matrix"].as_array().unwrap() {
        let config = index(&f, "configs", row, "c").as_object().unwrap();
        let m = model(index(&f, "models", row, "m"));
        let policy = policy::Policy::new(config);
        assert_eq!(policy::eligible(Some(&m)), row["eligible"]);
        assert_eq!(policy.supports_native_thinking_updates(&m), row["native"]);
        let mut payload = index(&f, "payloads", row, "p").clone();
        assert_eq!(
            policy
                .request(&mut payload, Some(&m))
                .as_ref()
                .map(felan_json::to_string),
            row.get("output").map(felan_json::to_string)
        );
        let input = index(&f, "options", row, "o");
        let mut options = if input.is_object() {
            serde_json::from_value(input.clone()).unwrap()
        } else {
            ResponsesOptions::default()
        };
        CodexExtension::prepare_response_options(config, &m, &mut options);
        let expected = &row["passed"];
        assert_eq!(
            options.service_tier.as_deref(),
            expected["serviceTier"].as_str()
        );
        assert_eq!(options.transport.as_deref(), expected["transport"].as_str());
        assert_eq!(
            options.text_verbosity.as_deref(),
            expected["textVerbosity"].as_str()
        );
    }
}

#[test]
fn compaction_decisions_and_notifications() {
    for case in parse(include_str!("../tests/compaction.json"))
        .as_array()
        .unwrap()
    {
        let mut runs = compaction::Runs::default();
        let mut calls = Vec::new();
        let mut idle = false;
        let mut supported = true;
        for step in case["steps"].as_array().unwrap() {
            let mut notices = Vec::new();
            let mut reply = None;
            match step["cmd"].as_str().unwrap() {
                "start" | "shutdown" => runs.reset(),
                "run" => runs.next(),
                "settle" => calls.extend(runs.take_deferred(supported)),
                "manual" | "overflow" | "threshold" => {
                    let reason: CompactReason =
                        serde_json::from_value(step["cmd"].clone()).unwrap();
                    if runs.before(
                        reason,
                        case["config"]["postAgentRunCompaction"] != false && !idle && supported,
                    ) {
                        reply = Some(json!({"cancel":true}));
                    }
                }
                "persisted" | "advanced" | "foreign" | "reused" => {
                    if compaction::is_current_entry(&step["entry"], step.get("currentEntry")) {
                        runs.persisted();
                    }
                }
                "failed" | "hold" => {}
                "idle" => idle = true,
                "gpt" => supported = true,
                "other" => supported = false,
                cmd => {
                    let (kind, i) = cmd.split_once(':').unwrap();
                    let run = calls[i.parse::<usize>().unwrap()];
                    if runs.finish(run) {
                        if let Some(err) = match kind {
                            "error" => Some("disk full"),
                            "abort" => {
                                Some("Turn prefix summarization failed: This operation was aborted")
                            }
                            "cancelled" => Some("Compaction cancelled"),
                            "complete" => None,
                            v => panic!("unknown callback: {v}"),
                        } && let Some(message) = compaction::failure(err, None)
                        {
                            notices.push(json!({"text":message,"level":"error"}));
                        }
                        if idle {
                            calls.extend(runs.take_deferred(supported));
                        }
                    }
                }
            }
            assert_eq!(
                reply.as_ref(),
                step.get("reply"),
                "{}: {}",
                case["name"],
                step["cmd"]
            );
            same(&json!(notices), &step["events"]);
            same(
                &json!(runs.hold_reason().into_iter().collect::<Vec<_>>()),
                &step["holds"],
            );
            assert_eq!(
                calls.len(),
                step["calls"].as_u64().unwrap() as usize,
                "{}: {}",
                case["name"],
                step["cmd"]
            );
        }
    }
}

#[derive(Default)]
struct Host(Mutex<Vec<String>>);
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn send_message(&self, _: CustomMessage, _: felan_extension::MessageOptions) -> Result<()> {
        panic!("unexpected message")
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set_active_tools(&self, names: Vec<String>) -> Result<()> {
        *self.0.lock().unwrap() = names;
        Ok(())
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        panic!("unexpected model change")
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        panic!("unexpected thinking change")
    }
}
#[cfg(unix)]
#[tokio::test]
async fn registered_hooks_and_active_tools() {
    let f = parse(include_str!("../tests/policy.json"));
    let temp = tempfile::tempdir().unwrap();
    let runtime = Arc::new(
        felan_runtime::HostAgentRuntime::new(
            temp.path(),
            felan_runtime::HostAgentRuntimeOptions::new(
                temp.path().join("session"),
                temp.path().join("agent"),
            ),
        )
        .unwrap(),
    );
    for trace in f["activations"].as_array().unwrap() {
        let host = Arc::new(Host(Mutex::new(
            serde_json::from_value(trace["initial"].clone()).unwrap(),
        )));
        let mut runner = Runner::new(|err| panic!("{err:?}"));
        runner
            .load(
                &CodexExtension,
                &[],
                Binding::new(runtime.clone(), host.clone()),
            )
            .await
            .unwrap();
        same(
            &json!(runner.tools().keys().collect::<Vec<_>>()),
            &f["registrations"]["tools"],
        );
        assert_eq!(
            CodexExtension.service_requirements().optional,
            vec![MODELS_SERVICE.key()]
        );
        assert_eq!(runner.execution_contributions().count(), 1);
        assert!(runner.commands().is_empty());
        assert!(!runner.has_handlers::<ThinkingLevelSelect>() && !runner.has_handlers::<Context>());
        assert!(runner.run_hold_refusals().is_empty());
        let mut hooks = Vec::new();
        macro_rules! registered {($($event:ty),*)=>{$(if runner.has_handlers::<$event>() {hooks.push(<$event>::NAME);})*};}
        registered!(
            SessionBeforeCompact,
            AgentSettled,
            AgentStart,
            SessionCompact,
            SessionStart,
            SessionShutdown,
            ToolResult,
            ModelSelect,
            BeforeProviderRequest
        );
        same(&json!(hooks), &f["registrations"]["hooks"]);
        same(
            &json!([felan_extension::named_events::RUN_HOLD_EVENT]),
            &f["registrations"]["bus"],
        );
        for row in trace["replies"].as_array().unwrap() {
            let ctx = ExtensionContext {
                model: row["m"]
                    .as_u64()
                    .map(|idx| model(&f["models"][idx as usize])),
                ..Default::default()
            };
            if let Some(model) = ctx.model.as_ref() {
                runner
                    .notify(
                        &mut ModelSelect {
                            model: model.clone(),
                            previous_model: None,
                            source: ModelSelectSource::Set,
                        },
                        &ctx,
                    )
                    .await;
            } else {
                runner
                    .notify(
                        &mut SessionStart {
                            reason: StartReason::Startup,
                            previous_session_file: None,
                        },
                        &ctx,
                    )
                    .await;
            }
            same(&json!(host.get_active_tools().unwrap()), &row["active"]);
        }
        for row in f["matrix"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["c"] == 0)
        {
            let input = index(&f, "payloads", row, "p");
            let ctx = ExtensionContext {
                model: Some(model(index(&f, "models", row, "m"))),
                ..Default::default()
            };
            same(
                &runner.before_provider_request(input.clone(), &ctx).await,
                row.get("output").unwrap_or(input),
            );
        }
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_original() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    match std::process::Command::new("node").arg(path).status() {
        Ok(status) => assert!(status.success()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing; replayed checked-in Codex cases")
        }
        Err(e) => panic!("{e}"),
    }
}
#[cfg(unix)]
#[tokio::test]
async fn recorded_patch_calls_and_files() {
    use felan_agent::CancellationToken;
    let fixture = parse(include_str!("../tests/patch.json"));
    let d = parse(include_str!("patch-definition.json"));
    for c in fixture.as_array().unwrap() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("agent")).unwrap();
        for (p, v) in c["initial"].as_object().unwrap() {
            std::fs::write(root.join(p), v.as_str().unwrap()).unwrap();
        }
        let rt = felan_runtime::HostAgentRuntime::new(
            root,
            felan_runtime::HostAgentRuntimeOptions::new(root.join("session"), root.join("agent")),
        )
        .unwrap();
        let mut runner = Runner::new(|err| panic!("{err:?}"));
        runner
            .load(
                &CodexExtension,
                &[],
                Binding::new(
                    Arc::new(fixture_runtime::Runtime {
                        host: rt,
                        faults: c["faults"].clone(),
                        writes: Default::default(),
                        mkdir_called: Default::default(),
                        write_gate: None,
                    }),
                    Arc::new(Host::default()),
                ),
            )
            .await
            .unwrap();
        let t = runner.tools().shift_remove("apply_patch").unwrap();
        let tool = t.tool;
        let decl = tool.declaration();
        same(
            &json!({"name":decl.name,"label":tool.label(),"description":decl.description,"promptSnippet":t.metadata.prompt_snippet,"promptGuidelines":t.metadata.prompt_guidelines,"parameters":decl.parameters,"executionMode":match tool.execution_mode(){Some(felan_agent::ToolExecutionMode::Sequential)=>"sequential",_=>"parallel"}}),
            &d,
        );
        let args = tool
            .prepare_arguments(json!({"patchText":c["input"]}))
            .unwrap();
        let r = tool
            .execute("patch", args.clone(), &CancellationToken::new(), &|_| {})
            .await;
        match r {
            Ok(map) => {
                let r = Value::Object(map);
                same(&r, &c["result"]);
                let reply = runner
                    .tool_result(
                        ToolResult {
                            tool: ToolId {
                                tool_name: "apply_patch".into(),
                                tool_call_id: "patch".into(),
                                parent_tool_call_id: None,
                            },
                            input: args.as_object().unwrap().clone(),
                            content: serde_json::from_value(r["content"].clone()).unwrap(),
                            details: r.get("details").cloned(),
                            structured_content: None,
                            is_error: false,
                            usage: None,
                        },
                        &Default::default(),
                    )
                    .await;
                assert_eq!(
                    reply.and_then(|r| r.is_error),
                    c["reply"]["isError"].as_bool()
                );
            }
            Err(e) => assert_eq!(e, c["error"]),
        }
        let mut files = serde_json::Map::new();
        fn walk(
            path: &std::path::Path,
            root: &std::path::Path,
            files: &mut serde_json::Map<String, Value>,
        ) {
            for entry in std::fs::read_dir(path).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    walk(&p, root, files)
                } else {
                    files.insert(
                        p.strip_prefix(root).unwrap().to_string_lossy().into(),
                        std::fs::read_to_string(p).unwrap().into(),
                    );
                }
            }
        }
        walk(root, root, &mut files);
        assert_eq!(Value::Object(files), c["files"]);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn recorded_concurrent_exclusive_add() {
    use std::{future::poll_fn, path::Path, task::Poll, time::Duration};

    async fn session(
        root: &Path,
        gate: Option<Arc<fixture_runtime::WriteGate>>,
    ) -> (
        Arc<fixture_runtime::Runtime>,
        Arc<dyn felan_agent::AgentTool>,
    ) {
        let runtime = Arc::new(fixture_runtime::Runtime {
            host: felan_runtime::HostAgentRuntime::new(
                root,
                felan_runtime::HostAgentRuntimeOptions::new(
                    root.join("session"),
                    root.join("agent"),
                ),
            )
            .unwrap(),
            faults: Value::Null,
            writes: Default::default(),
            mkdir_called: Default::default(),
            write_gate: gate,
        });
        let mut runner = Runner::new(|err| panic!("{err:?}"));
        runner
            .load(
                &CodexExtension,
                &[],
                Binding::new(runtime.clone(), Arc::new(Host::default())),
            )
            .await
            .unwrap();
        (
            runtime,
            runner.tools().shift_remove("apply_patch").unwrap().tool,
        )
    }

    let c = parse(include_str!("../tests/concurrent-add.json"));
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let gate = Arc::new(fixture_runtime::WriteGate::default());
    let (a, first) = session(temp.path(), Some(gate.clone())).await;
    let args = json!({"input":c["input"]});
    let cap = Duration::from_secs(15);
    let other = {
        let root = temp.path().to_owned();
        let gate = gate.clone();
        let args = args.clone();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    tokio::time::timeout(cap, async {
                        let (b, second) = session(&root, None).await;
                        gate.started.notified().await;
                        let signal = felan_agent::CancellationToken::new();
                        let mut patch = second.execute("second", args, &signal, &|_| {});
                        let pending =
                            poll_fn(|cx| Poll::Ready(patch.as_mut().poll(cx).is_pending())).await;
                        assert!(pending);
                        assert!(!b.mkdir_called.load(std::sync::atomic::Ordering::Relaxed));
                        gate.release.notify_one();
                        (patch.await, b)
                    })
                    .await
                    .expect("the first patch must write before the second can enter file I/O")
                })
        })
    };
    let result = tokio::time::timeout(
        cap,
        first.execute(
            "first",
            args,
            &felan_agent::CancellationToken::new(),
            &|_| {},
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let (rejected, b) = other.join().unwrap();
    same(&json!([result["details"]["result"]]), &c["fulfilled"]);
    assert_eq!(json!(usize::from(rejected.is_err())), c["rejected"]);
    let mut writes = a.writes.lock().unwrap().clone();
    writes.append(&mut b.writes.lock().unwrap());
    same(&json!(writes), &c["writes"]);
    assert_eq!(
        std::fs::read_to_string(temp.path().join(c["path"].as_str().unwrap())).unwrap(),
        c["contents"]
    );
}

#[cfg(unix)]
#[path = "auth_tests.rs"]
mod auth;
