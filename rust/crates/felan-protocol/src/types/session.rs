use super::*;

pub type AutomationSource = String;

pub type ChannelProvider = String;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveMessageDisplay {
    pub message: String,
    pub display: AssistantDisplay,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveStream {
    pub message: String,
    pub id: String,
    pub kind: ActiveStreamKind,
    pub text: String,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantDisplay {
    pub kind: literal::Assistant,
    pub timestamp: u64,
    pub api: String,
    pub provider: String,
    pub model: String,
    pub stop_reason: StopReason,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub error_message: Option<String>,
    pub usage: AssistantDisplayUsage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub tools: CatalogTools,
    pub commands: CatalogCommands,
    pub models: CatalogModels,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Child {
    pub session: String,
    pub parent: String,
    pub root: String,
    pub title: String,
    pub run: Run,
    pub state: ChildState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandCatalogEntry {
    pub name: String,
    pub description: String,
    pub source: String,
    pub kind: CommandCatalogEntryKind,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub scope: Option<CommandCatalogEntryScope>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionOnlyStream {
    pub message: String,
    pub id: String,
    pub kind: ActiveStreamKind,
    pub reason: CompletionOnlyStreamReason,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Content {
    Text(Box<ContentText>),
    Thinking(Box<ContentThinking>),
    PromptAttachment(Box<PromptAttachment>),
    ToolCall(Box<ContentToolCall>),
    ToolResult(Box<ContentToolResult>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Execution {
    pub id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub label: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub description: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub completion_pending: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub created_at: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub started_at: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub completed_at: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session: Option<ExecutionSession>,
    pub state: ExecutionState,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<Model>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub result: Option<ExecutionResult>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub usage: Option<ExecutionUsage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionsPage {
    pub items: ExecutionsPageItems,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub revision: u64,
    pub branch: String,
    pub entries: HistoryPageEntries,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum KnownSessionChange {
    MessageCompleted(Box<KnownSessionChangeMessageCompleted>),
    ToolUpdated(Box<KnownSessionChangeToolUpdated>),
    RunUpdated(Box<KnownSessionChangeRunUpdated>),
    QueueUpdated(Box<KnownSessionChangeQueueUpdated>),
    InteractionRequested(Box<KnownSessionChangeInteractionRequested>),
    InteractionResolved(Box<KnownSessionChangeInteractionResolved>),
    MetadataUpdated(Box<KnownSessionChangeMetadataUpdated>),
    ModelUpdated(Box<KnownSessionChangeModelUpdated>),
    BranchUpdated(Box<KnownSessionChangeBranchUpdated>),
    PolicyUpdated(Box<KnownSessionChangePolicyUpdated>),
    ChildUpdated(Box<KnownSessionChangeChildUpdated>),
    ExecutionsChanged(Box<KnownSessionChangeExecutionsChanged>),
    ProcessUpdated(Box<KnownSessionChangeProcessUpdated>),
    TasksUpdated(Box<KnownSessionChangeTasksUpdated>),
    PresentationUpdated(Box<KnownSessionChangePresentationUpdated>),
    PresentationRemoved(Box<KnownSessionChangePresentationRemoved>),
    CatalogUpdated(Box<KnownSessionChangeCatalogUpdated>),
    StreamCompletionOnly(Box<KnownSessionChangeStreamCompletionOnly>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageDisplay {
    Assistant(Box<AssistantDisplay>),
    Tool(Box<ToolDisplay>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub entry_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_entry_id: Option<String>,
    pub role: MessageRole,
    pub content: MessageContent,
    pub timestamp: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub custom_type: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<serde_json::Value>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Origin {
    Tui(Box<OriginTui>),
    Automation(Box<OriginAutomation>),
    Web(Box<OriginWeb>),
    Channel(Box<OriginChannel>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    pub effective: PolicyEffective,
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresentationEvent {
    pub v: literal::One,
    pub session: String,
    pub presentation_event: PresentationEventPresentationEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Presentation {
    Notification(Box<PresentationNotification>),
    Title(Box<PresentationTitle>),
    Widget(Box<PresentationWidget>),
    MessageDisplay(Box<PresentationMessageDisplay>),
    UiPresentation(Box<UiPresentation>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessPage {
    pub entries: ProcessPageEntries,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Process {
    pub id: String,
    pub session: String,
    pub root: String,
    pub kind: ProcessKind,
    pub state: ProcessState,
    pub command: String,
    pub started_at: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub exit_code: Option<serde_json::Number>,
    pub controllable: bool,
    pub output_offset: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PromptAttachment {
    Text(Box<PromptAttachmentText>),
    Image(Box<PromptAttachmentImage>),
    ResourceLink(Box<PromptAttachmentResourceLink>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub text: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub attachments: Option<PromptAttachments>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    pub id: String,
    pub kind: QueueItemKind,
    pub prompt: Prompt,
    pub origin: Origin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub state: PublishedSessionRunState,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub turn_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SessionChange {
    KnownSessionChange(Box<KnownSessionChange>),
    UnknownSessionChange(Box<UnknownSessionChange>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEvent {
    pub v: literal::One,
    pub session: String,
    pub rev: u64,
    pub change: SessionChange,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub session: String,
    pub root: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent: Option<String>,
    pub revision: u64,
    pub cwd: String,
    pub title: String,
    pub state: ChildState,
    pub residency: SessionSnapshotResidency,
    pub branch: String,
    pub history: HistoryPage,
    pub model: Model,
    pub thinking: Thinking,
    pub queue: SessionSnapshotQueue,
    pub run: Run,
    pub catalog: Catalog,
    pub policy: Policy,
    pub interactions: SessionSnapshotInteractions,
    pub children: SessionSnapshotChildren,
    pub processes: ProcessPageEntries,
    pub tools: SessionSnapshotTools,
    pub presentation: SessionSnapshotPresentation,
    pub active_streams: SessionSnapshotActiveStreams,
    pub completion_only_streams: SessionSnapshotCompletionOnlyStreams,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub executions_generation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub session: String,
    pub root: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent: Option<String>,
    pub cwd: String,
    pub state: ChildState,
    pub residency: SessionSnapshotResidency,
    pub title: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub preview: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<Model>,
    pub last_activity: u64,
    pub run: Run,
    pub policy: Policy,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsPage {
    pub entries: SessionsPageEntries,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
}

strings!(StopReason { Stop="stop",Length="length",ToolUse="toolUse",Error="error",Aborted="aborted" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredEventRow {
    pub schema_version: literal::One,
    pub session: String,
    pub rev: u64,
    pub change: SessionChange,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextStreamEvent {
    pub v: literal::One,
    pub session: String,
    pub stream: TextStreamEventStream,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCatalogEntry {
    pub name: String,
    pub label: String,
    pub description: String,
    pub parameters: serde_json::Value,
    pub provenance: ToolCatalogEntryProvenance,
    pub source: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolDisplay {
    pub kind: literal::Tool,
    pub timestamp: u64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolState {
    pub id: String,
    pub name: String,
    pub message: String,
    pub state: ToolStateState,
    pub output: String,
    pub truncated: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreePage {
    pub revision: u64,
    pub branch: String,
    pub entries: TreePageEntries,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnknownSessionChange(pub indexmap::IndexMap<String, serde_json::Value>);

strings!(ActiveStreamKind { Assistant="assistant",Thinking="thinking" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantDisplayUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_tokens: u64,
    pub cost: AssistantDisplayUsageCost,
}

pub type CatalogTools = Vec<ToolCatalogEntry>;

pub type CatalogCommands = Vec<CommandCatalogEntry>;

pub type CatalogModels = Vec<CatalogModelsItem>;

strings!(ChildState { Open="open",Closed="closed" });

strings!(CommandCatalogEntryKind { Extension="extension",Skill="skill" });

strings!(CommandCatalogEntryScope { Temporary="temporary",Project="project",User="user" });

strings!(CompletionOnlyStreamReason { Limit="limit",Lost="lost" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentText {
    pub r#type: literal::Text,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentThinking {
    pub r#type: literal::Thinking,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentToolCall {
    pub r#type: literal::ToolCall,
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentToolResult {
    pub r#type: literal::ToolResult,
    pub id: String,
    pub text: String,
    pub is_error: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionSession {
    pub id: String,
    pub root: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent: Option<String>,
}

strings!(ExecutionState { Queued="queued",Running="running",Completed="completed",Failed="failed",Cancelled="cancelled" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionResult {
    pub text: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub error: Option<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    #[serde(rename = "cacheWrite1h")]
    pub cache_write1h: u64,
    pub cost: f64,
}

pub type ExecutionsPageItems = Vec<Execution>;

pub type HistoryPageEntries = Vec<Message>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeMessageCompleted {
    pub r#type: literal::MessageCompleted,
    pub message: Message,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeToolUpdated {
    pub r#type: literal::ToolUpdated,
    pub tool: ToolState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeRunUpdated {
    pub r#type: literal::RunUpdated,
    pub run: Run,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeQueueUpdated {
    pub r#type: literal::QueueUpdated,
    pub queue: SessionSnapshotQueue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeInteractionRequested {
    pub r#type: literal::InteractionRequested,
    pub interaction: Interaction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeInteractionResolved {
    pub r#type: literal::InteractionResolved,
    pub interaction: Interaction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeMetadataUpdated {
    pub r#type: literal::MetadataUpdated,
    pub title: String,
    pub state: ChildState,
    pub residency: SessionSnapshotResidency,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeModelUpdated {
    pub r#type: literal::ModelUpdated,
    pub model: Model,
    pub thinking: Thinking,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeBranchUpdated {
    pub r#type: literal::BranchUpdated,
    pub branch: String,
    pub history: HistoryPage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangePolicyUpdated {
    pub r#type: literal::PolicyUpdated,
    pub policy: Policy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeChildUpdated {
    pub r#type: literal::ChildUpdated,
    pub child: Child,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeExecutionsChanged {
    pub r#type: literal::ExecutionsChanged,
    pub generation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeProcessUpdated {
    pub r#type: literal::ProcessUpdated,
    pub process: Process,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeTasksUpdated {
    pub r#type: literal::TasksUpdated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangePresentationUpdated {
    pub r#type: literal::PresentationUpdated,
    pub presentation: Presentation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangePresentationRemoved {
    pub r#type: literal::PresentationRemoved,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeCatalogUpdated {
    pub r#type: literal::CatalogUpdated,
    pub catalog: Catalog,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSessionChangeStreamCompletionOnly {
    pub r#type: literal::StreamCompletionOnly,
    pub stream: CompletionOnlyStream,
}

strings!(MessageRole { User="user",Assistant="assistant",Tool="tool",System="system",Custom="custom" });

pub type MessageContent = Vec<Content>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginTui {
    pub kind: ClientKind,
    pub attachment: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginAutomation {
    pub kind: literal::Automation,
    pub source: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginWeb {
    pub kind: literal::Web,
    pub user: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginChannel {
    pub kind: literal::Channel,
    pub provider: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub user: Option<String>,
    pub command: String,
}

strings!(PolicyEffective { HostDefault="host-default",AcpStrict="acp-strict" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresentationEventPresentationEvent {
    pub sequence: u64,
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationNotification {
    pub id: String,
    pub kind: literal::Notification,
    pub level: UiStatusSeverity,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationTitle {
    pub id: String,
    pub kind: literal::Title,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationWidget {
    pub id: String,
    pub kind: literal::Widget,
    pub text: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub placement: Option<PresentationWidgetPlacement>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationMessageDisplay {
    pub id: String,
    pub kind: literal::MessageDisplay,
    pub data: ActiveMessageDisplay,
}

pub type ProcessPageEntries = Vec<Process>;

strings!(ProcessKind { Foreground="foreground",Detached="detached",Pty="pty" });

strings!(ProcessState { Running="running",Exited="exited",Missing="missing",Interrupted="interrupted" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptAttachmentText {
    pub r#type: literal::Text,
    pub text: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptAttachmentImage {
    pub r#type: literal::Image,
    pub mime_type: PromptAttachmentImageMimeType,
    pub data: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptAttachmentResourceLink {
    pub r#type: literal::ResourceLink,
    pub uri: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub mime_type: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub description: Option<String>,
}

pub type PromptAttachments = Vec<PromptAttachment>;

strings!(QueueItemKind { Steer="steer",FollowUp="follow_up" });

strings!(SessionSnapshotResidency { Warm="warm",Evicted="evicted" });

pub type SessionSnapshotQueue = Vec<QueueItem>;

pub type SessionSnapshotInteractions = Vec<Interaction>;

pub type SessionSnapshotChildren = Vec<Child>;

pub type SessionSnapshotTools = Vec<ToolState>;

pub type SessionSnapshotPresentation = Vec<Presentation>;

pub type SessionSnapshotActiveStreams = Vec<ActiveStream>;

pub type SessionSnapshotCompletionOnlyStreams = Vec<CompletionOnlyStream>;

pub type SessionsPageEntries = Vec<SessionSummary>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextStreamEventStream {
    pub message: String,
    pub id: String,
    pub kind: ActiveStreamKind,
    pub offset: u64,
}

strings!(ToolCatalogEntryProvenance { Builtin="builtin",External="external" });

strings!(ToolStateState { Running="running",Completed="completed",Failed="failed",Interrupted="interrupted" });

pub type TreePageEntries = Vec<TreePageEntriesItem>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantDisplayUsageCost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub total: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModelsItem {
    pub provider: String,
    pub id: String,
    pub label: String,
    pub thinking: CatalogModelsItemThinking,
}

strings!(PresentationWidgetPlacement { AboveEditor="aboveEditor",BelowEditor="belowEditor" });

strings!(PromptAttachmentImageMimeType { ImagePng="image/png",ImageJpeg="image/jpeg",ImageGif="image/gif",ImageWebp="image/webp" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreePageEntriesItem {
    pub id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent: Option<String>,
    pub kind: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub role: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub label: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub label_timestamp: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<String>,
    pub summary: String,
    pub timestamp: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub stop_reason: Option<StopReason>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub error_message: Option<String>,
}

pub type CatalogModelsItemThinking = Vec<Thinking>;
