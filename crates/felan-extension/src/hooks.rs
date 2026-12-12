use crate::Result;
use felan_agent::{AgentMessage, AgentToolResult, CancellationToken};
use felan_models::{AssistantMessageEvent, ContentBlock, InputContent, Message, Model, Usage};
use felan_session::{ProjectedSessionEntry, SessionEntry};
use futures::future::BoxFuture;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Arc;

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub trait Hook: Send + Sync + 'static {
    const NAME: &'static str;
    type Reply: Send;
    type Ctx: Sync;
}
macro_rules! event {
    ($name:ident, $wire:literal, $reply:ty { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Clone)] pub struct $name { $(pub $field: $ty),* }
        impl Hook for $name { const NAME: &'static str = $wire; type Reply = $reply; type Ctx = crate::ExtensionContext; }
    };
}
macro_rules! choices {
    ($name:ident { $($variant:ident),+ }) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
        #[serde(rename_all="camelCase")] pub enum $name { $($variant),+ }
    };
}
choices!(ThinkingLevel {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max
});
choices!(Trust { Yes, No, Undecided });
choices!(DiscoverReason { Startup, Reload });
choices!(StartReason {
    Startup,
    Reload,
    New,
    Resume,
    Fork
});
choices!(ShutdownReason {
    Quit,
    Reload,
    New,
    Resume,
    Fork
});
choices!(SwitchReason { New, Resume });
choices!(ForkPosition { Before, At });
choices!(CompactReason {
    Manual,
    Threshold,
    Overflow
});
choices!(Outcome {
    Completed,
    Aborted,
    Error
});
choices!(WarmingAction { Warm, Stop });
choices!(PromptKind {
    Select,
    Confirm,
    Input,
    Editor,
    Custom
});
choices!(ModelSelectSource {
    Set,
    Cycle,
    Restore
});
choices!(InputSource {
    Interactive,
    Rpc,
    Extension
});
choices!(StreamingBehavior { Steer, FollowUp });

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustDecision {
    pub trusted: Trust,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember: Option<bool>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct ResourcePaths<T = String> {
    pub skill_paths: Vec<T>,
    pub prompt_paths: Vec<T>,
    pub theme_paths: Vec<T>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourcePath {
    pub path: String,
    pub extension_path: String,
}
#[derive(Clone, Debug)]
pub struct McpServer {
    pub name: String,
    pub config: Value,
    pub extension_path: String,
}
#[derive(Clone)]
pub struct ProjectTrust {
    pub cwd: String,
}
impl Hook for ProjectTrust {
    const NAME: &'static str = "project_trust";
    type Reply = TrustDecision;
    type Ctx = crate::ProjectTrustContext;
}
event!(
    ResourcesDiscover,
    "resources_discover",
    ResourcePaths {
        cwd: String,
        reason: DiscoverReason,
    }
);
event!(
    McpServersChange,
    "mcp_servers_change",
    () {
        servers: Vec<McpServer>,
    }
);
event!(
    SessionStart,
    "session_start",
    () {
        reason: StartReason,
        previous_session_file: Option<String>,
    }
);
event!(
    SessionShutdown,
    "session_shutdown",
    () {
        reason: ShutdownReason,
        target_session_file: Option<String>,
    }
);
event!(
    SessionInfoChanged,
    "session_info_changed",
    () {
        name: Option<String>,
    }
);
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<bool>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_conversation_restore: Option<bool>,
}
#[derive(Clone)]
pub struct Compaction {
    pub summary: String,
    pub first_kept_entry_id: String,
    pub tokens_before: f64,
    pub estimated_tokens_after: Option<f64>,
    pub details: Option<Value>,
    pub usage: Option<Usage>,
}
#[derive(Default)]
pub struct CompactReply {
    pub cancel: Option<bool>,
    pub compaction: Option<Compaction>,
}
#[derive(Clone)]
pub struct TreeSummary {
    pub summary: String,
    pub details: Option<Value>,
    pub usage: Option<Usage>,
}
#[derive(Default)]
pub struct TreeReply {
    pub cancel: Option<bool>,
    pub summary: Option<TreeSummary>,
    pub custom_instructions: Option<String>,
    pub replace_instructions: Option<bool>,
    pub label: Option<String>,
}
pub trait CancelReply {
    fn cancelled(&self) -> bool;
}
macro_rules! cancel { ($($r:ty),*) => { $(impl CancelReply for $r {fn cancelled(&self)->bool { self.cancel==Some(true) }})* }; }
cancel!(SwitchReply, ForkReply, CompactReply, TreeReply);
#[derive(Clone)]
pub struct TreePreparation {
    pub target_id: String,
    pub old_leaf_id: Option<String>,
    pub common_ancestor_id: Option<String>,
    pub entries_to_summarize: Vec<SessionEntry>,
    pub user_wants_summary: bool,
    pub custom_instructions: Option<String>,
    pub replace_instructions: Option<bool>,
    pub label: Option<String>,
}
#[derive(Clone, Default)]
pub struct FileOperations {
    pub read: indexmap::IndexSet<String>,
    pub written: indexmap::IndexSet<String>,
    pub edited: indexmap::IndexSet<String>,
}
#[derive(Clone)]
pub struct CompactionSettings {
    pub enabled: bool,
    pub reserve_tokens: f64,
    pub keep_recent_tokens: f64,
}
#[derive(Clone)]
pub struct CompactionPreparation {
    pub first_kept_entry_id: String,
    pub messages_to_summarize: Vec<AgentMessage>,
    pub turn_prefix_messages: Vec<AgentMessage>,
    pub is_split_turn: bool,
    pub tokens_before: f64,
    pub previous_summary: Option<String>,
    pub file_ops: FileOperations,
    pub settings: CompactionSettings,
}
event!(
    SessionBeforeSwitch,
    "session_before_switch",
    SwitchReply {
        reason: SwitchReason,
        target_session_file: Option<String>,
    }
);
event!(
    SessionBeforeFork,
    "session_before_fork",
    ForkReply {
        entry_id: String,
        position: ForkPosition,
    }
);
event!(
    SessionBeforeCompact,
    "session_before_compact",
    CompactReply {
        preparation: CompactionPreparation,
        branch_entries: Vec<SessionEntry>,
        custom_instructions: Option<String>,
        reason: CompactReason,
        will_retry: bool,
        signal: CancellationToken,
    }
);
event!(
    SessionCompact,
    "session_compact",
    () {
        compaction_entry: SessionEntry,
        from_extension: bool,
        reason: CompactReason,
        will_retry: bool,
    }
);
event!(
    SessionCompactFailed,
    "session_compact_failed",
    () {
        reason: CompactReason,
        error_message: Option<String>,
        aborted: bool,
        will_retry: bool,
        from_extension: bool,
    }
);
event!(
    SessionBeforeTree,
    "session_before_tree",
    TreeReply {
        preparation: TreePreparation,
        signal: CancellationToken,
    }
);
event!(
    SessionTree,
    "session_tree",
    () {
        new_leaf_id: Option<String>,
        old_leaf_id: Option<String>,
        summary_entry: Option<SessionEntry>,
        from_extension: Option<bool>,
    }
);
/// Cloning a handle preserves the message's identity, including in-place edits.
#[derive(Clone, Debug)]
pub struct ContextMessage(Arc<std::sync::Mutex<Arc<AgentMessage>>>);
impl From<AgentMessage> for ContextMessage {
    fn from(value: AgentMessage) -> Self {
        Self(Arc::new(std::sync::Mutex::new(Arc::new(value))))
    }
}
impl ContextMessage {
    pub fn snapshot(&self) -> AgentMessage {
        self.read(AgentMessage::clone)
    }
    pub fn read<T>(&self, read: impl FnOnce(&AgentMessage) -> T) -> T {
        read(&self.0.lock().unwrap())
    }
    /// A new identity with the same bytes. An edit through either handle leaves the other unchanged.
    pub fn detached(&self) -> Self {
        Self(Arc::new(std::sync::Mutex::new(
            self.0.lock().unwrap().clone(),
        )))
    }
    pub fn edit<T>(&self, edit: impl FnOnce(&mut AgentMessage) -> T) -> T {
        edit(Arc::make_mut(&mut self.0.lock().unwrap()))
    }
    pub(crate) fn is_system(&self) -> bool {
        self.0.lock().unwrap()["role"] == "system"
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn into_message(self) -> AgentMessage {
        let value = match Arc::try_unwrap(self.0) {
            Ok(v) => v.into_inner().unwrap(),
            Err(a) => a.lock().unwrap().clone(),
        };
        Arc::unwrap_or_clone(value)
    }
}
#[cfg(test)]
#[test]
fn detached_context_message_preserves_edits_only_on_the_retained_handle() {
    use serde_json::json;

    let original = ContextMessage::from(json!({"role":"user","content":"original"}));
    let retained = original.clone();
    let replacement = original.detached();
    assert!(original.same(&retained));
    assert!(!original.same(&replacement));
    retained.edit(|m| m["content"] = json!("retained edit"));
    replacement.edit(|m| m["content"] = json!("replacement edit"));
    assert_eq!(original.snapshot()["content"], "retained edit");
    assert_eq!(replacement.into_message()["content"], "replacement edit");
}

pub type ContextMessages = Vec<ContextMessage>;
event!(
    Context,
    "context",
    ContextMessages {
        messages: ContextMessages,
    }
);
event!(
    ContextWithSystem,
    "context_with_system",
    ContextMessages {
        messages: ContextMessages,
    }
);
event!(
    CacheWarmingDecision,
    "cache_warming_decision",
    WarmingAction {
        warm_cost: f64,
        miss_cost: f64,
        continuation_probability: f64,
        action: WarmingAction,
    }
);
event!(
    BeforeProviderRequest,
    "before_provider_request",
    Value { payload: Value }
);
event!(
    BeforeProviderHeaders,
    "before_provider_headers",
    () {
        headers: IndexMap<String, Option<String>>,
    }
);
event!(
    AfterProviderResponse,
    "after_provider_response",
    () {
        status: u16,
        headers: IndexMap<String, String>,
    }
);
event!(
    ProviderStreamEvent,
    "provider_stream_event",
    () {
        provider: String,
        api: String,
        model: String,
        data: Value,
    }
);
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PromptModel {
    pub id: String,
    pub name: String,
    pub provider: String,
}
impl From<&Model> for PromptModel {
    fn from(model: &Model) -> Self {
        Self {
            id: model.id.clone(),
            name: model.name.clone(),
            provider: model.provider.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PromptOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force_system_prompt: Option<String>,
    pub selected_tools: Vec<String>,
    pub hidden_tools: Vec<String>,
    pub tool_snippets: IndexMap<String, String>,
    pub tool_guidelines: IndexMap<String, Vec<String>>,
    pub prompt_guidelines: Vec<String>,
    pub append_system_prompt: String,
    pub sections: IndexMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<PromptModel>,
    pub cwd: String,
    pub context_files: Vec<ContextFile>,
    pub skills: Vec<Value>,
}
impl Default for PromptOptions {
    fn default() -> Self {
        Self {
            custom_prompt: None,
            force_system_prompt: None,
            selected_tools: ["read", "bash", "edit", "write"]
                .map(str::to_string)
                .to_vec(),
            hidden_tools: vec![],
            tool_snippets: IndexMap::new(),
            tool_guidelines: IndexMap::new(),
            prompt_guidelines: vec![],
            append_system_prompt: String::new(),
            sections: IndexMap::new(),
            model: None,
            cwd: String::new(),
            context_files: vec![],
            skills: vec![],
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContextFile {
    pub path: String,
    pub content: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomMessage {
    pub custom_type: String,
    pub content: InputContent,
    pub display: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<Value>,
}
#[derive(Clone)]
pub enum Trigger {
    User {
        prompt: String,
        images: Option<Vec<ContentBlock>>,
    },
    Custom {
        message: AgentMessage,
    },
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeforeAgentReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<CustomMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
}
pub type RenderPrompt = Arc<dyn Fn(&PromptOptions) -> Result<String> + Send + Sync>;
#[derive(Clone)]
pub struct BeforeAgentStart {
    pub trigger: Trigger,
    options: Arc<std::sync::Mutex<PromptOptions>>,
    render: RenderPrompt,
}
impl Hook for BeforeAgentStart {
    const NAME: &'static str = "before_agent_start";
    type Reply = BeforeAgentReply;
    type Ctx = crate::ExtensionContext;
}
impl BeforeAgentStart {
    pub fn new(trigger: Trigger, options: PromptOptions, render: RenderPrompt) -> Self {
        Self {
            trigger,
            options: Arc::new(std::sync::Mutex::new(options)),
            render,
        }
    }
    pub fn options(&self) -> PromptOptions {
        self.options.lock().unwrap().clone()
    }
    pub fn edit_options<T>(&self, edit: impl FnOnce(&mut PromptOptions) -> T) -> T {
        edit(&mut self.options.lock().unwrap())
    }
    pub fn system_prompt(&self) -> Result<String> {
        (self.render)(&self.options())
    }
}
event!(
    AgentStart,
    "agent_start",
    () {

    }
);
event!(
    AgentEnd,
    "agent_end",
    () {
        messages: Vec<AgentMessage>,
    }
);
event!(
    AgentSettled,
    "agent_settled",
    () {
        aborted: bool,
    }
);
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BoundaryDraft {
    Custom {
        custom_type: String,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        data: Option<Value>,
    },
    CustomMessage {
        #[serde(flatten)]
        message: CustomMessage,
    },
    ContextEdit {
        target_id: String,
        replacement: Value,
    },
    Compaction {
        summary: String,
        first_kept_entry_id: Option<String>,
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        details: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
    },
}
#[derive(Default, Clone, Debug)]
pub struct BoundaryPreview {
    pub context_entries: Vec<ProjectedSessionEntry>,
    pub context_messages: Vec<AgentMessage>,
    pub llm_messages: Vec<Message>,
    pub pending_messages: Vec<AgentMessage>,
    pub can_continue: bool,
}
#[derive(Clone, Default)]
pub struct BoundaryState {
    pub entries: Vec<BoundaryDraft>,
    pub should_continue: bool,
    pub context: BoundaryPreview,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundaryReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<BoundaryDraft>>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "continue")]
    pub should_continue: Option<bool>,
}
pub struct BoundaryResult {
    pub state: BoundaryState,
    pub valid: bool,
}
pub trait Boundary: Hook<Reply = BoundaryReply> {
    fn state(&mut self) -> &mut BoundaryState;
}
event!(
    AgentBeforeSettle,
    "agent_before_settle",
    BoundaryReply {
        state: BoundaryState,
        outcome: Outcome,
    }
);
event!(
    TurnEnd,
    "turn_end",
    BoundaryReply {
        state: BoundaryState,
        outcome: Outcome,
        turn_index: u64,
        message: AgentMessage,
        tool_results: Vec<AgentMessage>,
        message_entry_id: String,
        tool_result_entry_ids: Vec<String>,
    }
);
impl Boundary for AgentBeforeSettle {
    fn state(&mut self) -> &mut BoundaryState {
        &mut self.state
    }
}
impl Boundary for TurnEnd {
    fn state(&mut self) -> &mut BoundaryState {
        &mut self.state
    }
}
event!(
    UiPromptStart,
    "ui_prompt_start",
    () {
        kind: PromptKind,
        title: Option<String>,
    }
);
event!(
    UiPromptEnd,
    "ui_prompt_end",
    () {
        kind: PromptKind,
        title: Option<String>,
    }
);
event!(
    TurnStart,
    "turn_start",
    () {
        turn_index: u64,
        timestamp: i64,
    }
);
event!(
    MessageStart,
    "message_start",
    () {
        message: AgentMessage,
    }
);
event!(
    MessageUpdate,
    "message_update",
    () {
        message: AgentMessage,
        assistant_message_event: AssistantMessageEvent,
    }
);
event!(
    MessageEnd,
    "message_end",
    AgentMessage {
        message: AgentMessage,
    }
);
#[derive(Clone, Debug)]
pub struct ToolId {
    pub tool_call_id: String,
    pub parent_tool_call_id: Option<String>,
    pub tool_name: String,
}
event!(
    ToolExecutionStart,
    "tool_execution_start",
    () {
        tool: ToolId,
        args: Value,
    }
);
event!(
    ToolExecutionUpdate,
    "tool_execution_update",
    () {
        tool: ToolId,
        args: Value,
        partial_result: AgentToolResult,
    }
);
event!(
    ToolExecutionEnd,
    "tool_execution_end",
    () {
        tool: ToolId,
        result: AgentToolResult,
        is_error: bool,
        duration_ms: Option<f64>,
    }
);
event!(
    ModelSelect,
    "model_select",
    () {
        model: Model,
        previous_model: Option<Model>,
        source: ModelSelectSource,
    }
);
event!(
    ThinkingLevelSelect,
    "thinking_level_select",
    () {
        level: ThinkingLevel,
        previous_level: ThinkingLevel,
    }
);
#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminate: Option<bool>,
}
event!(
    ToolCall,
    "tool_call",
    ToolCallReply {
        tool: ToolId,
        input: Map<String, Value>,
    }
);
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResultReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<ContentBlock>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub details: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub structured_content: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}
event!(
    ToolResult,
    "tool_result",
    ToolResultReply {
        tool: ToolId,
        input: Map<String, Value>,
        content: Vec<ContentBlock>,
        details: Option<Value>,
        structured_content: Option<Value>,
        is_error: bool,
        usage: Option<Usage>,
    }
);
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BashResult {
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub cancelled: bool,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_output_error: Option<String>,
}
pub type BashData = Arc<dyn Fn(&[u8]) + Send + Sync>;
pub type BashExec = Arc<
    dyn Fn(
            String,
            String,
            BashData,
            Option<CancellationToken>,
            Option<f64>,
            Option<felan_runtime::Environment>,
        ) -> BoxFuture<'static, Result<Option<i32>>>
        + Send
        + Sync,
>;
pub enum BashReply {
    Operations(BashExec),
    Result(BashResult),
}
event!(
    UserBash,
    "user_bash",
    BashReply {
        command: String,
        exclude_from_context: bool,
        cwd: String,
    }
);
pub type Images = Arc<Vec<ContentBlock>>;
pub enum InputReply {
    Continue,
    Handled,
    Transform {
        text: String,
        images: Option<Images>,
    },
}
event!(
    Input,
    "input",
    InputReply {
        text: String,
        images: Option<Images>,
        source: InputSource,
        streaming_behavior: Option<StreamingBehavior>,
    }
);

impl UiPromptStart {
    pub const REASON: &'static str = "ui_prompt";
}
impl UiPromptEnd {
    pub const REASON: &'static str = "ui_prompt";
}
