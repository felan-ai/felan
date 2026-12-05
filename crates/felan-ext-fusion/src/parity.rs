use super::*;
use felan_extension::{
    Binding, HostActions, Runner,
    config::{ConfigOverride, resolve_configs},
    services::*,
    ui::*,
};
use felan_models::{
    AssistantMessage, AssistantMessageEventStream, Context, Model, ModelReference, Usage,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
fn data(s: &str) -> Value {
    felan_json::parse(s).unwrap()
}
fn same(a: &Value, b: &Value) {
    assert_eq!(felan_json::to_string(a), felan_json::to_string(b));
}
#[test]
fn configuration_and_reviews() {
    let schema = config::definition();
    let configs = resolve_configs(&[schema], &[]).unwrap();
    assert_eq!(
        json!(configs["fusion"]),
        data(include_str!("../tests/defaults.json"))
    );
    let requirements = FusionExtension.service_requirements();
    assert!(requirements.required.is_empty());
    assert_eq!(requirements.optional, vec![MODELS_SERVICE.key()]);
    for r in data(include_str!("../tests/config.json"))
        .as_array()
        .unwrap()
    {
        assert_eq!(
            config::validate(string(&r["key"]), &r["input"]).as_deref(),
            r["error"].as_str()
        );
    }
    for c in data(include_str!("../tests/reviews.json"))
        .as_array()
        .unwrap()
    {
        let r = &c["review"];
        assert_eq!(review::valid(r), c["valid"]);
        same(&json!(review::pages(r)), &c["pages"]);
        assert_eq!(
            review::compare(string(&r["prompt"]), r["answers"].as_array().unwrap()),
            c["compare"]
        );
        assert_eq!(review::synthesize(r, None), c["fuse"]);
        assert_eq!(review::synthesize(r, Some("Use evidence.")), c["custom"]);
    }
}
#[test]
fn review_boundaries() {
    fn unpack(runs: &Value) -> String {
        runs.as_array()
            .unwrap()
            .iter()
            .map(|v| {
                if let Some(s) = v.as_str() {
                    s.to_owned()
                } else {
                    string(&v["char"]).repeat(v["count"].as_u64().unwrap() as usize)
                }
            })
            .collect()
    }
    fn expand(v: &mut Value) {
        match v {
            Value::Object(o) if o.contains_key("runs") => *v = unpack(&o["runs"]).into(),
            Value::Object(o) => o.values_mut().for_each(expand),
            Value::Array(a) => a.iter_mut().for_each(expand),
            _ => {}
        }
    }
    for c in data(include_str!("../tests/boundaries.json"))
        .as_array()
        .unwrap()
    {
        let mut r = c["review"].clone();
        expand(&mut r);
        assert_eq!(
            felan_json::to_string(&r).len() as u64,
            c["bytes"].as_u64().unwrap()
        );
        assert_eq!(review::valid(&r), c["valid"], "{}", c["name"]);
        if let Some(pages) = c["pages"].as_array() {
            assert_eq!(
                review::pages(&r),
                pages.iter().map(unpack).collect::<Vec<_>>(),
                "{}",
                c["name"]
            );
        }
    }
}
#[derive(Default)]
struct Fake {
    context: ExtensionContext,
    spec: Value,
    entered: CancellationToken,
    release: CancellationToken,
    blocked: Mutex<Vec<CancellationToken>>,
    progress: Mutex<Option<(OnAction, Value)>>,
    closed: Arc<Mutex<Vec<String>>>,
    action_control: CancellationToken,
    lookups: AtomicU64,
    peak: AtomicU64,
    active: AtomicU64,
    busy: AtomicBool,
    entries: Mutex<Vec<Value>>,
    forms: Mutex<Vec<Value>>,
    events: Mutex<Vec<Value>>,
    elements: Arc<Mutex<Vec<Value>>>,
    plan: Arc<Mutex<Value>>,
    rejections: Arc<Mutex<Vec<String>>>,
    writes: Mutex<Vec<Value>>,
    messages: Mutex<Vec<Value>>,
    requests: Mutex<Vec<Value>>,
}
impl Session for Fake {
    fn context(&self) -> &ExtensionContext {
        &self.context
    }
    fn idle(&self) -> Result<bool> {
        Ok(!self.busy.load(Ordering::Relaxed))
    }
    fn latest(&self, key: &str, v: fn(&Value) -> bool) -> Result<Option<Value>> {
        Ok(self
            .entries
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|r| r[0] == key)
            .map(|r| &r[1])
            .filter(|r| v(r))
            .cloned())
    }
    fn append(&self, k: &str, r: Value) -> Result<()> {
        self.entries.lock().unwrap().push(json!([k, r]));
        Ok(())
    }
}
#[async_trait]
impl HostActions for Fake {
    fn context(&self) -> ExtensionContext {
        self.context.clone()
    }
    fn send_message(&self, m: CustomMessage, o: MessageOptions) -> Result<()> {
        self.messages.lock().unwrap().push(json!([{ "customType":m.custom_type,"content":m.content,"display":m.display,"details":m.details},{"triggerTurn":o.trigger_turn}]));
        Ok(())
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        Ok(vec![])
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}
struct Handle {
    kind: String,
    closed: Arc<Mutex<Vec<String>>>,
    action_control: CancellationToken,
    plan: Arc<Mutex<Value>>,
    rejections: Arc<Mutex<Vec<String>>>,
    elements: Arc<Mutex<Vec<Value>>>,
    action: OnAction,
}
impl Handle {
    fn record(&self, mut v: Value) {
        felan_protocol::wire::parse_ui_presentation(&v).unwrap();
        let kind = string(&v["kind"]);
        if matches!(kind, "view" | "document") && !v["actions"].as_array().unwrap().is_empty() {
            let spec = self.plan.lock().unwrap()[kind]
                .as_array_mut()
                .unwrap()
                .remove(0);
            let make_request = |step: &Value| {
                let a = v["actions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|a| a["id"] == step["id"])
                    .unwrap();
                let id = if step["foreign"] == true {
                    "foreign"
                } else {
                    string(&v["id"])
                };
                let revision = v["revision"].as_u64().unwrap() - u64::from(step["stale"] == true);
                let mut r = json!({"elementId":id,"revision":revision,"actionId":a["id"],"outcome":a["outcome"],"values":step.get("values").cloned().unwrap_or_else(||json!({}))});
                if let Some(item) = step.get("itemId") {
                    r["itemId"] = item.clone();
                }
                serde_json::from_value(r).unwrap()
            };
            let rejected: Vec<_> = spec["reject"]
                .as_array()
                .into_iter()
                .flatten()
                .map(make_request)
                .collect();
            let request = make_request(&spec);
            let action = self.action.clone();
            let reasons = self.rejections.clone();
            let control = self.action_control.clone();
            tokio::spawn(async move {
                let dispatch = |r| {
                    action(
                        r,
                        ActionContext {
                            request_id: "action".into(),
                            signal: CancellationToken::new(),
                        },
                    )
                };
                for r in rejected {
                    let err = dispatch(r).await.unwrap_err();
                    reasons.lock().unwrap().push(err);
                }
                if spec["abort"] == true {
                    let err = action(
                        request,
                        ActionContext {
                            request_id: "cancel action".into(),
                            signal: control,
                        },
                    )
                    .await
                    .unwrap_err();
                    reasons.lock().unwrap().push(err);
                } else {
                    dispatch(request).await.unwrap();
                }
            });
        }
        v["id"] = "element".into();
        self.elements.lock().unwrap().push(v);
    }
}
#[async_trait]
impl ElementHandle for Handle {
    async fn update(&self, _: UiActionSource) -> Result<()> {
        unreachable!()
    }
    async fn update_wire(&self, v: Value) -> Result<()> {
        self.record(v);
        Ok(())
    }
    async fn close(&self) -> Result<()> {
        self.closed.lock().unwrap().push(self.kind.clone());
        Ok(())
    }
}
#[async_trait]
impl ExtensionUi for Fake {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        true
    }
    async fn notify(&self, l: UiStatusSeverity, t: &str) -> Result<()> {
        self.events
            .lock()
            .unwrap()
            .push(json!({"level":l,"text":t}));
        Ok(())
    }
    async fn status(&self, _: UiStatus) -> Result<()> {
        unreachable!()
    }
    async fn remove_status(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn request(&self, f: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        self.forms.lock().unwrap().push(f.wire().clone());
        let mode = self.spec["confirmation"].as_str().unwrap_or("compare");
        if f.wire()["actions"][0]["id"] != "compare" || mode == "deferred" {
            return Ok(UiRequestResult::Deferred {
                interaction_id: "interaction-1".into(),
            });
        }
        if mode == "unavailable" {
            return Ok(
                serde_json::from_value(json!({"state":"cancelled","reason":"unsupported"}))
                    .unwrap(),
            );
        }
        let a = f.wire()["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == mode)
            .unwrap();
        Ok(serde_json::from_value(json!({"state":"answered","answer":{"kind":"form","actionId":a["id"],"outcome":a["outcome"],"values":{}}})).unwrap())
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        unreachable!()
    }
    async fn present_wire(&self, v: Value, o: PresentOptions) -> Result<Arc<dyn ElementHandle>> {
        let action = o.on_action.unwrap();
        if v["kind"] == "progress" {
            *self.progress.lock().unwrap() = Some((
                action.clone(),
                json!({"elementId":v["id"],"revision":v["revision"],"actionId":"cancel","outcome":"cancel","values":{}}),
            ));
            if self.spec["gate"] == "presentation" {
                self.entered.cancel();
                self.release.cancelled().await;
            }
        }
        let handle = Arc::new(Handle {
            kind: string(&v["kind"]).into(),
            closed: self.closed.clone(),
            action_control: self.action_control.clone(),
            plan: self.plan.clone(),
            rejections: self.rejections.clone(),
            elements: self.elements.clone(),
            action,
        });
        handle.record(v);
        Ok(handle)
    }
}
#[async_trait]
impl ModelsService for Fake {
    async fn get_available(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        let call = self.lookups.fetch_add(1, Ordering::Relaxed) + 1;
        let defaults = json!(["one", "two", "judge"]);
        let ids = self
            .spec
            .get("catalogue")
            .unwrap_or(&defaults)
            .as_array()
            .unwrap();
        Ok(ids
            .iter()
            .map(string)
            .filter(|id| {
                !(*id == "one" && self.spec["dropAfter"].as_u64().is_some_and(|n| call > n))
            })
            .map(|id| TextModelInfo {
                id: id.into(),
                provider: "fixture".into(),
                name: format!("Model {id}"),
                input: vec!["text".into()],
                max_tokens: 512.,
                api: "test".into(),
                reasoning: false,
                context_window: 4000.,
                thinking_level_map: None,
                cost: Default::default(),
            })
            .collect())
    }
    async fn complete_simple(
        &self,
        m: &ModelReference,
        c: Context,
        o: ModelCallOptions,
    ) -> Result<AssistantMessage> {
        let mut r = json!({"model":m,"prompt":json!(c.messages[0])["content"],"systemPrompt":c.system_prompt,"maxTokens":o.max_tokens});
        if let Some(level) = o.reasoning {
            r["reasoning"] = level.into();
        }
        let n = {
            let mut requests = self.requests.lock().unwrap();
            requests.push(r);
            requests.len()
        };
        let gate = string(&self.spec["gate"]);
        if (matches!(gate, "panel" | "shutdown") && n <= 2)
            || (matches!(gate, "synthesis" | "action") && n == 4)
        {
            self.blocked.lock().unwrap().push(o.signal.unwrap());
            if n >= 2 {
                self.entered.cancel();
            }
            self.release.cancelled().await;
        }
        let bounded = self.spec["bounded"] == true;
        if bounded {
            let n = self.active.fetch_add(1, Ordering::Relaxed) + 1;
            self.peak.fetch_max(n, Ordering::Relaxed);
            tokio::task::yield_now().await;
            self.active.fetch_sub(1, Ordering::Relaxed);
        }
        if let Some(message) = self.spec["fail"][n.to_string()].as_str() {
            return Err(message.into());
        }
        let mut u = Usage {
            input: 1.,
            output: 2.,
            total_tokens: 3.,
            ..Default::default()
        };
        u.cost.total = 0.;
        Ok(serde_json::from_value(json!({"role":"assistant","api":"test","provider":m.provider,"model":m.id,"content":[{"type":"text","text":if bounded&&m.id=="one"{"a".repeat(1500)}else{format!("answer: {}",m.id)}}],"stopReason":"stop","usage":u,"timestamp":2000})).unwrap())
    }
    fn stream_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> AssistantMessageEventStream {
        unreachable!()
    }
    async fn get_available_images(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>> {
        unreachable!()
    }
    async fn generate_images(
        &self,
        _: &ModelReference,
        _: ImagesContext,
        _: Option<&CancellationToken>,
    ) -> Result<AssistantImages> {
        unreachable!()
    }
}
struct Probe(Mutex<Option<ExtensionApi>>);
#[async_trait]
impl Extension for Probe {
    fn name(&self) -> &str {
        "probe"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        FusionExtension.config_definition()
    }
    async fn register(&self, i: &mut Init<'_>) -> Result<()> {
        *self.0.lock().unwrap() = Some(i.api.clone());
        Ok(())
    }
}
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn recorded_session() {
    let recorded = data(include_str!("../tests/session.json"));
    tokio::time::timeout(std::time::Duration::from_secs(3600), replay(&recorded))
        .await
        .expect("recorded session did not finish");
}
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn recorded_scenarios() {
    let rows = data(include_str!("../tests/scenarios.json"));
    for r in rows.as_array().unwrap() {
        let name = string(&r["spec"]["name"]);
        eprintln!("case {name}");
        tokio::time::timeout(std::time::Duration::from_secs(3600), replay(r))
            .await
            .unwrap_or_else(|_| panic!("recorded scenario did not finish: {name}"));
    }
}
#[cfg(unix)]
async fn replay(recorded: &Value) {
    let spec = recorded
        .get("spec")
        .cloned()
        .unwrap_or_else(|| json!({"commands":["","/fusion-models","Question?"]}));
    let selected=serde_json::from_value(json!({"provider":"fixture","id":"judge","name":"Model judge","baseUrl":"","api":"test","reasoning":false,"input":["text"],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":4000,"maxTokens":512})).unwrap();
    let fake = Arc::new(Fake {
        context: ExtensionContext {
            model: (spec["noCurrent"] != true).then_some(selected),
            ..Default::default()
        },
        spec: spec.clone(),
        ..Fake::default()
    });
    *fake.plan.lock().unwrap() = recorded["plan"].clone();
    let temp = tempfile::tempdir().unwrap();
    let rt = Arc::new(
        felan_runtime::HostAgentRuntime::new(
            temp.path(),
            felan_runtime::HostAgentRuntimeOptions::new(
                temp.path().join("session"),
                temp.path().join("agent"),
            ),
        )
        .unwrap(),
    );
    let mut runner = Runner::new(|err| panic!("{err:?}"));
    let bind = || {
        let mut b = Binding::new(rt.clone(), fake.clone());
        b.ui = fake.clone();
        let sink = fake.clone();
        b.config_writer = Some(Arc::new(move |_, patch| {
            sink.writes.lock().unwrap().push(Value::Object(patch));
            let sink = sink.clone();
            Box::pin(async move {
                if sink.spec["gate"] == "write" {
                    sink.entered.cancel();
                    sink.release.cancelled().await;
                }
                sink.spec["writeError"]
                    .as_str()
                    .map_or(Ok(()), |e| Err(e.into()))
            })
        }));
        b
    };
    let mut values = json!({"participants":spec.get("participants").cloned().unwrap_or_else(||json!(["fixture/one","fixture/two"])),"fusionModel":spec["comparison"].as_str().unwrap_or("fixture/judge")});
    if spec["bounded"] == true {
        values["maxOutputChars"] = 1000.into();
        values["concurrency"] = 2.into();
    }
    let over = [ConfigOverride {
        extension_id: "fusion".into(),
        source: "fixture".into(),
        values: values.as_object().unwrap().clone(),
    }];
    runner.load(&FusionExtension, &over, bind()).await.unwrap();
    let commands = runner.commands();
    let decl = data(include_str!("declarations.json"));
    same(
        &commands
            .iter()
            .map(|c| json!({"name":c.name,"description":c.command.description}))
            .collect(),
        &decl["commands"],
    );
    assert!(
        commands
            .iter()
            .all(|c| c.get_argument_completions.is_none())
    );
    let mut hooks = vec![];
    macro_rules! hook {($($e:ty),*)=>{$(if runner.has_handlers::<$e>(){hooks.push(<$e as felan_extension::hooks::Hook>::NAME);})*};}
    hook!(
        SessionBeforeSwitch,
        SessionBeforeFork,
        SessionBeforeTree,
        SessionShutdown
    );
    same(&json!(hooks), &decl["hooks"]);
    assert!(runner.tools().is_empty() && runner.capabilities().is_empty());
    (commands[0].command.handler)("test", &fake.context)
        .await
        .unwrap();
    let probe = Probe(Default::default());
    runner.load(&probe, &over, bind()).await.unwrap();
    let api = probe.0.lock().unwrap().take().unwrap();
    let app = App {
        models: Some(Models {
            service: fake.clone(),
            config: api.config.clone(),
        }),
        api,
        command: Default::default(),
        life: Default::default(),
    };
    fake.busy.store(true, Ordering::Relaxed);
    app.command("", fake.as_ref(), false).await.unwrap();
    fake.busy.store(false, Ordering::Relaxed);
    let mut checkpoints = vec![];
    for input in spec
        .get("commands")
        .cloned()
        .unwrap_or_else(|| json!(["Question?"]))
        .as_array()
        .unwrap()
    {
        let input = string(input);
        if input == "malformed entry" {
            fake.append(ENTRY, json!({"prompt":"malformed"})).unwrap();
            continue;
        }
        let text = match input {
            "/fusion-models" => String::new(),
            "overlong" => "x".repeat(20001),
            s => s.into(),
        };
        let command = app.command(&text, fake.as_ref(), input == "/fusion-models");
        let control = async {
            let Some(gate) = spec["gate"].as_str() else {
                return;
            };
            fake.entered.cancelled().await;
            let stop = app.stop(true);
            tokio::pin!(stop);
            let stopping = matches!(gate, "shutdown" | "presentation");
            if stopping {
                assert!(futures::poll!(stop.as_mut()).is_pending());
            }
            if gate == "action" {
                fake.action_control.cancel();
                let blocked = fake.blocked.lock().unwrap().clone();
                for token in blocked {
                    token.cancelled().await;
                }
            }
            if matches!(gate, "panel" | "synthesis") {
                let (action, request) = fake.progress.lock().unwrap().clone().unwrap();
                action(
                    serde_json::from_value(request).unwrap(),
                    ActionContext {
                        request_id: "cancel".into(),
                        signal: CancellationToken::new(),
                    },
                )
                .await
                .unwrap();
            }
            let aborted = fake
                .blocked
                .lock()
                .unwrap()
                .iter()
                .map(CancellationToken::is_cancelled)
                .collect::<Vec<_>>();
            checkpoints.push(json!({"aborted":aborted,"entries":fake.entries.lock().unwrap().len(),"closed":*fake.closed.lock().unwrap()}));
            fake.release.cancel();
            if stopping {
                stop.await;
            }
        };
        let (result, ()) = tokio::join!(command, control);
        result.unwrap();
    }
    assert_eq!(json!(fake.peak.load(Ordering::Relaxed)), recorded["peak"]);
    same(&json!(checkpoints), &recorded["checkpoints"]);
    same(&json!(*fake.closed.lock().unwrap()), &recorded["closed"]);
    app.stop(true).await;
    same(
        &json!(*fake.rejections.lock().unwrap()),
        &recorded["rejections"],
    );
    same(&json!(*fake.writes.lock().unwrap()), &recorded["writes"]);
    same(
        &json!(*fake.messages.lock().unwrap()),
        &recorded["messages"],
    );
    same(&json!(*fake.events.lock().unwrap()), &recorded["events"]);
    same(&json!(*fake.forms.lock().unwrap()), &recorded["forms"]);
    same(
        &json!(*fake.elements.lock().unwrap()),
        &recorded["elements"],
    );
    same(
        &json!(*fake.requests.lock().unwrap()),
        &recorded["requests"],
    );
    let mut entries = fake.entries.lock().unwrap().clone();
    for e in &mut entries {
        if e[0] == ENTRY && e[1].get("updatedAt").is_some() {
            e[1]["updatedAt"] = 2000.into();
        }
    }
    same(&json!(entries), &recorded["entries"]);
    assert_eq!(
        app.command("", fake.as_ref(), false).await.unwrap_err(),
        recorded["shutdownError"]
    );
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_original() {
    match std::process::Command::new("node")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs"))
        .status()
    {
        Ok(s) => assert!(s.success()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing; replayed checked-in Fusion cases")
        }
        Err(e) => panic!("{e}"),
    }
}
