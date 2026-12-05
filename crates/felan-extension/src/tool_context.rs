use crate::{ExtensionContext, Result};
use async_trait::async_trait;
use felan_agent::{AgentToolCall, AgentToolCallOutcome, CancellationToken, UpdateSink};
use felan_models::Tool;
use serde_json::{Value, json};

#[derive(Default)]
pub struct ExecuteToolOptions {
    pub signal: Option<CancellationToken>,
    pub on_update: Option<UpdateSink>,
}

#[async_trait]
pub trait NestedTools: Send + Sync {
    fn callable_tools(&self) -> Result<Vec<Tool>>;
    async fn execute_tool(
        &self,
        parent: &str,
        name: &str,
        args: Value,
        options: ExecuteToolOptions,
    ) -> Result<AgentToolCallOutcome>;
}

impl ExtensionContext {
    pub fn callable_tools(&self) -> Result<Vec<Tool>> {
        match &self.tool_host {
            Some(host) if self.tool_call_id.is_some() => host.callable_tools(),
            _ => Ok(Vec::new()),
        }
    }
    pub async fn execute_tool(
        &self,
        name: &str,
        args: Value,
        mut options: ExecuteToolOptions,
    ) -> Result<AgentToolCallOutcome> {
        let parent = self
            .tool_call_id
            .as_deref()
            .ok_or("Nested tool calls require a tool execution context")?;
        if let Some(host) = &self.tool_host {
            if options.signal.is_none() {
                options.signal.clone_from(&self.signal);
            }
            return host.execute_tool(parent, name, args, options).await;
        }
        Ok(AgentToolCallOutcome {
            tool_call: AgentToolCall { id: format!("{parent}/0"), name: name.into(), arguments: json!({}), arguments_error: None, thought_signature: None, namespace: None },
            result: [("content".into(),json!([{"type":"text","text":"Nested tool calls are not available in this context"}])), ("details".into(), json!({}))].into_iter().collect(),
            is_error: true, duration_ms: None,
        })
    }
}
