use async_trait::async_trait;
use felan_models::{
    AssistantMessageEvent, AssistantMessageSnapshot, CancellationToken, Message, Model, StreamFn,
    StreamOptions, Tool,
};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub type AgentMessage = Value;
pub type AgentToolResult = Map<String, Value>;
pub type ToolUpdate<'a> = dyn Fn(AgentToolResult) + Send + Sync + 'a;
pub type EventSink =
    Arc<dyn Fn(AgentEvent) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
pub type AgentListener = Arc<
    dyn Fn(AgentEvent, CancellationToken) -> BoxFuture<'static, Result<(), String>> + Send + Sync,
>;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AgentEvent {
    AgentStart,
    TurnStart,
    MessageStart {
        message: AgentMessage,
    },
    MessageUpdate {
        assistant_message_event: Box<AssistantMessageEvent>,
        message: Arc<AssistantMessageSnapshot>,
    },
    MessageEnd {
        message: AgentMessage,
    },
    ToolExecutionStart {
        tool_call_id: String,
        tool_name: String,
        args: Value,
    },
    ToolExecutionUpdate {
        tool_call_id: String,
        tool_name: String,
        args: Value,
        partial_result: AgentToolResult,
    },
    ToolExecutionEnd {
        tool_call_id: String,
        tool_name: String,
        result: AgentToolResult,
        is_error: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    TurnEnd {
        message: AgentMessage,
        tool_results: Vec<AgentMessage>,
    },
    AgentEnd {
        messages: Vec<AgentMessage>,
    },
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum ToolExecutionMode {
    Sequential,
    #[default]
    Parallel,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum QueueMode {
    #[default]
    OneAtATime,
    All,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReplayPolicy {
    Never,
    Safe,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename = "toolCall", rename_all = "camelCase")]
pub struct AgentToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments_error: Option<String>,
}

#[async_trait]
pub trait AgentTool: Send + Sync {
    fn declaration(&self) -> &Tool;
    fn implementation_ptr(&self) -> *const () {
        std::ptr::from_ref(self).cast()
    }
    fn label(&self) -> &str {
        &self.declaration().name
    }
    fn execution_mode(&self) -> Option<ToolExecutionMode> {
        None
    }
    fn replay(&self) -> Option<ReplayPolicy> {
        None
    }
    fn output_schema(&self) -> Option<&Value> {
        None
    }
    fn prepare_arguments(&self, args: Value) -> Result<Value, String> {
        Ok(args)
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: &CancellationToken,
        on_update: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult, String>;
}

#[derive(Default, Clone)]
pub struct AgentContext {
    pub messages: Vec<AgentMessage>,
    pub tools: Vec<Arc<dyn AgentTool>>,
}

pub struct ToolCallContext<'a> {
    pub parent_tool_call_id: Option<&'a str>,
    pub assistant_message: &'a AgentMessage,
    pub tool_call: &'a AgentToolCall,
    pub implementation: &'a dyn AgentTool,
    pub args: &'a Value,
    pub context: &'a AgentContext,
}
#[derive(Default)]
pub struct BeforeToolCallResult {
    pub arguments: Option<Value>,
    pub block: bool,
    pub reason: Option<String>,
    pub terminate: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolCallOutcome {
    pub tool_call: AgentToolCall,
    pub result: AgentToolResult,
    pub is_error: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

pub struct AgentTurnContext<'a> {
    pub message: &'a AgentMessage,
    pub tool_results: &'a [AgentMessage],
    pub context: &'a AgentContext,
    pub new_messages: &'a [AgentMessage],
}
#[derive(PartialEq, Eq, Debug, Default)]
pub enum TurnDecision {
    #[default]
    Normal,
    Continue,
    End,
}
#[derive(Default)]
pub struct RequestUpdate {
    pub context: Option<AgentContext>,
    pub model: Option<Model>,
    pub thinking_level: Option<String>,
}
#[derive(Default)]
pub struct TurnUpdate {
    pub request: RequestUpdate,
    pub messages: Vec<AgentMessage>,
}

#[async_trait]
pub trait AgentHooks: Send + Sync {
    fn annotate_tool_message(&self, _message: &mut AgentMessage) {}
    async fn transform_context(
        &self,
        messages: Vec<AgentMessage>,
        _signal: &CancellationToken,
    ) -> Result<Vec<AgentMessage>, String> {
        Ok(messages)
    }
    async fn convert_to_llm(&self, messages: Vec<AgentMessage>) -> Result<Vec<Message>, String> {
        messages
            .into_iter()
            .filter(|m| {
                matches!(
                    m["role"].as_str(),
                    Some("system" | "user" | "assistant" | "toolResult")
                )
            })
            .map(|m| serde_json::from_value(m).map_err(|e| e.to_string()))
            .collect()
    }
    async fn model_messages(
        &self,
        messages: &[AgentMessage],
        signal: &CancellationToken,
    ) -> Result<Vec<Message>, String> {
        let messages = self.transform_context(messages.to_vec(), signal).await?;
        self.convert_to_llm(messages).await
    }
    async fn get_api_key(&self, _provider: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    async fn prepare_request(
        &self,
        _context: &AgentContext,
        _model: &Model,
        _thinking_level: &str,
        _signal: &CancellationToken,
    ) -> Result<RequestUpdate, String> {
        Ok(RequestUpdate::default())
    }
    async fn prepare_next_turn(
        &self,
        _turn: &AgentTurnContext<'_>,
        _signal: &CancellationToken,
    ) -> Result<TurnUpdate, String> {
        Ok(TurnUpdate::default())
    }
    async fn finish_turn(
        &self,
        _turn: &AgentTurnContext<'_>,
        _signal: &CancellationToken,
    ) -> Result<TurnDecision, String> {
        Ok(TurnDecision::Normal)
    }
    fn wait_at_tool_step(
        &self,
        _signal: CancellationToken,
    ) -> Option<futures::future::BoxFuture<'static, bool>> {
        None
    }
    async fn before_tool_call(
        &self,
        _call: &ToolCallContext<'_>,
        _signal: &CancellationToken,
    ) -> Result<BeforeToolCallResult, String> {
        Ok(BeforeToolCallResult::default())
    }
    async fn after_tool_call(
        &self,
        _call: &ToolCallContext<'_>,
        _result: &AgentToolResult,
        _is_error: bool,
        _signal: &CancellationToken,
    ) -> Result<Option<AgentToolResult>, String> {
        Ok(None)
    }
}
struct NoHooks;
impl AgentHooks for NoHooks {}

#[async_trait]
pub trait QueueSource: Send + Sync {
    async fn steering(&self) -> Result<Vec<AgentMessage>, String> {
        Ok(Vec::new())
    }
    async fn follow_up(&self) -> Result<Vec<AgentMessage>, String> {
        Ok(Vec::new())
    }
}
struct NoQueues;
impl QueueSource for NoQueues {}

pub trait Clock: Send + Sync {
    fn timestamp(&self) -> i64;
    fn monotonic_ms(&self) -> f64;
}
struct RealClock(Instant);
impl Clock for RealClock {
    fn timestamp(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or_else(
            |e| -(e.duration().as_millis() as i64),
            |d| d.as_millis() as i64,
        )
    }
    fn monotonic_ms(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }
}

#[derive(Clone)]
pub struct AgentLoopConfig {
    pub model: Model,
    pub options: StreamOptions,
    pub stream_fn: Option<Arc<dyn StreamFn>>,
    pub tool_execution: ToolExecutionMode,
    pub hooks: Arc<dyn AgentHooks>,
    pub queues: Arc<dyn QueueSource>,
    pub clock: Arc<dyn Clock>,
}
impl AgentLoopConfig {
    pub fn new(model: Model) -> Self {
        Self {
            model,
            options: StreamOptions::default(),
            stream_fn: None,
            tool_execution: ToolExecutionMode::Parallel,
            hooks: Arc::new(NoHooks),
            queues: Arc::new(NoQueues),
            clock: Arc::new(RealClock(Instant::now())),
        }
    }
}
