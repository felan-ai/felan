use felan_extension::{hooks::*, *};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    process::Command,
    sync::{Arc, Mutex},
};
fn from<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}
fn s(v: &Value) -> String {
    v.as_str().unwrap().into()
}
fn msg_list(ms: &ContextMessages) -> Value {
    json!(ms.iter().map(ContextMessage::snapshot).collect::<Vec<_>>())
}
#[derive(Clone, Default)]
struct Probe {
    trace: Arc<Mutex<Vec<Value>>>,
    subs: Arc<Mutex<Vec<Subscription>>>,
}
impl Probe {
    fn on<E: Hook>(
        &self,
        reg: &Registration,
        i: usize,
        op: &Value,
        observe: impl Fn(&E) -> Value + Send + Sync + 'static,
        apply: impl Fn(&mut E, &Value) -> Option<E::Reply> + Send + Sync + 'static,
    ) {
        let p = self.clone();
        let op = op.clone();
        let sub = reg
            .on::<E>(move |e, _| {
                p.trace
                    .lock()
                    .unwrap()
                    .push(json!([op["group"], i, observe(e)]));
                if let Some(i) = op["off"].as_u64() {
                    p.subs.lock().unwrap()[i as usize].unsubscribe();
                    p.subs.lock().unwrap()[i as usize].unsubscribe();
                }
                let r = if let Some(m) = op["fail"].as_str() {
                    Err(m.to_string())
                } else {
                    Ok(apply(e, &op))
                };
                Box::pin(async move { r })
            })
            .unwrap();
        self.subs.lock().unwrap().push(sub);
    }
}
fn context_op(ms: &mut ContextMessages, op: &Value) -> Option<ContextMessages> {
    if let Some(v) = op.get("edit") {
        ms[0].edit(|m| m["content"] = v.clone());
    }
    if op["splice"] == true {
        ms.remove(0);
    }
    if op["same"] == true {
        Some(ms.clone())
    } else {
        None
    }
}
fn input_result(v: InputReply) -> Value {
    match v {
        InputReply::Handled => json!({"action":"handled"}),
        InputReply::Continue => json!({"action":"continue"}),
        InputReply::Transform { text, images } => {
            let mut o = json!({"action":"transform","text":text});
            if let Some(i) = images {
                o["images"] = json!(i.as_ref());
            }
            o
        }
    }
}
async fn run(c: &Value) -> Value {
    let errors = Arc::new(Mutex::new(vec![]));
    let err = errors.clone();
    let mut r = Runner::new(move |e| {
        err.lock()
            .unwrap()
            .push(json!({"event":e.event,"extensionPath":e.extension_path,"error":e.error}))
    });
    let a = r.add_group("a").unwrap();
    let b = r.add_group("b").unwrap();
    let p = Probe::default();
    let e = &c["event"];
    let name = e["type"].as_str().unwrap();
    for (i, op) in c["handlers"].as_array().unwrap().iter().enumerate() {
        let reg = if op["group"] == "a" { &a } else { &b };
        macro_rules! on {
            ($t:ty,$peek:expr,$apply:expr) => {
                p.on::<$t>(reg, i, op, $peek, $apply)
            };
        }
        macro_rules! reply {
            () => {
                |_, o| o.get("out").map(from)
            };
        }
        match op["type"].as_str().unwrap_or(name) {
            "session_start" => on!(SessionStart, |_| Value::Null, |_, _| None),
            "session_before_fork" => on!(SessionBeforeFork, |_| Value::Null, reply!()),
            "project_trust" => on!(ProjectTrust, |_| Value::Null, reply!()),
            "resources_discover" => on!(ResourcesDiscover, |_| Value::Null, reply!()),
            "input" => {
                on!(
                    Input,
                    |e| json!([e.text, e.images.as_deref()]),
                    |_, o| match o["out"]["action"].as_str() {
                        Some("handled") => Some(InputReply::Handled),
                        Some("continue") => Some(InputReply::Continue),
                        Some("transform") => Some(InputReply::Transform {
                            text: s(&o["out"]["text"]),
                            images: o["out"].get("images").map(|v| Arc::new(from(v)))
                        }),
                        _ => None,
                    }
                )
            }
            "cache_warming_decision" => {
                on!(CacheWarmingDecision, |e| json!(e.action), |_, o| o["out"]
                    .get("action")
                    .map(from))
            }
            "before_provider_request" => {
                on!(BeforeProviderRequest, |e| e.payload.clone(), |_, o| o
                    .get("out")
                    .cloned())
            }
            "before_provider_headers" => {
                on!(BeforeProviderHeaders, |e| json!(e.headers), |e, o| {
                    e.headers
                        .extend(from::<indexmap::IndexMap<String, Option<String>>>(
                            &o["patch"],
                        ));
                    None
                })
            }
            "tool_call" => on!(ToolCall, |e| json!(e.input), |e, o| {
                if let Some(v) = o["patch"].as_object() {
                    e.input.extend(v.clone());
                }
                o.get("out").map(from)
            }),
            "tool_result" => on!(
                ToolResult,
                |e| json!([
                    e.content,
                    e.details,
                    e.structured_content,
                    e.structured_content.is_some(),
                    e.is_error
                ]),
                reply!()
            ),
            "message_end" => on!(MessageEnd, |e| e.message.clone(), |_, o| o["out"]
                .get("message")
                .cloned()),
            "user_bash" => on!(UserBash, |_| Value::Null, |_, o| o["out"]
                .get("result")
                .map(|v| BashReply::Result(from(v)))),
            "before_agent_start" => on!(
                BeforeAgentStart,
                |e| json!([e.system_prompt().unwrap(), e.options().sections]),
                |e, o| {
                    if let Some(v) = o.get("patch") {
                        e.edit_options(|o| {
                            o.sections
                                .extend(from::<indexmap::IndexMap<String, String>>(v))
                        });
                    }
                    o.get("out").map(from)
                }
            ),
            "context" => on!(Context, |e| msg_list(&e.messages), |e, o| context_op(
                &mut e.messages,
                o
            )),
            "context_with_system" => on!(ContextWithSystem, |e| msg_list(&e.messages), |e, o| {
                context_op(&mut e.messages, o)
            }),
            "agent_before_settle" => on!(
                AgentBeforeSettle,
                |e| json!([
                    e.state.entries,
                    e.state.should_continue,
                    e.state.context.can_continue
                ]),
                reply!()
            ),
            _ => panic!("unknown case: {name}"),
        }
    }
    let ctx = ExtensionContext::default();
    let mut results = vec![];
    let tool = || ToolId {
        tool_name: s(&e["toolName"]),
        tool_call_id: s(&e["toolCallId"]),
        parent_tool_call_id: e.get("parentToolCallId").map(s),
    };
    for _ in 0..c["repeat"].as_u64().unwrap_or(1) {
        let out = match name {
            "session_start" => {
                r.notify(
                    &mut SessionStart {
                        reason: from(&e["reason"]),
                        previous_session_file: None,
                    },
                    &ctx,
                )
                .await;
                Value::Null
            }
            "session_before_fork" => json!(
                r.session_before(
                    &mut SessionBeforeFork {
                        entry_id: s(&e["entryId"]),
                        position: from(&e["position"])
                    },
                    &ctx
                )
                .await
            ),
            "project_trust" => {
                let (v, errs) = r
                    .project_trust(
                        &mut ProjectTrust { cwd: s(&e["cwd"]) },
                        &ProjectTrustContext {
                            cwd: s(&e["cwd"]),
                            mode: Mode::Print,
                            has_ui: false,
                            ui: None,
                        },
                    )
                    .await;
                for err in errs {
                    errors.lock().unwrap().push(json!({"event":err.event,"extensionPath":err.extension_path,"error":err.error}));
                }
                json!(v)
            }
            "resources_discover" => json!(
                r.resources(
                    &ResourcesDiscover {
                        cwd: s(&e["cwd"]),
                        reason: from(&e["reason"])
                    },
                    &ctx
                )
                .await
            ),
            "input" => input_result(
                r.input(
                    Input {
                        text: s(&e["text"]),
                        images: e.get("images").map(|v| Arc::new(from(v))),
                        source: from(&e["source"]),
                        streaming_behavior: e.get("streamingBehavior").map(from),
                    },
                    &ctx,
                )
                .await,
            ),
            "cache_warming_decision" => json!(
                r.cache_warming_decision(
                    &mut CacheWarmingDecision {
                        action: from(&e["action"]),
                        warm_cost: from(&e["warmCost"]),
                        miss_cost: from(&e["missCost"]),
                        continuation_probability: from(&e["continuationProbability"])
                    },
                    &ctx
                )
                .await
            ),
            "before_provider_request" => {
                r.before_provider_request(e["payload"].clone(), &ctx).await
            }
            "before_provider_headers" => {
                let mut h = BeforeProviderHeaders {
                    headers: from(&e["headers"]),
                };
                r.notify(&mut h, &ctx).await;
                json!(h.headers)
            }
            "tool_call" => match r
                .tool_call(
                    &mut ToolCall {
                        tool: tool(),
                        input: from(&e["input"]),
                    },
                    &ctx,
                )
                .await
            {
                Ok(v) => json!(v),
                Err(s) => json!({"threw":s}),
            },
            "tool_result" => json!(
                r.tool_result(
                    ToolResult {
                        tool: tool(),
                        input: from(&e["input"]),
                        content: from(&e["content"]),
                        details: e.get("details").cloned(),
                        structured_content: e.get("structuredContent").cloned(),
                        is_error: from(&e["isError"]),
                        usage: None
                    },
                    &ctx
                )
                .await
            ),
            "message_end" => json!(
                r.message_end(
                    MessageEnd {
                        message: e["message"].clone()
                    },
                    &ctx
                )
                .await
            ),
            "user_bash" => match r
                .user_bash(
                    &mut UserBash {
                        command: s(&e["command"]),
                        cwd: s(&e["cwd"]),
                        exclude_from_context: from(&e["excludeFromContext"]),
                    },
                    &ctx,
                )
                .await
            {
                Ok(Some(BashReply::Result(b))) => json!({"result":b}),
                Ok(None) => Value::Null,
                Err(s) => json!({"threw":s}),
                _ => unreachable!(),
            },
            "before_agent_start" => {
                let mut ev = BeforeAgentStart::new(
                    Trigger::User {
                        prompt: s(&e["prompt"]),
                        images: None,
                    },
                    PromptOptions {
                        cwd: "/probe".into(),
                        force_system_prompt: Some("original".into()),
                        ..Default::default()
                    },
                    Arc::new(|o| Ok(o.force_system_prompt.clone().unwrap())),
                );
                let m = r.before_agent_start(&mut ev, &ctx).await;
                json!([m, ev.options().force_system_prompt, ev.options().sections])
            }
            "context" => json!(r.context(from(&e["messages"]), &ctx).await),
            "agent_before_settle" => {
                let v=r.boundary(&mut AgentBeforeSettle{outcome:from(&e["outcome"]),state:Default::default()},&ctx,|entries|Box::pin(async move{if entries.iter().any(|e|matches!(e,BoundaryDraft::Custom{custom_type,..} if custom_type=="bad")){Err("bad draft".into())}else{Ok(BoundaryPreview{can_continue:entries.is_empty(),..Default::default()})}})).await.unwrap();
                json!([
                    v.state.entries,
                    v.state.should_continue,
                    v.state.context.can_continue,
                    v.valid
                ])
            }
            _ => unreachable!(),
        };
        results.push(out);
    }
    json!({"trace":*p.trace.lock().unwrap(),"errors":*errors.lock().unwrap(),"results":results})
}
#[tokio::test]
async fn dispatch_matches_pi() {
    let cases = felan_json::parse(include_str!("pi.json")).unwrap();
    for case in cases.as_array().unwrap() {
        assert_eq!(
            felan_json::to_string(&run(case).await),
            felan_json::to_string(&case["expected"]),
            "{}",
            case["name"]
        );
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn original_runner_still_matches_recording() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generate.mjs");
    let output = match Command::new("node").arg(script).output() {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node not available");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    eprint!("{}", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn hook_names_match_pi_overloads() {
    let names = [
        ProjectTrust::NAME,
        ResourcesDiscover::NAME,
        SessionStart::NAME,
        SessionInfoChanged::NAME,
        SessionBeforeSwitch::NAME,
        SessionBeforeFork::NAME,
        SessionBeforeCompact::NAME,
        SessionCompact::NAME,
        SessionCompactFailed::NAME,
        SessionShutdown::NAME,
        McpServersChange::NAME,
        SessionBeforeTree::NAME,
        SessionTree::NAME,
        Context::NAME,
        ContextWithSystem::NAME,
        CacheWarmingDecision::NAME,
        BeforeProviderRequest::NAME,
        BeforeProviderHeaders::NAME,
        AfterProviderResponse::NAME,
        ProviderStreamEvent::NAME,
        BeforeAgentStart::NAME,
        AgentStart::NAME,
        AgentEnd::NAME,
        AgentBeforeSettle::NAME,
        AgentSettled::NAME,
        UiPromptStart::NAME,
        UiPromptEnd::NAME,
        TurnStart::NAME,
        TurnEnd::NAME,
        MessageStart::NAME,
        MessageUpdate::NAME,
        MessageEnd::NAME,
        ToolExecutionStart::NAME,
        ToolExecutionUpdate::NAME,
        ToolExecutionEnd::NAME,
        ModelSelect::NAME,
        ThinkingLevelSelect::NAME,
        ToolCall::NAME,
        ToolResult::NAME,
        UserBash::NAME,
        Input::NAME,
    ];
    assert_eq!(
        felan_json::to_string(&json!(names.as_slice())),
        felan_json::to_string(&felan_json::parse(include_str!("hooks.json")).unwrap())
    );
}
