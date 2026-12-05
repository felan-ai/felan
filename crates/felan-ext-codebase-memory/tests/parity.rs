mod support;
use felan_ext_codebase_memory::CodebaseMemoryExtension;
use felan_extension::{
    config::{ConfigOverride, FieldType},
    hooks::*,
    services::*,
    *,
};
use felan_runtime::CancellationToken;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use support::{Host, Runtime};

fn parse(text: &str) -> Value {
    felan_json::parse(text).unwrap()
}
fn same(a: Value, b: &Value, context: &str) {
    assert_eq!(
        felan_json::to_string(&a),
        felan_json::to_string(b),
        "{context}"
    );
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn checks_live_typescript_recording() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    match std::process::Command::new("node").arg(path).status() {
        Ok(s) => assert!(s.success()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: Node is missing. Checked-in cases still run.")
        }
        Err(e) => panic!("Cannot run generator: {e}"),
    }
}
#[test]
fn config_and_package() {
    let ext = CodebaseMemoryExtension::default();
    let d = ext.config_definition().unwrap();
    let validate = d.fields["maxCacheBytes"].validate.as_ref().unwrap();
    for row in parse(include_str!("cache-limits.json")).as_array().unwrap() {
        same(
            json!(validate(&row["value"])),
            &row["error"],
            "cache limit validation",
        );
    }
    let mut fields = json!({});
    for (k, f) in d.fields {
        let mut field = json!({"type":match f.kind{FieldType::Number=>"number",FieldType::String=>"string",_=>unreachable!()},"default":f.default,"description":f.description});
        if let Some(values) = f.values {
            field["values"] = json!(values)
        }
        fields[k] = field;
    }
    same(
        json!({"id":d.id,"title":d.title,"fields":fields}),
        &parse(include_str!("config.json")),
        "configuration",
    );
    assert_eq!(ext.name(), "@felan-ai/ext-codebase-memory");
    let notice = include_str!("../NOTICE");
    for s in [
        "pi-cbm 1.2.1",
        "921a749d5cea74bda8f647542627ef9518fec272",
        "codebase-memory-mcp 0.11.0",
        "8972ea69c6ad94b1ef1d4ffbf0a92d78d2db1798",
    ] {
        assert!(notice.contains(s));
    }
}
#[tokio::test]
async fn replays_recorded_sessions() {
    let regs = parse(include_str!("../src/definitions.json"));
    for case in parse(include_str!("sessions.json")).as_array().unwrap() {
        let id = case["spec"]["id"].as_str().unwrap();
        tokio::time::timeout(
            Duration::from_secs(30),
            replay(case, &regs[case["registration"].as_str().unwrap()]),
        )
        .await
        .unwrap_or_else(|_| panic!("Session {id} did not finish"));
    }
}
fn start() -> SessionStart {
    SessionStart {
        reason: StartReason::Startup,
        previous_session_file: None,
    }
}
async fn replay(case: &Value, registration: &Value) {
    let spec = &case["spec"];
    let id = spec["id"].as_str().unwrap();
    let runtime = Arc::new(Runtime::new(case));
    let host = Arc::new(Host {
        outcome: spec["install"].as_str().unwrap_or_default().into(),
        ..Default::default()
    });
    let mut binding = Binding::new(runtime.clone(), host.clone());
    binding.ui = host.clone();
    binding
        .services
        .set(&RUNTIME_LIFETIME_SERVICE, host.clone())
        .unwrap();
    if !host.outcome.is_empty() {
        binding
            .services
            .set(&RUNTIME_DEPENDENCIES_SERVICE, host.clone())
            .unwrap();
    }
    let mut runner = Runner::new(|err| panic!("hook failure: {err:?}"));
    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let extension = CodebaseMemoryExtension {
        log: Some({
            let logs = logs.clone();
            Arc::new(move |level, message, fields| {
                logs.lock()
                    .unwrap()
                    .push(json!({"level":level,"message":message,"fields":fields}))
            })
        }),
        ..Default::default()
    };
    let config = ConfigOverride {
        extension_id: "codebaseMemory".into(),
        source: "fixture".into(),
        values: spec["config"].as_object().cloned().unwrap_or_default(),
    };
    runner.load(&extension, &[config], binding).await.unwrap();
    let tools = runner.tools();
    same(tools.values().map(|t|{let d=t.tool.declaration();json!({"name":d.name,"label":t.tool.label(),"description":d.description,"promptSnippet":t.metadata.prompt_snippet,"parameters":d.parameters})}).collect(),&registration["tools"],id);
    same(
        runner
            .capabilities()
            .iter()
            .map(|c| json!({"id":c.id,"instructions":c.instructions}))
            .collect(),
        &registration["capabilities"],
        id,
    );
    let commands = runner.commands();
    same(commands.iter().map(|c|json!({"name":c.name,"description":c.command.description,"completions":c.get_argument_completions.is_some()})).collect(),&registration["commands"],id);
    let hooks = [
        ("tool_call", runner.has_handlers::<ToolCall>()),
        ("tool_result", runner.has_handlers::<ToolResult>()),
        ("session_start", runner.has_handlers::<SessionStart>()),
        ("session_shutdown", runner.has_handlers::<SessionShutdown>()),
    ];
    same(
        hooks
            .into_iter()
            .filter(|(_, has)| *has)
            .map(|(n, _)| json!(n))
            .collect(),
        &registration["hooks"],
        id,
    );
    let ctx = ExtensionContext {
        ui: Some(host.clone()),
        has_ui: spec["hasUI"] != false,
        ..Default::default()
    };
    for row in case["steps"].as_array().unwrap() {
        let step = &row["step"];
        let result = match step["op"].as_str().unwrap() {
            "start" => {
                runner.notify(&mut start(), &ctx).await;
                if !tools.is_empty() {
                    host.clears.notified().await;
                }
                Ok(Value::Null)
            }
            "command" => (commands[0].command.handler)(step["args"].as_str().unwrap(), &ctx)
                .await
                .map(|()| Value::Null),
            "tool" => {
                let signal = CancellationToken::new();
                if step["cancelled"] == true {
                    signal.cancel();
                }
                tools[step["name"].as_str().unwrap()]
                    .tool
                    .execute("case", step["args"].clone(), &signal, &|_| {})
                    .await
                    .map(Value::Object)
            }
            "grep" => {
                let name = step["tool"].as_str().unwrap_or("bash");
                let tid = ToolId {
                    tool_name: name.into(),
                    tool_call_id: "case".into(),
                    parent_tool_call_id: None,
                };
                let arg = if name == "bash" {
                    json!({"command":step["command"],"background":step["background"]==true})
                } else {
                    json!({"cmd":step["command"]})
                };
                let input = arg.as_object().unwrap();
                let call = runner
                    .tool_call(
                        &mut ToolCall {
                            tool: tid.clone(),
                            input: input.clone(),
                        },
                        &ctx,
                    )
                    .await
                    .unwrap();
                let result = runner
                    .tool_result(
                        ToolResult {
                            tool: tid,
                            input: input.clone(),
                            content: serde_json::from_value(
                                json!([{"type":"text","text":step["output"]}]),
                            )
                            .unwrap(),
                            is_error: step["isError"] == true,
                            details: None,
                            usage: None,
                            structured_content: None,
                        },
                        &ctx,
                    )
                    .await;
                Ok(json!({"call":call,"content":result.and_then(|r|r.content)}))
            }
            "drain" => {
                let life = host.lifetime.lock().unwrap().clone().unwrap();
                let before = life.busy();
                runner.notify(&mut start(), &ctx).await;
                runtime.reached.notified().await;
                let busy = life.busy();
                let draining = life.settle(SettleMode::Drain);
                tokio::pin!(draining);
                let early = futures::poll!(&mut draining).is_ready();
                runtime.resume.notify_one();
                assert!(!early, "drain returned before releasing the process");
                draining.await.unwrap();
                life.dispose().await.unwrap();
                Ok(
                    json!({"before":before,"busy":busy,"early":early,"after":life.busy(),"releases":host.releases.load(Ordering::Acquire)}),
                )
            }
            _ => unreachable!(),
        };
        match result {
            Ok(v) => same(
                v,
                row.get("result")
                    .unwrap_or_else(|| panic!("expected error in {id}: {step}")),
                id,
            ),
            Err(e) => assert_eq!(Some(e.as_str()), row["error"].as_str(), "{id} {step}"),
        }
    }
    runner
        .notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            &ctx,
        )
        .await;
    same(json!(*host.events.lock().unwrap()), &case["ui"], id);
    same(json!(*host.installs.lock().unwrap()), &case["installs"], id);
    same(
        json!(host.releases.load(Ordering::Acquire)),
        &case["releases"],
        id,
    );
    assert!(
        runtime.probes.lock().unwrap().is_empty(),
        "unused probes in {id}"
    );
    assert!(
        runtime.exchanges.lock().unwrap().is_empty(),
        "unused exchanges in {id}"
    );
    same(json!(*logs.lock().unwrap()), &case["logs"], id);
    host.lifetime.lock().unwrap().take();
}
