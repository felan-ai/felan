use felan_ext_ask_user::{
    data::*, normalize_ask_user_request, prepare_ask_user_arguments, tool_declaration,
    ui::create_form,
};
use serde_json::{Value, json};
use std::path::Path;

fn parse(s: &str) -> Value {
    felan_json::parse(s).unwrap()
}
fn rows(s: &str) -> impl Iterator<Item = Value> + '_ {
    s.lines().map(parse)
}
fn same(actual: &Value, expected: &Value) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected)
    );
}
fn captured(r: Result<Value, String>) -> Value {
    match r {
        Ok(v) => json!({"value":v}),
        Err(e) => json!({"error":e}),
    }
}
fn patch(mut object: Value, patch: &Value) -> Value {
    if let Some(fields) = patch.as_object() {
        for (k, v) in fields {
            object[k] = v.clone();
        }
    }
    object
}
#[test]
fn options_and_request_normalization() {
    for c in rows(include_str!("fixtures/options.jsonl")) {
        same(&json!(normalize_ask_user_option(&c["input"])), &c["result"]);
    }
    for c in rows(include_str!("fixtures/normalization.jsonl")) {
        let input = &c["input"];
        let out = match normalize_ask_user_request(input) {
            Ok(req) => json!({"ok":true,"value":req}),
            Err(e) => json!({"ok":false,"error":e}),
        };
        same(&out, &c["result"]);
        same(&prepare_ask_user_arguments(input.clone()), &c["prepared"]);
    }
}
#[test]
fn form_codec_and_v2_contract() {
    for c in rows(include_str!("fixtures/forms.jsonl")) {
        let qs = if let Some(input) = c.get("input") {
            normalize_ask_user_request(input).unwrap().questions
        } else {
            serde_json::from_value(c["questions"].clone()).unwrap()
        };
        let form = create_form(&qs).unwrap();
        same(&form, &c["form"]);
        let mut generic = form.clone();
        generic.as_object_mut().unwrap().shift_remove("hint");
        same(&json!(read_ask_user_form(&generic)), &c["withoutHint"]);
        for row in c["reads"].as_array().unwrap() {
            same(
                &json!(read_ask_user_form(&patch(form.clone(), &row["patch"]))),
                &row["result"],
            );
        }
        if let Some(long) = c.get("longFreeform") {
            let text = long["character"]
                .as_str()
                .unwrap()
                .repeat(long["count"].as_u64().unwrap() as usize);
            let answers = json!([{"questionId":"q1","response":{"kind":"freeform","text":text}}]);
            same(
                &captured(encode_ask_user_form_answer(&form, &answers)),
                &long["result"],
            );
        }
        for row in c["encodes"].as_array().unwrap() {
            same(
                &captured(encode_ask_user_form_answer(
                    &patch(form.clone(), &row["patch"]),
                    &row["answers"],
                )),
                &row["result"],
            );
        }
        for row in c["decodes"].as_array().unwrap() {
            same(
                &captured(decode_ask_user_form_answer(
                    &read_ask_user_form(&form).unwrap(),
                    &row["answer"],
                )),
                &row["result"],
            );
        }
    }
}
fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
fn s01() -> &'static str {
    repository_text("migration/session-cases/reference/s01/provider-requests.jsonl")
}
#[cfg(unix)]
fn s04_requests() -> &'static str {
    repository_text("migration/session-cases/reference/s04/provider-requests.jsonl")
}
#[cfg(unix)]
fn s04_client() -> &'static str {
    repository_text("migration/session-cases/reference/s04/client-frames.jsonl")
}
#[cfg(unix)]
fn s04_server() -> &'static str {
    repository_text("migration/session-cases/reference/s04/server-frames.jsonl")
}
fn scripted_model() -> felan_models::Model {
    serde_json::from_value(json!({
        "id":"script", "name":"Script", "api":"openai-completions", "provider":"m1",
        "baseUrl":"http://127.0.0.1/v1", "reasoning":false, "input":["text"],
        "contextWindow":128000, "maxTokens":4096,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}
    }))
    .unwrap()
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn s01_tool_definition_bytes() {
    let body = rows(s01()).next().unwrap()["body"]
        .as_str()
        .unwrap()
        .to_owned();
    let tools = parse(&body)["tools"].take();
    let reference = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "ask_user")
        .unwrap();
    let context = felan_models::Context {
        tools: Some(vec![tool_declaration().clone()]),
        ..Default::default()
    };
    let tool = felan_models::build_request(&scripted_model(), &context, &Default::default())
        .unwrap()["tools"][0]
        .take();
    same(&tool, reference);
    assert!(body.contains(&felan_json::to_string(&tool)));
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn package_and_data_entry() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let pkg = root.join("../../original/packages/ext-ask-user");
    let manifest = parse(&std::fs::read_to_string(pkg.join("package.json")).unwrap());
    assert_eq!(manifest["license"], env!("CARGO_PKG_LICENSE"));
    for f in ["LICENSE", "NOTICE"] {
        assert_eq!(
            std::fs::read(root.join(f)).unwrap(),
            std::fs::read(pkg.join(f)).unwrap()
        );
    }
    let form = rows(include_str!("fixtures/forms.jsonl")).next().unwrap()["form"].take();
    let mut hint = form["hint"].clone();
    hint.as_object_mut().unwrap().shift_remove("data");
    same(&json!(ASK_USER_FORM_HINT), &hint);
}

fn live() -> Option<Vec<Value>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = match std::process::Command::new("node")
        .arg(root.join("tests/generate.mjs"))
        .arg("--large")
        .output()
    {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipping live ask-user oracle: Node is missing.");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if output.stdout.is_empty() {
        let reason = String::from_utf8_lossy(&output.stderr);
        assert!(reason.contains("Skipping live ask-user oracle"));
        eprintln!("{reason}");
        return None;
    }
    Some(
        parse(std::str::from_utf8(&output.stdout).unwrap())
            .as_array()
            .unwrap()
            .clone(),
    )
}
#[cfg(not(unix))]
#[test]
fn live_node_oracle() {
    live();
}

#[cfg(unix)]
mod extension {
    use super::*;
    use async_trait::async_trait;
    use felan_agent::{AgentTool, CancellationToken, ToolExecutionMode};
    use felan_ext_ask_user::{AskUserExecution, AskUserExtension, AskUserHost, AskUserRequest};
    use felan_extension::{hooks::CustomMessage, ui::*, *};
    use felan_models::Model;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use std::sync::{Arc, Mutex};

    struct Actions;
    #[async_trait]
    impl HostActions for Actions {
        fn context(&self) -> ExtensionContext {
            ExtensionContext {
                session_id: "session-1".into(),
                ..Default::default()
            }
        }
        fn refresh_tools(&self) -> Result<()> {
            Ok(())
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
        async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
            unreachable!()
        }
        fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
            unreachable!()
        }
    }
    async fn load(ext: AskUserExtension, ui: Arc<dyn ExtensionUi>) -> Runner {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let runtime =
            HostAgentRuntime::new(root, HostAgentRuntimeOptions::new(root, root)).unwrap();
        let mut b = Binding::new(Arc::new(runtime), Arc::new(Actions));
        b.ui = ui;
        let mut r = Runner::default();
        assert!(matches!(
            r.load(&ext, &[], b).await.unwrap(),
            LoadResult::Loaded
        ));
        r
    }
    fn tool(r: &Runner) -> Arc<dyn AgentTool> {
        r.tools()["ask_user"].tool.clone()
    }
    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn registers_portable_sequential_tool() {
        let ext = AskUserExtension::default();
        assert!(ext.config_definition().is_none());
        assert!(ext.service_requirements().required.is_empty());
        assert!(ext.service_requirements().optional.is_empty());
        let pkg = parse(repository_text(
            "original/packages/ext-ask-user/package.json",
        ));
        assert_eq!(pkg["name"], ext.name());
        let r = load(ext, Arc::new(UnavailableUi)).await;
        let def = parse(include_str!("../src/definition.json"));
        let [c] = r.capabilities() else {
            panic!("expected one capability")
        };
        same(
            &json!({"id":c.id,"instructions":c.instructions}),
            &def["capability"],
        );
        let tools = r.tools();
        assert_eq!(tools.len(), 1);
        let t = &tools["ask_user"];
        same(&json!(t.tool.declaration()), &def["declaration"]);
        assert_eq!(t.tool.label(), def["label"]);
        assert_eq!(t.tool.execution_mode(), Some(ToolExecutionMode::Sequential));
        same(&json!(t.metadata.prompt_snippet), &def["promptSnippet"]);
        same(
            &json!(t.metadata.prompt_guidelines),
            &def["promptGuidelines"],
        );
        for c in rows(include_str!("fixtures/normalization.jsonl")) {
            same(
                &t.tool.prepare_arguments(c["input"].clone()).unwrap(),
                &c["prepared"],
            );
        }
    }
    #[tokio::test]
    async fn prepared_proxy_arguments_pass_agent_validation() {
        let c = rows(include_str!("fixtures/uiCases.jsonl"))
            .find(|c| c["input"]["question"].is_string() && c["input"]["questions"].is_array())
            .unwrap();
        let r = load(AskUserExtension::default(), Arc::new(UnavailableUi)).await;
        let args =
            json!({"type":"toolCall", "id":"call", "name":"ask_user", "arguments":c["input"]});
        let call = serde_json::from_value(args.clone()).unwrap();
        let ctx = felan_agent::AgentContext {
            tools: vec![tool(&r)],
            ..Default::default()
        };
        let cfg = felan_agent::AgentLoopConfig::new(scripted_model());
        let out = felan_agent::run_tool_call(
            &call,
            &json!({"role":"assistant","content":[args]}),
            &ctx,
            None,
            &cfg,
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap();
        same(&json!(out.result), &c["result"]);
    }
    struct Host {
        case: Value,
        seen: Mutex<Vec<Value>>,
    }
    #[async_trait]
    impl AskUserHost for Host {
        async fn ask(&self, req: &AskUserRequest, ex: AskUserExecution<'_>) -> Result<Value> {
            self.seen
                .lock()
                .unwrap()
                .push(json!({"request":req,"requestId":ex.request_id,"sessionId":ex.session_id}));
            for p in self.case["progress"].as_array().unwrap() {
                (ex.report_progress)(p);
            }
            if self.case["abort"] == "during" {
                ex.signal.cancel();
                return std::future::pending().await;
            }
            if self.case["abort"] == "immediate" {
                ex.signal.cancel();
            }
            if let Some(e) = self.case["failure"].as_str() {
                return Err(e.into());
            }
            Ok(self.case["outcome"].clone())
        }
    }
    #[tokio::test]
    async fn host_execution_progress_and_abort() {
        for c in rows(include_str!("fixtures/hostCases.jsonl")) {
            let host = Arc::new(Host {
                case: c.clone(),
                seen: Mutex::default(),
            });
            let r = load(
                AskUserExtension::with_host(host.clone()),
                Arc::new(UnavailableUi),
            )
            .await;
            let signal = CancellationToken::new();
            if c["abort"] == "before" {
                signal.cancel();
            }
            let updates = Mutex::new(Vec::new());
            let out = tool(&r)
                .execute("call", c["input"].clone(), &signal, &|u| {
                    updates.lock().unwrap().push(u)
                })
                .await
                .unwrap();
            same(&json!(out), &c["result"]);
            same(&json!(*host.seen.lock().unwrap()), &c["seen"]);
            same(&json!(updates.into_inner().unwrap()), &c["updates"]);
        }
    }
    struct Ui {
        outcome: UiRequestResult,
        abort: bool,
        calls: Mutex<Vec<(Value, Value)>>,
    }
    #[async_trait]
    impl ExtensionUi for Ui {
        fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
            unreachable!()
        }
        async fn notify(&self, _: UiStatusSeverity, _: &str) -> Result<()> {
            unreachable!()
        }
        async fn status(&self, _: UiStatus) -> Result<()> {
            unreachable!()
        }
        async fn remove_status(&self, _: &str) -> Result<()> {
            unreachable!()
        }
        async fn present(
            &self,
            _: UiActionSource,
            _: PresentOptions,
        ) -> Result<Arc<dyn ElementHandle>> {
            unreachable!()
        }
        async fn request(&self, form: UiForm, o: RequestOptions) -> Result<UiRequestResult> {
            let signal = o.signal.unwrap();
            assert!(!signal.is_cancelled());
            if self.abort {
                signal.cancel();
            }
            assert!(o.transient.is_none() && o.audience.is_none());
            let mut options = json!({"deferrable":o.deferrable});
            if let Some(t) = o.timeout_ms {
                options["timeoutMs"] = json!(t);
            }
            self.calls.lock().unwrap().push((json!(form), options));
            Ok(self.outcome.clone())
        }
    }
    async fn run_ui(c: &Value, full: bool) {
        let outcome = match serde_json::from_value(c["outcome"].clone()) {
            Ok(o) => o,
            Err(_) => {
                assert!(
                    c["outcome"]["state"] == "invented" || c["outcome"]["reason"] == "invented"
                );
                assert_eq!(c["result"]["isError"], true);
                return;
            }
        };
        let ui = Arc::new(Ui {
            outcome,
            abort: c["abort"] == "during",
            calls: Mutex::default(),
        });
        let r = load(AskUserExtension::default(), ui.clone()).await;
        let signal = CancellationToken::new();
        if c["abort"] == "before" {
            signal.cancel();
        }
        let out = tool(&r)
            .execute("call", c["input"].clone(), &signal, &|_| {})
            .await
            .unwrap();
        same(&json!(out), &c["result"]);
        assert_eq!(
            signal.is_cancelled(),
            matches!(c["abort"].as_str(), Some("before" | "during"))
        );
        let calls = ui.calls.lock().unwrap();
        let expected = c["calls"].as_array().unwrap();
        assert_eq!(calls.len(), expected.len());
        for ((form, options), e) in calls.iter().zip(expected) {
            if full {
                assert_eq!(form, &e["form"]);
                same(options, &e["options"]);
                same(
                    &create_form(&normalize_ask_user_request(&c["input"]).unwrap().questions)
                        .unwrap(),
                    &e["form"],
                );
            } else {
                same(options, e);
            }
        }
    }
    #[tokio::test]
    async fn generic_ui_results() {
        for c in rows(include_str!("fixtures/uiCases.jsonl")) {
            run_ui(&c, false).await;
        }
    }
    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn live_node_oracle_and_large_forms() {
        if let Some(cases) = live() {
            for c in cases {
                run_ui(&c, true).await;
            }
        }
    }
    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn s04_interaction_and_provider_reply() {
        let body = parse(
            rows(s04_requests()).nth(1).unwrap()["body"]
                .as_str()
                .unwrap(),
        );
        let messages = body["messages"].as_array().unwrap();
        let call = messages.iter().find_map(|m| m.get("tool_calls")).unwrap()[0].clone();
        let args = parse(call["function"]["arguments"].as_str().unwrap());
        let req = normalize_ask_user_request(&args).unwrap();
        let frame = rows(s04_server())
            .find(|e| e["frame"]["change"]["type"] == "interaction.requested")
            .unwrap();
        let form = &frame["frame"]["change"]["interaction"]["request"]["form"];
        same(&create_form(&req.questions).unwrap(), form);
        let client = rows(s04_client())
            .find(|e| e["frame"]["op"] == "interaction.answer")
            .unwrap();
        let a = &client["frame"]["params"]["answer"];
        same(
            &encode_ask_user_form_answer(
                form,
                &decode_ask_user_form_answer(&read_ask_user_form(form).unwrap(), a).unwrap(),
            )
            .unwrap(),
            a,
        );
        let ui = Arc::new(Ui {
            outcome: UiRequestResult::Answered {
                answer: serde_json::from_value(a.clone()).unwrap(),
            },
            abort: false,
            calls: Mutex::default(),
        });
        let r = load(AskUserExtension::default(), ui.clone()).await;
        let out = tool(&r)
            .execute(
                call["id"].as_str().unwrap(),
                args,
                &CancellationToken::new(),
                &|_| {},
            )
            .await
            .unwrap();
        assert_eq!(&ui.calls.lock().unwrap()[0].0, form);
        same(
            &json!({"role":"tool","content":out["content"][0]["text"],"tool_call_id":call["id"]}),
            messages.iter().find(|m| m["role"] == "tool").unwrap(),
        );
    }
}
