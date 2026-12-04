use crate::*;
use futures::{
    FutureExt, StreamExt,
    channel::mpsc,
    future::{BoxFuture, join_all},
};
use serde_json::{Value, json};
use std::sync::Arc;

pub type UpdateSink =
    Arc<dyn Fn(AgentToolResult) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
fn error_result(message: String) -> AgentToolResult {
    AgentToolResult::from_iter([
        ("content".into(), json!([{"type":"text","text":message}])),
        ("details".into(), json!({})),
    ])
}
fn immediate(call: &AgentToolCall, error: String, terminate: bool) -> AgentToolCallOutcome {
    let mut result = error_result(error);
    if terminate {
        result.insert("terminate".into(), true.into());
    }
    AgentToolCallOutcome {
        tool_call: call.clone(),
        result,
        is_error: true,
        duration_ms: None,
    }
}
struct Batch<'a> {
    parent: Option<&'a str>,
    context: &'a AgentContext,
    assistant: &'a AgentMessage,
    config: &'a AgentLoopConfig,
    signal: &'a CancellationToken,
}
struct Prepared<'a> {
    tool: &'a dyn AgentTool,
    args: Value,
}
impl<'a> Batch<'a> {
    fn context<'b>(
        &'b self,
        call: &'b AgentToolCall,
        args: &'b Value,
        implementation: &'b dyn AgentTool,
    ) -> ToolCallContext<'b> {
        ToolCallContext {
            parent_tool_call_id: self.parent,
            assistant_message: self.assistant,
            tool_call: call,
            implementation,
            args,
            context: self.context,
        }
    }
    async fn prepare(
        &self,
        call: &AgentToolCall,
        tools: &'a [Arc<dyn AgentTool>],
    ) -> Result<Prepared<'a>, Box<AgentToolCallOutcome>> {
        let failure = |s| Box::new(immediate(call, s, false));
        if self.signal.is_cancelled() {
            return Err(failure("Operation aborted".into()));
        }
        let tool = tools
            .iter()
            .find(|t| t.declaration().name == call.name)
            .ok_or_else(|| failure(format!("Tool {} not found", call.name)))?
            .as_ref();
        let args = tool
            .prepare_arguments(call.arguments.clone())
            .and_then(|a| crate::validation::validate(&tool.declaration().parameters, call, a))
            .map_err(failure)?;
        let before = self
            .config
            .hooks
            .before_tool_call(&self.context(call, &args, tool), self.signal)
            .await
            .map_err(failure)?;
        if self.signal.is_cancelled() {
            return Err(failure("Operation aborted".into()));
        }
        if before.block {
            return Err(Box::new(immediate(
                call,
                before
                    .reason
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Tool execution was blocked".into()),
                before.terminate,
            )));
        }
        Ok(Prepared {
            tool,
            args: before.arguments.unwrap_or(args),
        })
    }
    async fn execute(
        &self,
        call: &AgentToolCall,
        prepared: Prepared<'_>,
        updates: &UpdateSink,
        parallel: bool,
    ) -> Result<AgentToolCallOutcome, String> {
        let started = self.config.clock.monotonic_ms();
        let (send, pending) = mpsc::unbounded::<BoxFuture<'static, Result<(), String>>>();
        let push = move |partial| {
            let mut f = updates(partial);
            let f = match f.as_mut().now_or_never() {
                Some(Ok(())) => return,
                Some(Err(e)) => futures::future::ready(Err(e)).boxed(),
                None => f,
            };
            let _ = send.unbounded_send(f);
        };
        let execute = async move {
            let result = prepared
                .tool
                .execute(&call.id, prepared.args.clone(), self.signal, &push)
                .await;
            if parallel {
                tokio::task::yield_now().await;
            }
            let ms = (self.config.clock.monotonic_ms() - started).round() as u64;
            drop(push);
            (result, ms, prepared.args)
        };
        let ((result, ms, args), update_results) = futures::join!(
            execute,
            pending.buffer_unordered(usize::MAX).collect::<Vec<_>>()
        );
        for r in update_results {
            r?;
        }
        let (mut result, mut is_error) = match result {
            Ok(r) => {
                let err = r.get("isError") == Some(&Value::Bool(true));
                (r, err)
            }
            Err(e) => (error_result(e), true),
        };
        match self
            .config
            .hooks
            .after_tool_call(
                &self.context(call, &args, prepared.tool),
                &result,
                is_error,
                self.signal,
            )
            .await
        {
            Ok(Some(patch)) => {
                for key in ["content", "details", "usage", "terminate"] {
                    if let Some(v) = patch.get(key).filter(|v| !v.is_null()) {
                        result.insert(key.into(), v.clone());
                    }
                }
                if let Some(v) = patch.get("structuredContent").filter(|v| !v.is_null()) {
                    result.insert("structuredContent".into(), v.clone());
                } else if patch.get("content").is_some_and(|v| !v.is_null()) {
                    result.shift_remove("structuredContent");
                }
                is_error = patch
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(is_error);
            }
            Err(e) => {
                result = error_result(e);
                is_error = true;
            }
            Ok(None) => {}
        }
        Ok(AgentToolCallOutcome {
            tool_call: call.clone(),
            result,
            is_error,
            duration_ms: Some(ms),
        })
    }
}

pub struct ToolInvocation<'a> {
    pub call: &'a AgentToolCall,
    pub parent: Option<&'a str>,
}
impl<'a> From<&'a AgentToolCall> for ToolInvocation<'a> {
    fn from(call: &'a AgentToolCall) -> Self {
        Self { call, parent: None }
    }
}

pub async fn run_tool_call<'a>(
    invocation: impl Into<ToolInvocation<'a>>,
    assistant: &AgentMessage,
    context: &AgentContext,
    tools: Option<&[Arc<dyn AgentTool>]>,
    config: &AgentLoopConfig,
    signal: &CancellationToken,
    updates: Option<UpdateSink>,
) -> Result<AgentToolCallOutcome, String> {
    let ToolInvocation { call, parent } = invocation.into();
    let batch = Batch {
        parent,
        context,
        assistant,
        config,
        signal,
    };
    let prepared = match batch.prepare(call, tools.unwrap_or(&context.tools)).await {
        Ok(p) => p,
        Err(o) => return Ok(*o),
    };
    batch
        .execute(
            call,
            prepared,
            &updates.unwrap_or_else(|| Arc::new(|_| futures::future::ready(Ok(())).boxed())),
            false,
        )
        .await
}
fn updates_for(call: &AgentToolCall, emit: &EventSink) -> UpdateSink {
    let call = call.clone();
    let emit = emit.clone();
    Arc::new(move |partial| {
        emit(AgentEvent::ToolExecutionUpdate {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args: call.arguments.clone(),
            partial_result: partial,
        })
    })
}
async fn end(out: &AgentToolCallOutcome, emit: &EventSink) -> Result<(), String> {
    emit(AgentEvent::ToolExecutionEnd {
        tool_call_id: out.tool_call.id.clone(),
        tool_name: out.tool_call.name.clone(),
        result: out.result.clone(),
        is_error: out.is_error,
        duration_ms: out.duration_ms,
    })
    .await
}
async fn publish(
    out: &AgentToolCallOutcome,
    emit: &EventSink,
    config: &AgentLoopConfig,
) -> Result<Value, String> {
    let mut m = json!({"role":"toolResult","toolCallId":out.tool_call.id,"toolName":out.tool_call.name,"content":out.result.get("content").filter(|v|!v.is_null()).cloned().unwrap_or_else(||json!([]))});
    for key in ["details", "usage"] {
        if let Some(v) = out.result.get(key) {
            m[key] = v.clone();
        }
    }
    m["isError"] = out.is_error.into();
    if let Some(d) = out.duration_ms {
        m["durationMs"] = d.into();
    }
    m["timestamp"] = config.clock.timestamp().into();
    config.hooks.annotate_tool_message(&mut m);
    crate::run::message_events(&m, emit).await?;
    Ok(m)
}
pub(crate) async fn execute_batch(
    context: &AgentContext,
    assistant: &AgentMessage,
    config: &AgentLoopConfig,
    signal: &CancellationToken,
    emit: &EventSink,
    calls: &[AgentToolCall],
) -> Result<(Vec<AgentMessage>, bool), String> {
    let batch = Batch {
        parent: None,
        context,
        assistant,
        config,
        signal,
    };
    let truncated = assistant["stopReason"] == "length";
    let sequential = truncated
        || config.tool_execution == ToolExecutionMode::Sequential
        || calls.iter().any(|c| {
            context
                .tools
                .iter()
                .find(|t| t.declaration().name == c.name)
                .is_some_and(|t| t.execution_mode() == Some(ToolExecutionMode::Sequential))
        });
    let mut pending = Vec::new();
    let mut messages = Vec::new();
    let mut terminate = !calls.is_empty();
    for call in calls {
        emit(AgentEvent::ToolExecutionStart {
            tool_call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args: call.arguments.clone(),
        })
        .await?;
        let prepared = if truncated {
            Err(Box::new(immediate(
                call,
                format!(
                    "Tool call \"{}\" was not executed: the response hit the output token limit, so its arguments may be truncated. Re-issue the tool call with complete arguments.",
                    call.name
                ),
                false,
            )))
        } else {
            batch.prepare(call, &context.tools).await
        };
        if sequential {
            let outcome = match prepared {
                Ok(p) => {
                    batch
                        .execute(call, p, &updates_for(call, emit), false)
                        .await?
                }
                Err(o) => *o,
            };
            end(&outcome, emit).await?;
            messages.push(publish(&outcome, emit, config).await?);
            terminate &= outcome.result.get("terminate") == Some(&Value::Bool(true));
        } else {
            if let Err(o) = &prepared {
                end(o, emit).await?;
            }
            pending.push((call, prepared));
        }
    }
    if !sequential {
        let outcomes = join_all(pending.into_iter().map(|(call, p)| async {
            let prepared = match p {
                Ok(p) => p,
                Err(o) => return Ok(*o),
            };
            let out = if signal.is_cancelled() {
                immediate(call, "Operation aborted".into(), false)
            } else {
                batch
                    .execute(call, prepared, &updates_for(call, emit), true)
                    .await?
            };
            end(&out, emit).await?;
            Ok::<_, String>(out)
        }))
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
        for out in outcomes {
            messages.push(publish(&out, emit, config).await?);
            terminate &= out.result.get("terminate") == Some(&Value::Bool(true));
        }
    }
    Ok((messages, terminate))
}
