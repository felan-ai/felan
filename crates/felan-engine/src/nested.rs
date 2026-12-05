use crate::*;
use async_trait::async_trait;
use felan_agent::{
    AgentEvent, AgentTool, AgentToolCall, AgentToolCallOutcome, ToolExecutionMode, ToolInvocation,
    run_tool_call,
};
use felan_extension::tool_context::{ExecuteToolOptions, NestedTools};
use felan_models::Tool;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct NestedCalls {
    scopes: Mutex<HashMap<String, Scope>>,
    queue: tokio::sync::Mutex<()>,
}
#[derive(Default)]
struct Scope {
    next: u64,
    holds_queue: bool,
    record: Arc<Mutex<Record>>,
}
#[derive(Default)]
struct Record {
    calls: Vec<Value>,
    bytes: usize,
    incomplete: bool,
    usage: Option<Value>,
}
fn add_usage(total: &mut Option<Value>, usage: &Value) {
    let Some(a) = total.take() else {
        *total = Some(usage.clone());
        return;
    };
    let mut sum = json!({});
    for key in [
        "input",
        "output",
        "cacheRead",
        "cacheWrite",
        "cacheWrite1h",
        "reasoning",
        "imageOutput",
        "totalTokens",
    ] {
        if a.get(key).is_some() || usage.get(key).is_some() {
            sum[key] = (a[key].as_f64().unwrap_or_default()
                + usage[key].as_f64().unwrap_or_default())
            .into();
        }
    }
    for key in ["input", "output", "cacheRead", "cacheWrite", "total"] {
        sum["cost"][key] = (a["cost"][key].as_f64().unwrap_or_default()
            + usage["cost"][key].as_f64().unwrap_or_default())
        .into();
    }
    sum["cost"]["totalFromProvider"] = (a["cost"]["totalFromProvider"] == true
        && usage["cost"]["totalFromProvider"] == true)
        .into();
    *total = Some(sum);
}
impl Record {
    fn start(&mut self, call: &AgentToolCall) -> Option<usize> {
        if self.calls.len() >= 256 {
            self.incomplete = true;
            return None;
        }
        let mut item = json!({"id":call.id,"name":call.name,"status":"unfinished"});
        let bytes = felan_json::to_string(&call.arguments).len();
        if bytes > 8192 || self.bytes + bytes > 32768 {
            self.incomplete = true;
            item["argumentsBytes"] = bytes.into();
        } else {
            self.bytes += bytes;
            item["arguments"] = call.arguments.clone();
        }
        let index = self.calls.len();
        self.calls.push(item);
        Some(index)
    }
    fn finish(&mut self, index: Option<usize>, duration: f64, out: &AgentToolCallOutcome) {
        if let Some(usage) = out.result.get("usage") {
            add_usage(&mut self.usage, usage);
        }
        if let Some(index) = index {
            let item = &mut self.calls[index];
            item["status"] = if out.is_error { "error" } else { "ok" }.into();
            item["durationMs"] = (duration.round() as u64).into();
            if out.is_error {
                let text = out
                    .result
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                if !text.is_empty() {
                    item["error"] = String::from_utf16_lossy(
                        &text.encode_utf16().take(500).collect::<Vec<_>>(),
                    )
                    .into();
                }
            }
        }
    }
}
impl NestedCalls {
    pub fn clear(&self) {
        self.scopes.lock().unwrap().clear();
    }
    pub fn annotate(&self, message: &mut Value) {
        let Some(id) = message["toolCallId"].as_str() else {
            return;
        };
        let Some(scope) = self.scopes.lock().unwrap().remove(id) else {
            return;
        };
        let mut record = scope.record.lock().unwrap();
        let complete =
            !record.incomplete && record.calls.iter().all(|c| c["status"] != "unfinished");
        message["nestedCalls"] =
            json!({"calls":std::mem::take(&mut record.calls),"complete":complete});
        if let Some(usage) = record.usage.take() {
            let mut total = message.get("usage").cloned();
            add_usage(&mut total, &usage);
            message["usage"] = total.unwrap_or_default();
        }
    }
}

impl AgentSession {
    fn callable(&self) -> Vec<Arc<dyn AgentTool>> {
        let active: IndexSet<_> = self.active_tools().into_iter().collect();
        self.registry
            .lock()
            .unwrap()
            .values()
            .filter(|t| match t.metadata.exposure {
                ToolExposure::Codemode | ToolExposure::Deferred => true,
                ToolExposure::Direct => active.contains(&t.tool.declaration().name),
                _ => false,
            })
            .map(|t| t.tool.clone())
            .collect()
    }
}

struct ChildScope<'a> {
    scopes: &'a NestedCalls,
    id: String,
}
impl Drop for ChildScope<'_> {
    fn drop(&mut self) {
        self.scopes.scopes.lock().unwrap().remove(&self.id);
    }
}

#[async_trait]
impl NestedTools for SessionHandle {
    fn callable_tools(&self) -> Result<Vec<Tool>> {
        Ok(self
            .session()?
            .callable()
            .iter()
            .map(|t| t.declaration().clone())
            .collect())
    }

    async fn execute_tool(
        &self,
        parent: &str,
        name: &str,
        args: Value,
        options: ExecuteToolOptions,
    ) -> Result<AgentToolCallOutcome> {
        let s = self.session()?;
        let (call, record, holds_queue) = {
            let mut scopes = s.nested.scopes.lock().unwrap();
            let scope = scopes.entry(parent.into()).or_default();
            scope.next += 1;
            (
                AgentToolCall {
                    id: format!("{parent}/{}", scope.next),
                    name: name.into(),
                    arguments: if args.is_null() { json!({}) } else { args },
                    namespace: None,
                    thought_signature: None,
                    arguments_error: None,
                },
                scope.record.clone(),
                scope.holds_queue,
            )
        };
        let index = record.lock().unwrap().start(&call);
        let start = s.clock.monotonic_ms();
        s.event_from(
            AgentEvent::ToolExecutionStart {
                tool_call_id: call.id.clone(),
                tool_name: call.name.clone(),
                args: call.arguments.clone(),
            },
            Some(parent),
        )
        .await?;
        let tools = s.callable();
        let exclusive = !holds_queue
            && (s.agent.tool_execution() == ToolExecutionMode::Sequential
                || tools
                    .iter()
                    .find(|t| t.declaration().name == name)
                    .and_then(|t| t.execution_mode())
                    == Some(ToolExecutionMode::Sequential));
        let guard = if exclusive {
            Some(s.nested.queue.lock().await)
        } else {
            None
        };
        s.nested.scopes.lock().unwrap().insert(
            call.id.clone(),
            Scope {
                next: 0,
                holds_queue: exclusive || holds_queue,
                record: record.clone(),
            },
        );
        let child = ChildScope {
            scopes: &s.nested,
            id: call.id.clone(),
        };
        let state = s.state();
        let outcome = if let Some(assistant) = state
            .context
            .messages
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
        {
            let mut config = AgentLoopConfig::new(state.model);
            config.clock = s.clock.clone();
            config.hooks = Arc::new(self.clone());
            let observed = call.clone();
            let h = self.clone();
            let parent_id = parent.to_owned();
            let update = Arc::new(move |partial: felan_agent::AgentToolResult| {
                let event = AgentEvent::ToolExecutionUpdate {
                    tool_call_id: observed.id.clone(),
                    tool_name: observed.name.clone(),
                    args: observed.arguments.clone(),
                    partial_result: partial.clone(),
                };
                let update = options.on_update.as_ref().map(|f| f(partial));
                let s = h.session();
                let id = parent_id.clone();
                async move {
                    if let Some(u) = update {
                        u.await?;
                    }
                    s?.event_from(event, Some(&id)).await
                }
                .boxed()
            });
            run_tool_call(
                ToolInvocation {
                    call: &call,
                    parent: Some(parent),
                },
                assistant,
                &state.context,
                Some(&tools),
                &config,
                &options.signal.unwrap_or_default(),
                Some(update),
            )
            .await?
        } else {
            AgentToolCallOutcome {
                tool_call: call.clone(),
                result: [
                    (
                        "content".into(),
                        json!([{"type":"text","text":"No assistant message issued this call"}]),
                    ),
                    ("details".into(), json!({})),
                ]
                .into_iter()
                .collect(),
                is_error: true,
                duration_ms: None,
            }
        };
        drop(child);
        drop(guard);
        record
            .lock()
            .unwrap()
            .finish(index, s.clock.monotonic_ms() - start, &outcome);
        s.event_from(
            AgentEvent::ToolExecutionEnd {
                tool_call_id: call.id,
                tool_name: call.name,
                result: outcome.result.clone(),
                is_error: outcome.is_error,
                duration_ms: outcome.duration_ms,
            },
            Some(parent),
        )
        .await?;
        Ok(outcome)
    }
}
