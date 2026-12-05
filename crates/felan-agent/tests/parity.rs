use async_trait::async_trait;
use felan_agent::*;
use felan_models::{AssistantMessageEventStream, Context, Model, StreamOptions, Tool};
use futures::FutureExt;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::Notify;

fn list<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v[k].as_array().into_iter().flatten()
}
fn object(v: Value) -> AgentToolResult {
    v.as_object().unwrap().clone()
}
fn user(s: &Value) -> Value {
    json!({"role":"user","content":s,"timestamp":11})
}
struct Script {
    case: Value,
    requests: Mutex<Vec<Value>>,
    gate: Notify,
    time: AtomicU64,
    stamp: i64,
}
impl Clock for Script {
    fn timestamp(&self) -> i64 {
        self.stamp
    }
    fn monotonic_ms(&self) -> f64 {
        self.time.load(Ordering::SeqCst) as f64 / 100.
    }
}
impl StreamFn for Script {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        let mut requests = self.requests.lock().unwrap();
        let mut request = json!({"model":model.id,"messages":context.messages,"reasoning":options.reasoning,"identity":options.identity,"key":options.api_key,"aborted":options.signal.is_cancelled()});
        if options.reasoning.is_none() {
            request.as_object_mut().unwrap().shift_remove("reasoning");
        }
        requests.push(request);
        let input = &self.case["turns"][requests.len() - 1];
        if let Some(e) = input.as_str() {
            return Err(e.into());
        }
        let (tx, rx) = AssistantMessageEventStream::channel();
        for e in input.as_array().ok_or("script exhausted")? {
            tx.push(serde_json::from_value(e.clone()).unwrap());
        }
        Ok(rx)
    }
}
#[async_trait]
impl AgentHooks for Script {
    async fn transform_context(
        &self,
        mut messages: Vec<AgentMessage>,
        _: &CancellationToken,
    ) -> Result<Vec<AgentMessage>, String> {
        if self.case["replace"] == true {
            messages.push(user(&json!("provider only")));
        }
        Ok(messages)
    }
    async fn get_api_key(&self, provider: &str) -> Result<Option<String>, String> {
        Ok(Some(format!("test-{provider}")))
    }
    async fn prepare_request(
        &self,
        context: &AgentContext,
        model: &Model,
        _: &str,
        _: &CancellationToken,
    ) -> Result<RequestUpdate, String> {
        if self.case["replace"] == true && self.requests.lock().unwrap().is_empty() {
            let mut context = context.clone();
            context.messages.push(user(&json!("replaced request")));
            let mut m = model.clone();
            m.id = "swapped".into();
            return Ok(RequestUpdate {
                context: Some(context),
                model: Some(m),
                thinking_level: Some("off".into()),
            });
        }
        Ok(RequestUpdate {
            thinking_level: (self.case["next"] == true).then(|| "high".into()),
            ..Default::default()
        })
    }
    async fn prepare_next_turn(
        &self,
        _: &AgentTurnContext<'_>,
        _: &CancellationToken,
    ) -> Result<TurnUpdate, String> {
        if self.case["replace"] == true {
            return Ok(TurnUpdate {
                request: RequestUpdate {
                    context: Some(AgentContext {
                        tools: vec![],
                        messages: vec![user(&json!("new base"))],
                    }),
                    ..Default::default()
                },
                messages: vec![json!({"role":"notice","content":"private","timestamp":18})],
            });
        }
        Ok(TurnUpdate {
            messages: (self.case["next"] == true)
                .then(|| user(&json!("prepared")))
                .into_iter()
                .collect(),
            ..Default::default()
        })
    }
    async fn before_tool_call(
        &self,
        c: &ToolCallContext<'_>,
        s: &CancellationToken,
    ) -> Result<BeforeToolCallResult, String> {
        if self.case["abortBefore"] == c.tool_call.id {
            s.cancel();
        }
        Ok(BeforeToolCallResult {
            block: c.args["op"] == "blocked" || c.args["op"] == "blockStop",
            reason: Some("denied".into()),
            arguments: None,
            terminate: c.args["op"] == "blockStop",
        })
    }
    async fn after_tool_call(
        &self,
        c: &ToolCallContext<'_>,
        _: &AgentToolResult,
        _: bool,
        _: &CancellationToken,
    ) -> Result<Option<AgentToolResult>, String> {
        match c.args["op"].as_str() {
            Some("afterThrows") => Err("hook failed".into()),
            Some("rewrite") => Ok(Some(object(
                json!({"content":[{"type":"text","text":"replaced"}],"details":{"changed":true},"terminate":true,"isError":true}),
            ))),
            _ => Ok(None),
        }
    }
    async fn finish_turn(
        &self,
        _: &AgentTurnContext<'_>,
        _: &CancellationToken,
    ) -> Result<TurnDecision, String> {
        Ok(if self.requests.lock().unwrap().len() != 1 {
            TurnDecision::Normal
        } else {
            match self.case["decision"].as_str() {
                Some("continue") => TurnDecision::Continue,
                Some("end") => TurnDecision::End,
                _ => TurnDecision::Normal,
            }
        })
    }
}
struct ScriptTool {
    tool: Tool,
    script: Arc<Script>,
}
#[async_trait]
impl AgentTool for ScriptTool {
    fn declaration(&self) -> &Tool {
        &self.tool
    }
    fn execution_mode(&self) -> Option<ToolExecutionMode> {
        (self.tool.name == "serial").then_some(ToolExecutionMode::Sequential)
    }
    fn prepare_arguments(&self, mut args: Value) -> Result<Value, String> {
        if args["op"] == "alias" {
            args["op"] = "ok".into();
            args["count"] = 2.into();
        }
        Ok(args)
    }
    async fn execute(
        &self,
        id: &str,
        args: Value,
        signal: &CancellationToken,
        update: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult, String> {
        if matches!(args["op"].as_str(), Some("progress" | "hold" | "waitAbort")) {
            update(object(
                json!({"content":[{"type":"text","text":"working"}],"details":{"id":id}}),
            ));
        }
        match args["op"].as_str() {
            Some("hold") => {
                self.script.gate.notified().await;
                self.script.time.fetch_add(875, Ordering::SeqCst);
            }
            Some("waitAbort") => {
                signal.cancelled().await;
                self.script.time.fetch_add(260, Ordering::SeqCst);
                return Err("tool interrupted".into());
            }
            Some("sparse") => return Ok(object(json!({"details":null}))),
            Some("throw") => return Err("tool threw".into()),
            _ => {}
        }
        let mut r = object(
            json!({"content":[{"type":"text","text":id}],"details":args,"structuredContent":{"id":id}}),
        );
        if args["op"] == "reportError" {
            r.insert("isError".into(), true.into());
        }
        Ok(r)
    }
}
fn snapshot(a: &Agent) -> Value {
    let s = a.state();
    let mut v = json!({"count":s.context.messages.len(),"pending":s.pending_tool_calls,"streaming":s.is_streaming});
    if let Some(m) = s.streaming_message {
        v["partial"] = m["role"].clone();
    }
    if let Some(e) = s.error_message {
        v["error"] = e.into();
    }
    if let Some(signal) = a.signal() {
        v["aborted"] = signal.is_cancelled().into();
    }
    v
}
struct Recorder {
    events: Vec<Value>,
    states: Vec<Value>,
    queued: bool,
}
fn bytes_eq(actual: &Value, expected: &Value, case: &str, field: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{case}, {field}"
    );
}
async fn compare(f: &Value, c: &Value) {
    let input = &c["input"];
    let name = input["name"].as_str().unwrap();
    let script = Arc::new(Script {
        case: input.clone(),
        requests: Mutex::new(vec![]),
        gate: Notify::new(),
        time: 0.into(),
        stamp: f["stamp"].as_i64().unwrap(),
    });
    let mut config = AgentLoopConfig::new(serde_json::from_value(f["model"].clone()).unwrap());
    config.stream_fn = Some(script.clone());
    config.hooks = script.clone();
    config.clock = script.clone();
    config.options.identity = json!({"userAgent":"short"});
    config.options.reasoning = Some("low".into());
    if input["execution"] == "sequential" {
        config.tool_execution = ToolExecutionMode::Sequential;
    }
    let mut options = AgentOptions::new(config);
    if input["all"] == true {
        options.steering_mode = QueueMode::All;
        options.follow_up_mode = QueueMode::All;
    }
    options.context.messages = list(input, "history").cloned().collect();
    options.context.tools = list(input, "tools")
        .map(|v| {
            let name = v.as_str().unwrap();
            Arc::new(ScriptTool {
                tool: Tool {
                    name: name.into(),
                    description: format!("Run {name}"),
                    parameters: f["parameters"].clone(),
                    constrained_sampling: None,
                },
                script: script.clone(),
            }) as Arc<dyn AgentTool>
        })
        .collect();
    let a = Agent::new(options).unwrap();
    let records = Arc::new(Mutex::new(Recorder {
        events: vec![],
        states: vec![],
        queued: false,
    }));
    let id = a.subscribe({
        let a = a.clone();
        let records = records.clone();
        let script = script.clone();
        Arc::new(move |e, _| {
            let mut r = records.lock().unwrap();
            r.events.push(json!(e));
            r.states.push(snapshot(&a));
            if let AgentEvent::ToolExecutionEnd { tool_call_id, .. } = &e
                && tool_call_id == "b"
            {
                script.gate.notify_one();
            }
            if matches!(e, AgentEvent::ToolExecutionUpdate { .. }) {
                if script.case["abortOnUpdate"] == true {
                    a.abort();
                }
                if script.case["queueOnUpdate"] == true && !r.queued {
                    r.queued = true;
                    a.steer(user(&json!("steer one")));
                    a.steer(user(&json!("steer two")));
                    a.follow_up(user(&json!("follow")));
                }
            }
            let result = if script.case["listenerError"] == true
                && matches!(e, AgentEvent::MessageUpdate { .. })
            {
                Err("listener failed".into())
            } else {
                Ok(())
            };
            futures::future::ready(result).boxed()
        })
    });
    for m in list(input, "steer") {
        a.steer(user(m));
    }
    for m in list(input, "follow") {
        a.follow_up(user(m));
    }
    let result = if input["continue"] == true {
        a.continue_run().await
    } else if let Some(prompts) = input["prompts"].as_array() {
        a.prompt_messages(prompts.clone()).await
    } else {
        let images = (input["image"] == true)
            .then(|| json!({"type":"image","data":"AA==","mimeType":"image/png"}))
            .into_iter()
            .collect();
        a.prompt("go", images).await
    };
    a.unsubscribe(id);
    assert_eq!(json!(result.err()), c["runError"], "{name} admission");
    let r = records.lock().unwrap();
    let expected = c["events"].as_array().unwrap();
    for (i, (actual, want)) in r.events.iter().zip(expected).enumerate() {
        bytes_eq(actual, want, name, &format!("event {i}"));
    }
    assert_eq!(r.events.len(), expected.len(), "{name} event count");
    bytes_eq(
        &json!(r.states),
        &c["states"],
        name,
        "state during dispatch",
    );
    assert_eq!(
        felan_json::parse(&felan_json::to_string(&json!(
            *script.requests.lock().unwrap()
        )))
        .unwrap(),
        c["requests"],
        "{name} provider input"
    );
    bytes_eq(&snapshot(&a), &c["settled"], name, "settled");
    bytes_eq(&json!(a.peek_queued_messages()), &c["peek"], name, "queues");
    a.reset().unwrap();
    bytes_eq(
        &json!(a.state().context.messages),
        &c["reset"],
        name,
        "reset",
    );
    assert_eq!(a.state().system_prompt(), c["systemPrompt"]);
}
#[tokio::test]
async fn replay_pi_agent() {
    let fixture = felan_json::parse(include_str!("cases.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        tokio::time::timeout(std::time::Duration::from_secs(10), compare(&fixture, case))
            .await
            .unwrap_or_else(|_| panic!("{} did not settle", case["input"]["name"]));
    }
}
