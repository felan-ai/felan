#![cfg(unix)]

mod support;

use felan_ext_context::ContextExtension;
use felan_extension::{
    Binding, Extension, ExtensionContext, LoadResult, Runner,
    hooks::{
        CompactReason, Context, Hook, Input, InputReply, InputSource, SessionCompact, SessionStart,
        StartReason, ToolId, ToolResult,
    },
};
use felan_runtime::AgentRuntime;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use support::Host;

static FIXTURES: LazyLock<Vec<Value>> = LazyLock::new(|| {
    include_str!("reference.jsonl")
        .lines()
        .map(|line| felan_json::parse(line).unwrap())
        .collect()
});

async fn replay(name: &str) {
    let case = FIXTURES.iter().find(|case| case["name"] == name).unwrap();
    let expected = &case["expected"];
    let temp = tempfile::Builder::new()
        .prefix("felan-context-test-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temp.path();
    let host = Host::new(root);
    let cwd = host.cwd().to_str().unwrap();
    fs::create_dir(cwd).unwrap();
    let root = root.to_str().unwrap();
    let expand = |text: &str| text.replace("$CWD", cwd).replace("$ROOT", root);
    let path = |text: &str| Path::new(cwd).join(expand(text));
    let put = |file: PathBuf, value: &Value| {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let bytes = match value.as_str() {
            Some(text) => text.as_bytes().to_vec(),
            None => value
                .as_array()
                .unwrap()
                .iter()
                .map(|n| u8::try_from(n.as_u64().unwrap()).unwrap())
                .collect(),
        };
        fs::write(file, bytes).unwrap();
    };
    for (p, value) in case["files"].as_object().unwrap() {
        put(path(p), value);
    }
    if let Some(links) = case["links"].as_object() {
        for (p, target) in links {
            let dest = path(p);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(path(target.as_str().unwrap()), dest).unwrap();
        }
    }

    let mut runner = Runner::new(|err| panic!("{err:?}"));
    let extension = ContextExtension;
    let binding = Binding::new(host.clone(), host.clone());
    assert!(matches!(
        runner.load(&extension, &[], binding).await.unwrap(),
        LoadResult::Loaded
    ));
    assert_eq!(extension.name(), "@felan-ai/ext-context");
    let commands = runner.commands();
    let capabilities: Vec<_> = runner
        .capabilities()
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "instructions": c.instructions,
            })
        })
        .collect();
    let hooks: Vec<_> = [
        (SessionStart::NAME, runner.has_handlers::<SessionStart>()),
        (ToolResult::NAME, runner.has_handlers::<ToolResult>()),
        (Input::NAME, runner.has_handlers::<Input>()),
        (Context::NAME, runner.has_handlers::<Context>()),
    ]
    .into_iter()
    .filter_map(|(name, has)| has.then_some(name))
    .collect();
    assert!(!runner.has_handlers::<SessionCompact>());
    assert_bytes(
        &json!({
            "capabilities": capabilities,
            "hooks": hooks,
            "commands": commands.iter().map(|c| json!({"name": c.name, "description": c.command.description})).collect::<Vec<_>>(),
        }),
        &expected["registration"],
        name,
    );
    let [cmd] = commands.as_slice() else {
        panic!("Expected one command")
    };
    assert_eq!(cmd.invocation_name, "progressive-context");
    let mut ctx = ExtensionContext {
        cwd: cwd.into(),
        has_ui: true,
        ui: Some(host.clone()),
        ..Default::default()
    };
    let mut contexts = expected["contexts"].as_array().unwrap().iter();
    let mut times = HashMap::new();
    for step in case["steps"].as_array().unwrap() {
        match step["op"].as_str().unwrap() {
            "read" => {
                let path = step["path"]
                    .as_str()
                    .map(|p| json!(expand(p)))
                    .unwrap_or_else(|| step["path"].clone());
                let input = [("path".into(), path)].into_iter().collect();
                assert!(
                    runner
                        .tool_result(
                            ToolResult {
                                tool: ToolId {
                                    tool_name: step["toolName"].as_str().unwrap().into(),
                                    tool_call_id: "call".into(),
                                    parent_tool_call_id: None,
                                },
                                is_error: step["isError"].as_bool().unwrap(),
                                input,
                                content: vec![],
                                details: None,
                                structured_content: None,
                                usage: None,
                            },
                            &ctx
                        )
                        .await
                        .is_none()
                );
            }
            "input" => {
                assert!(matches!(
                    runner
                        .input(
                            Input {
                                text: expand(step["text"].as_str().unwrap()),
                                images: None,
                                source: InputSource::Interactive,
                                streaming_behavior: None,
                            },
                            &ctx
                        )
                        .await,
                    InputReply::Continue
                ));
            }
            "start" => {
                runner
                    .notify(
                        &mut SessionStart {
                            reason: StartReason::New,
                            previous_session_file: None,
                        },
                        &ctx,
                    )
                    .await
            }
            "compact" => {
                runner
                    .notify(
                        &mut SessionCompact {
                            compaction_entry: json!({}),
                            from_extension: false,
                            reason: CompactReason::Manual,
                            will_retry: false,
                        },
                        &ctx,
                    )
                    .await
            }
            "write" => put(path(step["path"].as_str().unwrap()), &step["content"]),
            "context" => {
                let original = step["messages"].as_array().unwrap().clone();
                let mut actual = runner.context(original, &ctx).await;
                let want = contexts.next().unwrap();
                assert_eq!(
                    actual.len(),
                    want.as_array().unwrap().len(),
                    "{name}: {step}"
                );
                for (got, want) in actual.iter_mut().zip(want.as_array().unwrap()) {
                    if got["role"] == "custom"
                        && got["customType"] == "pi-progressive-context"
                        && want["customType"] == "pi-progressive-context"
                    {
                        let raw = got["timestamp"].as_i64().unwrap();
                        assert!(raw > 0);
                        let id = want["timestamp"].as_i64().unwrap();
                        assert_eq!(
                            *times.entry(id).or_insert(raw),
                            raw,
                            "{name}: unstable timestamp"
                        );
                        got["timestamp"] = json!(id);
                    }
                }
                assert_bytes(&normalize(json!(actual), cwd, root), want, name);
            }
            "command" => {
                ctx.has_ui = step["hasUI"].as_bool().unwrap();
                (cmd.command.handler)("", &ctx).await.unwrap();
                ctx.has_ui = true;
            }
            op => panic!("Unknown fixture step {op}"),
        }
    }
    assert!(contexts.next().is_none());
    let trace = host.trace.lock().unwrap();
    for (field, values) in [
        ("reads", &trace.reads),
        ("statuses", &trace.statuses),
        ("notifications", &trace.notifications),
        ("stderr", &trace.stderr),
    ] {
        assert_bytes(
            &normalize(json!(values), cwd, root),
            &expected[field],
            &format!("{name}: {field}"),
        );
    }
}

fn assert_bytes(actual: &Value, expected: &Value, case: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{case}"
    );
}

fn normalize(mut value: Value, cwd: &str, root: &str) -> Value {
    fn visit(value: &mut Value, cwd: &str, root: &str) {
        match value {
            Value::String(s) => *s = s.replace(cwd, "$CWD").replace(root, "$ROOT"),
            Value::Array(values) => values.iter_mut().for_each(|v| visit(v, cwd, root)),
            Value::Object(object) => object.values_mut().for_each(|v| visit(v, cwd, root)),
            _ => (),
        }
    }
    visit(&mut value, cwd, root);
    value
}

#[tokio::test]
async fn session_and_command() {
    replay("session_and_command").await;
}
#[tokio::test]
async fn stable_anchor_and_compaction() {
    replay("stable_anchor_and_compaction").await;
}
#[tokio::test]
async fn nested_order_and_bytes() {
    replay("nested_order_and_bytes").await;
}
#[tokio::test]
async fn cli_blocks() {
    replay("cli_blocks").await;
}
#[tokio::test]
async fn containment() {
    replay("containment").await;
}
#[tokio::test]
async fn failures_and_retries() {
    replay("failures_and_retries").await;
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_reference() {
    let command = std::process::Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/generate.mjs")
        .output();
    let output = match command {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipping live context oracle: Node is missing.");
            return;
        }
        Err(err) => panic!("Could not run live context oracle: {err}"),
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.is_empty() {
        eprintln!("{stderr}");
    }
    assert!(output.status.success(), "{stderr}");
}
