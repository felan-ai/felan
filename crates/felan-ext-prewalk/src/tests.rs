use super::*;
use felan_extension::{automation::*, ui::*};
use felan_models::ModelRegistry;
mod runtime;
use runtime::Runtime;
use std::{
    collections::VecDeque,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

fn fixture(s: &str) -> Vec<Value> {
    felan_json::parse(s).unwrap().as_array().unwrap().clone()
}
fn eq(a: &Value, b: &Value) {
    assert_eq!(felan_json::to_string(a), felan_json::to_string(b));
}
#[test]
fn arming_tools() {
    for c in fixture(include_str!("../tests/arming.json")) {
        let ok = c["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| state::mutation(n.as_str().unwrap()));
        let v = if ok {
            json!({"ok":true})
        } else {
            json!({"ok":false,"reason":state::NO_MUTATION})
        };
        eq(&v, &c["result"]);
    }
}
#[test]
fn context_returns_new_messages_so_the_runner_replays_the_system_prompt() {
    let source: felan_extension::hooks::ContextMessages = [
        json!({"role":"custom","customType":"felan-memory-context","content":"memory","timestamp":1}),
        json!({"role":"user","content":"Hello","timestamp":2}),
    ]
    .into_iter()
    .map(felan_extension::hooks::ContextMessage::from)
    .collect();
    let returned = context::build(&source, &mut State::default());
    assert_eq!(returned.len(), source.len());
    for (kept, original) in returned.iter().zip(&source) {
        eq(&kept.snapshot(), &original.snapshot());
        kept.edit(|v| v["edited"] = json!(true));
        assert!(original.snapshot().get("edited").is_none());
    }
}
#[test]
fn turn_reduction() {
    for c in fixture(include_str!("../tests/reductions.json")) {
        let o = &c["options"];
        let mut run = Run::new(
            o["handoffArmed"] != false,
            o["taskGateRequired"] == true,
            o["reviewRequired"] == true,
        );
        for t in c["steps"].as_array().unwrap() {
            if t["begin"] == true {
                run.begin(true)
            }
            if t["approve"] == true {
                run.review_approved = true
            }
            for call in t["calls"].as_array().unwrap() {
                run.call(
                    call[0].as_str().unwrap(),
                    call[1].as_str().unwrap(),
                    call.get(2).and_then(Value::as_str),
                )
            }
            let (h, n) = run.reduce(t["results"].as_array().unwrap(), t["allow"] == true);
            eq(
                &json!({"state":run,"shouldHandoff":h,"shouldContinue":n}),
                &t["decision"],
            );
        }
    }
}
#[test]
fn planner_profiles() {
    for c in fixture(include_str!("../tests/profiles.json")) {
        let current: Option<Model> = serde_json::from_value(c["current"].clone()).unwrap();
        let models: Vec<Model> = serde_json::from_value(c["models"].clone()).unwrap();
        let got = models::profiles(current.as_ref(), &models, c["thinking"].as_str().unwrap());
        let actual: Vec<_> = got
            .iter()
            .map(|p| json!({"model":key(&p.model),"tier":p.tier,"thinking":p.thinking}))
            .collect();
        eq(&json!(actual), &c["result"]);
    }
}
#[test]
fn verification_evidence() {
    for c in fixture(include_str!("../tests/evidence.json")) {
        let state = json!({"request":"Fix this build","tasks":[],"session":evidence::snapshot(c["messages"].as_array().unwrap().clone()),"final_message":"Done"});
        eq(&state, &c["state"]);
        assert_eq!(
            classification::verified_verdict(&state, Some("done")),
            c["verdict"].as_str()
        );
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_oracle() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    match std::process::Command::new("node").arg(script).status() {
        Ok(s) => assert!(s.success()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing; replayed checked-in Prewalk cases")
        }
        Err(e) => panic!("{e}"),
    }
}
#[derive(Default)]
struct Host {
    ctx: Mutex<ExtensionContext>,
    active: Mutex<Vec<String>>,
    trace: Mutex<Vec<Value>>,
    answers: Mutex<VecDeque<Value>>,
    pause_model: AtomicBool,
    contribution: Mutex<Option<Arc<dyn ClassificationContribution>>>,
    pause: AtomicBool,
    entered: Notify,
    finish: Notify,
    signal: Mutex<Option<CancellationToken>>,
}
impl Host {
    fn record(&self, v: Value) {
        self.trace.lock().unwrap().push(v)
    }
}
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        self.ctx.lock().unwrap().clone()
    }
    fn send_message(&self, m: CustomMessage, _: MessageOptions) -> Result<()> {
        self.record(json!(["send", m]));
        Ok(())
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        Ok(self.active.lock().unwrap().clone())
    }
    fn set_active_tools(&self, t: Vec<String>) -> Result<()> {
        self.record(json!(["tools", t]));
        *self.active.lock().unwrap() = t;
        Ok(())
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, m: Model, update: bool) -> Result<bool> {
        self.record(json!(["model",m.id,{"updateDefault":update}]));
        if self.pause_model.swap(false, Ordering::AcqRel) {
            self.entered.notify_one();
            self.finish.notified().await;
        }
        self.ctx.lock().unwrap().model = Some(m);
        Ok(true)
    }
    fn set_thinking_level(&self, l: &str, update: bool) -> Result<()> {
        self.record(json!(["thinking",l,{"updateDefault":update}]));
        self.ctx.lock().unwrap().thinking_level = Some(l.into());
        Ok(())
    }
}
#[async_trait]
impl TurnClassification for Host {
    fn register(&self, c: Arc<dyn ClassificationContribution>) -> Result<()> {
        *self.contribution.lock().unwrap() = Some(c);
        Ok(())
    }
    async fn result(
        &self,
        id: &str,
        r: &ClassificationRequest,
        ctx: &ExtensionContext,
    ) -> Result<Option<felan_runtime::ClassifierEvaluation>> {
        let c = self.contribution.lock().unwrap().clone().unwrap();
        let prepared = c
            .prepare(
                r,
                &SessionEvidence {
                    conversation: vec![],
                    tool_activity: vec![],
                },
                ctx,
                &CancellationToken::new(),
            )
            .await?
            .unwrap();
        self.record(json!(["classification",id,{"prompt":r.prompt,"imageCount":r.image_count},{"questions":prepared.questions,"state":prepared.state}]));
        Ok(Some(serde_json::from_value(json!({"answers":{"route":{"type":"choice","choice":"prewalk"},"planner":{"type":"choice","choice":"p1"}}})).unwrap()))
    }
}
impl SelectionAutomation for Host {
    fn owner(&self) -> Option<String> {
        None
    }
    fn is_automated(&self) -> bool {
        false
    }
    fn acquire(&self, _: &str) -> Release {
        Box::new(|| {})
    }
    fn on_manual_thinking_selection(&self, _: Arc<dyn Fn() + Send + Sync>) -> Release {
        Box::new(|| {})
    }
}
#[async_trait]
impl ContextUi for Host {
    fn present(&self, p: PresentationChange<'_>) -> Result<()> {
        match p {
            PresentationChange::Notify(l, m) => self.record(json!(["notify", m, l])),
            PresentationChange::Status(k, t) => self.record(json!(["status", k, t])),
            _ => panic!("unexpected presentation"),
        };
        Ok(())
    }
    fn tools_expanded(&self) -> Result<bool> {
        Ok(false)
    }
    async fn dialog(&self, _: Dialog, _: RequestOptions) -> Result<Option<DialogAnswer>> {
        panic!("unexpected legacy dialog")
    }
}
#[async_trait]
impl ExtensionUi for Host {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        true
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
    async fn request(&self, f: UiForm, o: RequestOptions) -> Result<UiRequestResult> {
        let mut wire = f.wire().clone();
        if wire["markdown"].as_str().is_some_and(|s| s.len() > 1000) {
            use sha2::{Digest, Sha256};
            let markdown = wire
                .as_object_mut()
                .unwrap()
                .shift_remove("markdown")
                .unwrap();
            let text = markdown.as_str().unwrap();
            self.record(json!([
                "large-request",
                wire,
                text.len(),
                Sha256::digest(text)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ]));
        } else {
            self.record(json!(["request", wire]));
        }
        if self.pause.load(Ordering::Acquire) {
            *self.signal.lock().unwrap() = o.signal;
            self.entered.notify_one();
            self.finish.notified().await;
        }
        let mut value = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| json!({"state":"cancelled","reason":"unsupported"}));
        if value["state"] == "answered"
            && let Some(answer) = value["answer"].as_object_mut()
        {
            answer.insert("kind".into(), json!("form"));
        }
        serde_json::from_value(value).map_err(|e| e.to_string())
    }
}
struct Probe(bool, Mutex<Option<Arc<Flow>>>);
#[async_trait]
impl Extension for Probe {
    fn name(&self) -> &str {
        PACKAGE
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        PrewalkExtension.config_definition()
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let flow = Flow::new(&init.api, self.0, |_| Ok(true));
        *self.1.lock().unwrap() = Some(flow.clone());
        flow.register(init)
    }
}
struct Fixture {
    runner: Runner,
    host: Arc<Host>,
    flow: Arc<Flow>,
    runtime: Arc<Runtime>,
    _dir: tempfile::TempDir,
}
impl Fixture {
    async fn new(c: &Value) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("felan-prewalk-test-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path();
        let runtime = Arc::new(Runtime {
            root: root.to_owned(),
            enabled: c["classifier"] == true || c["label"] == "entry-route",
            logger: felan_runtime::create_silent_logger(),
            calls: Default::default(),
        });
        let probe = Probe(c["child"] == true, Default::default());
        let mut runner = Runner::new(|e| panic!("{}: {}", e.event, e.error));
        let host = Arc::new(Host::default());
        let mut binding = Binding::new(runtime.clone(), host.clone());
        binding.ui = host.clone();
        binding.automation.selection = Some(host.clone());
        if c["label"] == "entry-route" {
            binding.automation.turn_classification = Some(host.clone())
        }
        runner
            .load(
                &probe,
                &[ConfigOverride {
                    extension_id: "prewalk".into(),
                    values: c["overrides"].as_object().cloned().unwrap_or_default(),
                    source: "fixture".into(),
                }],
                binding,
            )
            .await
            .unwrap();
        std::fs::write(root.join("models.json"),felan_json::to_string(&json!({"providers":{"openai-codex":{"baseUrl":"https://invalid.example","api":"openai-completions","apiKey":"fixture","models":[{"id":"gpt-6-sol","reasoning":true,"thinkingLevelMap":{"xhigh":"xhigh","max":"max"}},{"id":"gpt-6-luna","reasoning":true}]}}}))).unwrap();
        let registry = ModelRegistry::load(root);
        assert!(
            registry.diagnostics().is_empty(),
            "{:?}",
            registry.diagnostics()
        );
        let registry = runner.model_registry(Arc::new(registry));
        let model = registry.find("openai-codex", "gpt-6-sol").unwrap();
        *host.ctx.lock().unwrap() = ExtensionContext {
            ui: Some(host.clone()),
            model_registry: Some(Arc::new(registry)),
            model: Some(model),
            thinking_level: Some("high".into()),
            mode: match c["mode"].as_str() {
                Some("json") => Mode::Json,
                Some("print") => Mode::Print,
                _ => Mode::Tui,
            },
            has_ui: !matches!(c["mode"].as_str(), Some("print" | "json")),
            ..Default::default()
        };
        *host.active.lock().unwrap() = ["read", "write", "enter_prewalk", "exit_plan_mode"]
            .map(str::to_owned)
            .to_vec();
        *host.answers.lock().unwrap() = c["answers"].as_array().cloned().unwrap_or_default().into();
        runner
            .notify(
                &mut SessionStart {
                    reason: StartReason::Startup,
                    previous_session_file: None,
                },
                &host.context(),
            )
            .await;
        Self {
            host,
            runner,
            flow: probe.1.into_inner().unwrap().unwrap(),
            runtime,
            _dir: dir,
        }
    }
    async fn execute(&self, name: &str, args: Value, signal: &CancellationToken) -> Result<Value> {
        self.runner.tools()[name]
            .tool
            .execute("tool", args, signal, &|_| {})
            .await
            .map(Value::Object)
    }
    async fn shutdown(&self) {
        self.runner
            .notify(
                &mut SessionShutdown {
                    reason: ShutdownReason::Quit,
                    target_session_file: None,
                },
                &self.host.context(),
            )
            .await;
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.host.ctx.lock().unwrap().ui = None;
    }
}
#[tokio::test]
async fn lifecycle() {
    for c in fixture(include_str!("../tests/lifecycle.json")) {
        let f = Fixture::new(&c).await;
        let runner = &f.runner;
        let host = &f.host;
        let cap = &runner.capabilities()[0];
        assert_eq!(cap.instructions, DEFINITIONS["capability"]["instructions"]);
        for (t, d) in runner
            .tools()
            .values()
            .zip(DEFINITIONS["tools"].as_array().unwrap())
        {
            let tdef = t.tool.declaration();
            eq(&tdef.parameters, &d["parameters"]);
            assert_eq!(tdef.name, d["name"]);
            assert_eq!(tdef.description, d["description"]);
            assert_eq!(t.tool.label(), d["label"]);
            assert_eq!(
                t.metadata.prompt_snippet.as_deref(),
                d["promptSnippet"].as_str()
            );
        }
        let cmd = &runner.commands()[0];
        assert_eq!(
            cmd.command.description.as_deref(),
            DEFINITIONS["command"]["description"].as_str()
        );
        assert!(cmd.get_argument_completions.is_none());
        for a in c["actions"].as_array().unwrap() {
            let ctx = host.context();
            match a[0].as_str().unwrap() {
                "hold" => host.record(json!(["hold", runner.run_hold_refusals()])),
                "before" => {
                    let mut e = BeforeAgentStart::new(
                        Trigger::User {
                            prompt: a[1].as_str().unwrap().to_owned(),
                            images: None,
                        },
                        Default::default(),
                        Arc::new(|_| Ok(String::new())),
                    );
                    host.record(json!([
                        "before",
                        runner.before_agent_start(&mut e, &ctx).await
                    ]));
                }
                "large" => {
                    let spec = &a[1];
                    let plan = spec[0]
                        .as_str()
                        .unwrap()
                        .repeat(spec[1].as_u64().unwrap() as usize)
                        + spec[2].as_str().unwrap();
                    let r = f
                        .execute(
                            "exit_plan_mode",
                            json!({"plan":plan}),
                            &CancellationToken::new(),
                        )
                        .await;
                    host.record(match r {
                        Ok(v) => json!(["result", v]),
                        Err(e) => json!(["error", e]),
                    });
                }
                "tool" => {
                    let r = f
                        .execute(
                            a[1].as_str().unwrap(),
                            a[2].clone(),
                            &CancellationToken::new(),
                        )
                        .await;
                    host.record(match r {
                        Ok(v) => json!(["result", v]),
                        Err(e) => json!(["error", e]),
                    });
                }
                "command" => (cmd.command.handler)(a[1].as_str().unwrap(), &ctx)
                    .await
                    .unwrap(),
                "context" => {
                    let mut result = runner
                        .context(
                            a.get(1)
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_else(|| {
                                    vec![json!({"role":"user","timestamp":1,"content":"Task"})]
                                }),
                            &ctx,
                        )
                        .await;
                    for m in &mut result {
                        if m["role"] == "custom" {
                            m["timestamp"] = json!(0);
                        }
                    }
                    host.record(json!(["context", result]));
                }
                "begin" => {
                    runner
                        .notify(
                            &mut TurnStart {
                                turn_index: 1,
                                timestamp: 1,
                            },
                            &ctx,
                        )
                        .await
                }
                "call" => {
                    runner
                        .tool_call(
                            &mut ToolCall {
                                tool: ToolId {
                                    tool_name: a[1].as_str().unwrap().into(),
                                    tool_call_id: "x".into(),
                                    parent_tool_call_id: None,
                                },
                                input: Default::default(),
                            },
                            &ctx,
                        )
                        .await
                        .unwrap();
                }
                op @ ("turn" | "race") => {
                    let mut e = TurnEnd {
                        state: Default::default(),
                        outcome: Outcome::Completed,
                        turn_index: 0,
                        message: json!({"role":"assistant","stopReason":"toolUse","content":[]}),
                        tool_results: vec![json!({"toolCallId":"x","isError":false})],
                        message_entry_id: "m".into(),
                        tool_result_entry_ids: vec!["r".into()],
                    };
                    let work = runner
                        .boundary(&mut e, &ctx, |_| Box::pin(async { Ok(Default::default()) }));
                    if op == "race" {
                        host.pause_model.store(true, Ordering::Release);
                        let manual = async {
                            host.entered.notified().await;
                            host.ctx.lock().unwrap().thinking_level = Some("xhigh".into());
                            let ctx = host.context();
                            runner
                                .notify(
                                    &mut ModelSelect {
                                        model: ctx.model.clone().unwrap(),
                                        previous_model: None,
                                        source: ModelSelectSource::Cycle,
                                    },
                                    &ctx,
                                )
                                .await;
                            host.finish.notify_one();
                        };
                        let (result, _) = tokio::join!(work, manual);
                        result.unwrap();
                    } else {
                        work.await.unwrap();
                    }
                }
                "settle" => {
                    runner
                        .notify(&mut AgentSettled { aborted: false }, &ctx)
                        .await
                }
                _ => panic!("unknown case operation"),
            }
        }
        f.shutdown().await;
        let trace = host.trace.lock().unwrap();
        assert_eq!(
            trace.len(),
            c["trace"].as_array().unwrap().len(),
            "{}: {:?}",
            c["label"],
            *trace
        );
        for (a, b) in trace.iter().zip(c["trace"].as_array().unwrap()) {
            eq(a, b);
        }
    }
}

#[tokio::test]
async fn cancelled_reviews_drain_before_shutdown() {
    for case in fixture(include_str!("../tests/cancellations.json")) {
        let f = Fixture::new(&json!({"overrides":{"entryApproval":"allow","planReview":"ask"},"answers":[{"state":"answered","answer":{"kind":"form","actionId":"approve","values":{},"outcome":"submit"}}]})).await;
        let cancel = CancellationToken::new();
        f.execute("enter_prewalk", json!({}), &cancel)
            .await
            .unwrap();
        f.host.pause.store(true, Ordering::Release);
        let shutdown = case["shutdown"] == true;
        let drained = AtomicBool::new(false);
        let review = f.execute("exit_plan_mode", json!({"plan":"Plan"}), &cancel);
        let interrupt = async {
            f.host.entered.notified().await;
            if shutdown {
                f.shutdown().await;
                drained.store(true, Ordering::Release);
            } else {
                cancel.cancel();
            }
        };
        let release = async {
            let signal = f.host.signal.lock().unwrap().clone().unwrap();
            signal.cancelled().await;
            assert_eq!(json!(signal.is_cancelled()), case["forwarded"]);
            assert_eq!(json!(drained.load(Ordering::Acquire)), case["drained"]);
            f.host.finish.notify_one();
        };
        let (result, _, _) = tokio::join!(biased;review,interrupt,release);
        assert_eq!(json!(result.unwrap_err()), case["error"]);
        if !shutdown {
            assert!(!f.runner.run_hold_refusals().is_empty());
            f.host.pause.store(false, Ordering::Release);
            let next = f
                .execute(
                    "exit_plan_mode",
                    json!({"plan":"Plan"}),
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(next["details"]["decision"], "dismissed");
            f.shutdown().await;
        }
    }
}

#[tokio::test]
async fn classifier_requests() {
    let f = Fixture::new(&json!({"classifier":true})).await;
    for c in fixture(include_str!("../tests/evidence.json")) {
        let shared = json!({"request":"Fix this build","tasks":[]});
        let session = evidence::snapshot(c["messages"].as_array().unwrap().clone());
        let mut depth = shared.clone();
        depth["session"] = session;
        let mut final_state = depth.clone();
        final_state["final_message"] = json!("Done");
        for (k, name, state) in [
            ("depth", "exploration-depth", &depth),
            ("tier", "implementation-profile", &shared),
            ("verdict", "completion", &final_state),
        ] {
            let choices = f.flow.ask(&f.host.context(), name, k, state).await.unwrap();
            if k == "verdict" {
                assert_eq!(
                    classification::verified_verdict(state, choices[k].as_str()),
                    c["verdict"].as_str()
                );
            }
        }
        eq(
            &json!(std::mem::take(&mut *f.runtime.calls.lock().unwrap())),
            &c["calls"],
        );
    }
    f.shutdown().await;
}

#[tokio::test]
async fn public_extension_metadata() {
    let extension = PrewalkExtension;
    let definition = extension.config_definition().unwrap();
    let mut fields = json!({});
    for (name, field) in &definition.fields {
        let mut metadata = json!({"type":match field.kind{FieldType::Boolean=>"boolean",FieldType::String=>"string",_=>panic!("unexpected field type")},"default":field.default,"description":field.description});
        if let Some(values) = &field.values {
            metadata["values"] = json!(values);
        }
        fields[name] = metadata;
    }
    eq(
        &json!({"id":definition.id,"title":definition.title,"fields":fields}),
        &DEFINITIONS["config"],
    );
    let requirements = extension.service_requirements();
    assert!(requirements.required.is_empty());
    eq(
        &json!(
            requirements
                .optional
                .iter()
                .map(|k| json!({"id":k.id(),"major":k.major(),"key":k.to_string()}))
                .collect::<Vec<_>>()
        ),
        &DEFINITIONS["services"]["optional"],
    );
    let f = Fixture::new(&Value::Null).await;
    let mut runner = Runner::default();
    runner
        .load(
            &extension,
            &[],
            Binding::new(f.runtime.clone(), f.host.clone()),
        )
        .await
        .unwrap();
    let hooks = std::collections::BTreeSet::from_iter(
        DEFINITIONS["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap()),
    );
    macro_rules! registered {($($h:ty),+) => {{$(assert!(runner.has_handlers::<$h>());)+ [$(<$h>::NAME),+]}}}
    let actual = registered!(
        SessionShutdown,
        SessionStart,
        Input,
        BeforeAgentStart,
        Context,
        TurnStart,
        ToolCall,
        TurnEnd,
        AgentBeforeSettle,
        MessageEnd,
        ModelSelect,
        ThinkingLevelSelect,
        AgentSettled
    );
    assert_eq!(hooks, actual.into_iter().collect());
    assert_eq!(
        runner.tools().len(),
        DEFINITIONS["tools"].as_array().unwrap().len()
    );
    for (tool, def) in runner
        .tools()
        .values()
        .zip(DEFINITIONS["tools"].as_array().unwrap())
    {
        assert_eq!(
            tool.tool.execution_mode(),
            Some(ToolExecutionMode::Sequential)
        );
        assert_eq!(def["executionMode"], "sequential");
    }
    assert_eq!(runner.commands().len(), 1);
    let config = resolve_configs(
        &[definition],
        &[ConfigOverride {
            extension_id: "prewalk".into(),
            values: json!({"targetModel":"not-a-tier"})
                .as_object()
                .unwrap()
                .clone(),
            source: "fixture".into(),
        }],
    );
    assert!(
        config
            .unwrap_err()
            .contains("must be a model tier or provider/model-id")
    );
    f.shutdown().await;
}
