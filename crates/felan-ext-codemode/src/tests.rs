use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use felan_agent::{
    AgentTool, AgentToolCall, AgentToolCallOutcome, AgentToolResult, CancellationToken, ToolUpdate,
};
use felan_extension::{
    ExtensionContext, PendingNamespaceCompletion, RegisteredTool, Registration, Runner,
    ToolExposure, ToolMetadata, ToolNamespace,
    tool_context::{ExecuteToolOptions, NestedTools},
};
use felan_models::Tool;
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use serde_json::{Map, Value, json};

use crate::{LocalCodemodeMode, catalog::Catalog, execute::Execution};

struct ToolFixture {
    declaration: Tool,
    output: Option<Value>,
}

#[async_trait]
impl AgentTool for ToolFixture {
    fn declaration(&self) -> &Tool {
        &self.declaration
    }
    fn output_schema(&self) -> Option<&Value> {
        self.output.as_ref()
    }
    async fn execute(
        &self,
        _: &str,
        _: Value,
        _: &CancellationToken,
        _: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult, String> {
        unreachable!("The nested tool host owns fixture calls")
    }
}

fn tools() -> Vec<RegisteredTool> {
    tools_from(include_str!("../tests/tools.json"))
}

fn discovery_tools() -> Vec<RegisteredTool> {
    tools_from(include_str!("../tests/discovery-tools.json"))
}

fn tools_from(input: &str) -> Vec<RegisteredTool> {
    let input = felan_json::parse(input).unwrap();
    input
        .as_array()
        .unwrap()
        .iter()
        .map(|value| RegisteredTool {
            source: "fixture".into(),
            tool: Arc::new(ToolFixture {
                declaration: serde_json::from_value(value.clone()).unwrap(),
                output: value.get("outputSchema").cloned(),
            }),
            metadata: ToolMetadata {
                exposure: match value["exposure"].as_str() {
                    Some("codemode") => ToolExposure::Codemode,
                    Some("deferred") => ToolExposure::Deferred,
                    _ => ToolExposure::Direct,
                },
                prompt_guidelines: value.get("promptGuidelines").map_or_else(Vec::new, strings),
                namespace: value.get("namespace").map(namespace_from),
                ..Default::default()
            },
        })
        .collect()
}

fn strings(value: &Value) -> Vec<String> {
    serde_json::from_value(value.clone()).unwrap()
}

fn namespace_from(ns: &Value) -> ToolNamespace {
    ToolNamespace {
        name: ns["name"].as_str().unwrap().into(),
        aliases: ns.get("aliases").map(strings),
        description: ns["description"].as_str().map(str::to_owned),
        instructions: ns["instructions"].as_str().map(str::to_owned),
    }
}

struct NamespaceFixture {
    scenario: String,
    runner: Runner,
    registration: Registration,
    tool: RegisteredTool,
    _parent: PendingNamespaceCompletion,
    current: Mutex<Option<PendingNamespaceCompletion>>,
    replacement: Mutex<Option<PendingNamespaceCompletion>>,
}

impl NamespaceFixture {
    fn new(scenario: &str) -> Self {
        let mut runner = Runner::new(|err| panic!("unexpected hook error: {}", err.event));
        let registration = runner.add_group("fixture").unwrap();
        let tool = tools_from(include_str!("../tests/pending-tools.json")).remove(0);
        let parent = registration
            .register_pending_namespace(namespace_from(
                &json!({"name":"bridge","description":"Parent bridge."}),
            ))
            .unwrap();
        let current = registration
            .register_pending_namespace(tool.metadata.namespace.clone().unwrap())
            .unwrap();
        Self {
            scenario: scenario.into(),
            runner,
            registration,
            tool,
            _parent: parent,
            current: Mutex::new(Some(current)),
            replacement: Mutex::new(None),
        }
    }

    fn connect(&self, signal: &CancellationToken) {
        if self.scenario == "pending-timeout" {
            return;
        }
        let Some(current) = self.current.lock().unwrap().take() else {
            return;
        };
        match self.scenario.as_str() {
            "pending-failed" => current.complete(Err("fixture refused".into())),
            "pending-abort" => {
                *self.current.lock().unwrap() = Some(current);
                signal.cancel();
            }
            "pending-empty" => current.complete(Ok(())),
            _ => {
                if self.scenario == "pending-replaced" {
                    let namespace = self.tool.metadata.namespace.clone().unwrap();
                    *self.replacement.lock().unwrap() = Some(
                        self.registration
                            .register_pending_namespace(namespace)
                            .unwrap(),
                    );
                }
                self.registration
                    .register_tool(self.tool.tool.clone(), self.tool.metadata.clone())
                    .unwrap();
                current.complete(Ok(()));
            }
        }
    }
}

#[derive(Default)]
struct Host {
    calls: AtomicUsize,
    slow: bool,
    discovery: bool,
    namespace: Option<NamespaceFixture>,
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
    ended: CancellationToken,
    tool_signal: std::sync::Mutex<Option<CancellationToken>>,
}

#[async_trait]
impl NestedTools for Host {
    fn callable_tools(&self) -> Result<Vec<Tool>, String> {
        Ok(self
            .registered()
            .iter()
            .map(|r| r.tool.declaration().clone())
            .collect())
    }

    async fn execute_tool(
        &self,
        parent: &str,
        name: &str,
        args: Value,
        options: ExecuteToolOptions,
    ) -> Result<AgentToolCallOutcome, String> {
        let count = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let signal = options.signal.unwrap();
        if self.slow {
            *self.tool_signal.lock().unwrap() = Some(signal.clone());
            self.started.notify_one();
            signal.cancelled().await;
            self.release.notified().await;
            self.ended.cancel();
            return Err("fixture cancelled".into());
        }
        if name == "echo" && args["message"] == "connect" {
            self.namespace.as_ref().unwrap().connect(&signal);
        }
        let (blocks, structured, is_error) = match name {
            name if self.discovery => (vec![name], None, false),
            "echo" => (
                vec![args["message"].as_str().unwrap(), "echoed"],
                None,
                false,
            ),
            "structured" => (vec!["failed"], Some(json!({"problem":"known"})), true),
            "bridge__docs__read-page" => (vec!["page"], Some(json!({"kind":"page"})), false),
            _ => (vec!["fixture failure"], None, true),
        };
        let mut result = AgentToolResult::from_iter([(
            "content".into(),
            Value::Array(
                blocks
                    .into_iter()
                    .map(|text| json!({"type":"text","text":text}))
                    .collect(),
            ),
        )]);
        if let Some(value) = structured {
            result.insert("structuredContent".into(), value);
        }
        Ok(AgentToolCallOutcome {
            tool_call: AgentToolCall {
                id: format!("{parent}/{count}"),
                name: name.into(),
                arguments: args,
                arguments_error: None,
                namespace: None,
                thought_signature: None,
            },
            result,
            is_error,
            duration_ms: None,
        })
    }
}

impl Host {
    fn registered(&self) -> Vec<RegisteredTool> {
        let mut tools = if self.discovery {
            discovery_tools()
        } else {
            tools()
        };
        if let Some(namespace) = &self.namespace {
            tools.extend(namespace.runner.tools().into_values());
        }
        tools
    }
}

fn make_runtime(dir: &Path) -> HostAgentRuntime {
    let options = HostAgentRuntimeOptions::new(dir.join("session"), dir.join("agent"));
    HostAgentRuntime::new(dir, options).unwrap()
}

fn context(id: &str, host: Arc<Host>) -> ExtensionContext {
    ExtensionContext {
        tool_call_id: Some(id.into()),
        tool_host: Some(host),
        ..Default::default()
    }
}

fn normalize(mut result: Value, temp: &Path) -> (Value, Value) {
    let mut artifacts = Map::new();
    let mut aliases = Map::new();
    for (i, block) in result["content"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        if block["type"] != "text" {
            continue;
        }
        let mut text = block["text"].as_str().unwrap().to_owned();
        if i == 0 {
            let mut lines = text.split('\n');
            let heading = lines.next().unwrap();
            let ms = lines
                .next()
                .unwrap()
                .strip_prefix("Wall time ")
                .unwrap()
                .strip_suffix(" seconds")
                .unwrap();
            assert!(ms.parse::<f64>().unwrap() >= 0.);
            text = format!(
                "{heading}\nWall time <seconds> seconds\n{}",
                lines.collect::<Vec<_>>().join("\n")
            );
        }
        for prefix in ["[Full output: ", "[Image saved to "] {
            let mut pos = 0;
            while let Some(at) = text[pos..].find(prefix) {
                let a = pos + at + prefix.len();
                let b = a + text[a..].find(" (").unwrap();
                let path = &text[a..b];
                assert_eq!(Path::new(path).parent(), Some(temp));
                let alias = aliases
                    .get(path)
                    .and_then(Value::as_str)
                    .map_or_else(|| format!("<file-{}>", aliases.len() + 1), str::to_owned);
                if !aliases.contains_key(path) {
                    artifacts.insert(
                        alias.clone(),
                        STANDARD.encode(std::fs::read(path).unwrap()).into(),
                    );
                    aliases.insert(path.into(), alias.clone().into());
                }
                text.replace_range(a..b, &alias);
                pos = a + alias.len();
            }
        }
        block["text"] = text.into();
    }
    for call in result["details"]["calls"].as_array_mut().unwrap() {
        if let Some(value) = call.get_mut("durationMs") {
            assert!(value.as_f64().unwrap() >= 0.);
            *value = "<duration>".into();
        }
    }
    if let Some(path) = result["details"].get_mut("fullOutputPath") {
        *path = aliases.get(path.as_str().unwrap()).unwrap().clone();
    }
    (result, Value::Object(artifacts))
}

async fn replay() -> Vec<(String, Value, Value)> {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let runtime = make_runtime(dir.path());
    let mut mismatches = Vec::new();
    for line in include_str!("../tests/original.jsonl").lines() {
        let case = felan_json::parse(line).unwrap();
        let mut store = Map::new();
        let code = case["code"].as_array().unwrap();
        let recorded = case["runs"].as_array().unwrap();
        assert_eq!(code.len(), recorded.len(), "{}", case["name"]);
        let runs = code.iter().zip(recorded);
        for (i, (code, expected)) in runs.enumerate() {
            let id = format!("script-{}", i + 1);
            let suite = case["suite"].as_str().unwrap_or_default();
            let host = Arc::new(Host {
                discovery: suite == "discovery",
                namespace: suite
                    .starts_with("pending-")
                    .then(|| NamespaceFixture::new(suite)),
                ..Default::default()
            });
            let context = context(&id, host.clone());
            let registered = || host.registered();
            let entries = host
                .namespace
                .as_ref()
                .map(|ns| ns.registration.pending_namespaces().unwrap())
                .unwrap_or_default();
            let mut pending = crate::pending::PendingCalls::new(entries, &registered);
            if suite == "pending-timeout" {
                pending.expire_immediately();
            }
            let token = CancellationToken::new();
            let execution = Execution {
                id: &id,
                ctx: &context,
                runtime: &runtime,
                temp: dir.path(),
                update: &|update| {
                    if let Some(namespace) = &host.namespace
                        && update["details"]["calls"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|row| {
                                row["status"] == "running"
                                    && row["name"]
                                        .as_str()
                                        .is_some_and(|name| name.starts_with("bridge__docs__"))
                            })
                    {
                        namespace.connect(&token);
                    }
                },
                catalog: Catalog::new(host.callable_tools().unwrap(), registered()),
                pending,
            };
            let mut writes = None;
            let mut actual = match execution
                .run(
                    code.as_str().unwrap(),
                    || store.clone(),
                    &token,
                    |written| {
                        writes = Some(written);
                        Ok(())
                    },
                )
                .await
            {
                Ok(result) => {
                    if let Some(writes) = &writes {
                        for key in writes["delete"].as_array().unwrap() {
                            store.shift_remove(key.as_str().unwrap());
                        }
                        store.extend(writes["set"].as_object().unwrap().clone());
                    }
                    let (result, artifacts) = normalize(Value::Object(result), dir.path());
                    json!({"result":result,"writes":writes,"artifacts":artifacts})
                }
                Err(error) => json!({"error":error}),
            };
            if suite == "pending-replaced" {
                let names = host
                    .namespace
                    .as_ref()
                    .unwrap()
                    .registration
                    .pending_namespaces()
                    .unwrap();
                actual["pending"] = json!(
                    names
                        .into_iter()
                        .map(|entry| entry.namespace.name)
                        .collect::<Vec<_>>()
                );
            }
            if felan_json::to_string(&actual) != felan_json::to_string(expected) {
                mismatches.push((
                    case["name"].as_str().unwrap().into(),
                    expected.clone(),
                    actual,
                ));
            }
        }
    }
    mismatches
}

#[tokio::test]
async fn recorded_cases() {
    let mismatches = replay().await;
    for (name, expected, actual) in &mismatches {
        eprintln!(
            "{name}\n  original: {}\n  native:   {}",
            felan_json::to_string(expected),
            felan_json::to_string(actual)
        );
    }
    assert_eq!(
        mismatches
            .iter()
            .map(|(name, _, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["memory-limit", "options-bad-json"]
    );
    let memory = &mismatches[0].2["result"];
    assert_eq!(memory["isError"], true);
    assert!(
        memory["content"][1]["text"]
            .as_str()
            .unwrap()
            .starts_with("Script error:\nInternalError: out of memory\n")
    );
    let options = &mismatches[1].2["error"];
    assert!(
        options
            .as_str()
            .unwrap()
            .ends_with("EOF while parsing an object at line 1 column 1")
    );
}

#[tokio::test]
async fn nested_start_precedes_parent_progress() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let runtime = make_runtime(dir.path());
    let host = Arc::new(Host::default());
    let ctx = context("script", host.clone());
    let updates = std::sync::Mutex::new(Vec::new());
    let execution = Execution {
        id: "script",
        ctx: &ctx,
        runtime: &runtime,
        temp: dir.path(),
        update: &|result| {
            let status = result["details"]["calls"][0]["status"].clone();
            let started = host.calls.load(Ordering::SeqCst);
            updates.lock().unwrap().push((status, started));
        },
        catalog: Catalog::new(host.callable_tools().unwrap(), tools()),
        pending: Default::default(),
    };
    execution
        .run(
            "return await tools.echo({message:'hello'})",
            Map::new,
            &CancellationToken::new(),
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(
        updates.into_inner().unwrap(),
        [(Value::Null, 0), (json!("running"), 1), (json!("ok"), 1)]
    );
}

#[tokio::test]
async fn cancellation_interrupts_the_vm_and_pending_tool_call() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let runtime = make_runtime(dir.path());
    let token = CancellationToken::new();
    let host = Arc::new(Host {
        slow: true,
        ..Default::default()
    });
    let ctx = context("script", host.clone());
    let execution = Execution {
        id: "script",
        ctx: &ctx,
        runtime: &runtime,
        temp: dir.path(),
        update: &|_| (),
        catalog: Catalog::new(host.callable_tools().unwrap(), tools()),
        pending: Default::default(),
    };
    let run = execution.run(
        "text('started'); tools.echo({message:'hello'}); while(true) {}",
        Map::new,
        &token,
        |_| Ok(()),
    );
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(run, async {
            host.started.notified().await;
            token.cancel();
        })
    })
    .await
    .unwrap();
    let result = result.unwrap();
    assert!(
        result["content"][1]["text"]
            .as_str()
            .unwrap()
            .contains("Script aborted: Execution aborted")
    );
    assert_eq!(result["details"]["calls"][0]["status"], "cancelled");
    assert!(
        host.tool_signal
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .is_cancelled()
    );
    assert!(!host.ended.is_cancelled());
    host.release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), host.ended.cancelled())
        .await
        .expect("Cancellation dropped the in-flight nested call before it could end");
}

#[test]
fn local_setting_is_opt_in() {
    use LocalCodemodeMode::{Off, On, Only};
    for (settings, expected) in [
        (json!({}), Off),
        (json!({"codemode": {}}), Off),
        (json!({"codemode": {"mode": "off"}}), Off),
        (json!({"codemode": {"mode": "on"}}), On),
        (json!({"codemode": {"mode": "only"}}), Only),
    ] {
        assert_eq!(LocalCodemodeMode::from_settings(&settings), Ok(expected));
    }
    assert!(LocalCodemodeMode::from_settings(&json!({"codemode": false})).is_err());
    assert!(LocalCodemodeMode::from_settings(&json!({"codemode": {"mode": null}})).is_err());
}

#[test]
fn loadout_matches_in_both_modes() {
    use felan_extension::ToolLoadout;
    let registered = tools_from(include_str!("../tests/prompt-tools.json"));
    let expected = felan_json::parse(include_str!("../tests/loadout.json")).unwrap();
    let expected = expected.as_array().unwrap();
    let declared = registered
        .iter()
        .filter(|tool| strings(&expected[0]["active"]).contains(&tool.tool.declaration().name))
        .cloned()
        .collect::<Vec<_>>();
    let view = ToolLoadout {
        declared: &declared,
        callable: &registered,
        registered: &registered,
    };
    for config in expected {
        let mode =
            LocalCodemodeMode::from_settings(&json!({"codemode":{"mode":config["mode"]}})).unwrap();
        let active = strings(&config["active"]);
        let change = crate::catalog::loadout(&view, mode, Some(&active)).unwrap();
        let mut actual = Map::new();
        if let Some(descriptions) = change.descriptions {
            actual.insert("descriptions".into(), json!(descriptions));
        }
        if let Some(hidden) = change.hidden_declarations {
            actual.insert("hiddenDeclarations".into(), json!(hidden));
        }
        assert_eq!(
            felan_json::to_string(&actual.into()),
            felan_json::to_string(&config["loadout"])
        );
        let mut runner = Runner::new(|_| panic!("unexpected hook error"));
        let registry = runner.add_group("fixture").unwrap();
        let _pending = config["pending"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|ns| {
                registry
                    .register_pending_namespace(namespace_from(ns))
                    .unwrap()
            })
            .collect::<Vec<_>>();
        let section = crate::catalog::section(
            &registered,
            &active,
            &registry.pending_namespaces().unwrap(),
            mode,
            config["budget"].as_f64(),
        )
        .unwrap();
        assert_eq!(json!(section), config["section"]);
    }
}
