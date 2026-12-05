use async_trait::async_trait;
use felan_agent::*;
use felan_models::Tool;
use futures::FutureExt;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Nested {
    tool: Tool,
    options: Value,
    actions: Mutex<Vec<Value>>,
}
impl Nested {
    fn record(&self, v: Value) {
        self.actions.lock().unwrap().push(v);
    }
}
impl Clock for Nested {
    fn timestamp(&self) -> i64 {
        0
    }
    fn monotonic_ms(&self) -> f64 {
        8.
    }
}
#[async_trait]
impl AgentTool for Nested {
    fn declaration(&self) -> &Tool {
        &self.tool
    }
    async fn execute(
        &self,
        _: &str,
        args: Value,
        _: &CancellationToken,
        update: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult, String> {
        self.record(json!({"execute":args}));
        if self.options["partial"] == true {
            update(
                json!({"content":[],"details":1})
                    .as_object()
                    .unwrap()
                    .clone(),
            );
        }
        Ok(json!({"content":[],"details":args})
            .as_object()
            .unwrap()
            .clone())
    }
}
#[async_trait]
impl AgentHooks for Nested {
    async fn before_tool_call(
        &self,
        call: &ToolCallContext<'_>,
        _: &CancellationToken,
    ) -> Result<BeforeToolCallResult, String> {
        self.record(json!({"before":call.args}));
        if self.options["beforeThrows"] == true {
            Err("before failed".into())
        } else {
            Ok(Default::default())
        }
    }
    async fn after_tool_call(
        &self,
        _: &ToolCallContext<'_>,
        _: &AgentToolResult,
        _: bool,
        _: &CancellationToken,
    ) -> Result<Option<AgentToolResult>, String> {
        self.record(json!("after"));
        Ok(None)
    }
}
#[tokio::test]
async fn replay_nested_tool_calls() {
    let fixture = felan_json::parse(include_str!("tool-cases.json")).unwrap();
    for case in fixture.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let t = Arc::new(Nested {
            tool: Tool {
                name: "nested".into(),
                description: "nested".into(),
                parameters: case["parameters"].clone(),
                constrained_sampling: None,
            },
            options: case["options"].clone(),
            actions: Mutex::new(vec![]),
        });
        let mut config = AgentOptions::default().config;
        config.clock = t.clone();
        config.hooks = t.clone();
        let call = serde_json::from_value(case["call"].clone()).unwrap();
        let signal = CancellationToken::new();
        if t.options["abort"] == true {
            signal.cancel();
        }
        let mut context = AgentContext::default();
        let tools = vec![t.clone() as Arc<dyn AgentTool>];
        let separate = if t.options["override"] == true {
            Some(tools.as_slice())
        } else {
            context.tools = tools.clone();
            None
        };
        let updates: UpdateSink = {
            let t = t.clone();
            Arc::new(move |partial| {
                let t = t.clone();
                async move {
                    t.record(json!({"partial":partial}));
                    tokio::task::yield_now().await;
                    t.record(json!("settled"));
                    Ok(())
                }
                .boxed()
            })
        };
        let outcome = run_tool_call(
            &call,
            &json!({"role":"assistant","content":[call]}),
            &context,
            separate,
            &config,
            &signal,
            Some(updates),
        )
        .await
        .unwrap();
        assert_eq!(
            felan_json::serialize(&outcome).unwrap(),
            felan_json::to_string(&case["outcome"]),
            "{name} outcome"
        );
        assert_eq!(
            felan_json::to_string(&json!(*t.actions.lock().unwrap())),
            felan_json::to_string(&case["actions"]),
            "{name} actions"
        );
    }
}
