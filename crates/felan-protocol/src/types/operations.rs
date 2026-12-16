use super::*;

pub type Base64 = String;

pub type CancelResult = EmptyObject;

pub type CloseParams = EmptyObject;

pub type CloseResult = EmptyObject;

pub type CompactResult = PromptResult;

pub type ConfigSetResult = EmptyObject;

pub type DetachResult = EmptyObject;

pub type ExecutionsCancelResult = Execution;

pub type ExecutionsListResult = ExecutionsPage;

pub type ExecutionsReadResult = Execution;

pub type ExecutionsSteerResult = Execution;

pub type FollowUpParams = Prompt;

pub type FollowUpResult = SteerResult;

pub type ForkResult = SessionsCreateResult;

pub type HostLogsParams = PageRequest;

pub type HostOpenInteractionResult = EmptyObject;

pub type HostRestartParams = HostStopParams;

pub type HostRestartResult = HostStopResult;

pub type HostSetupAnswerResult = EmptyObject;

pub type HostSetupCancelParams = HostSetupReadParams;

pub type HostSetupCancelResult = EmptyObject;

pub type HostSetupCatalogParams = EmptyObject;

pub type HostSetupCatalogResult = SetupCatalog;

pub type HostSetupStatusParams = EmptyObject;

pub type HostSetupStatusResult = SetupStatus;

pub type HostSetupOpenLinkResult = EmptyObject;

pub type HostSetupReadResult = SetupJob;

pub type HostSetupStartParams = SetupStart;

pub type HostSetupStartResult = SetupJob;

pub type HostStatusResult = HostStatus;

pub type HostSubscriptionsParams = EmptyObject;

pub type HostSubscriptionsResult = HostSubscriptions;

pub type InteractionAnswerResult = EmptyObject;

pub type ProcessesListResult = ProcessPage;

pub type ProcessesStopResult = EmptyObject;

pub type PromptParams = Prompt;

pub type QueueClearParams = EmptyObject;

pub type QueueUpdateResult = EmptyObject;

pub type RemoteConfigureResult = RemoteStatus;

pub type RemoteStatusParams = EmptyObject;

pub type RemoteStatusResult = RemoteStatus;

pub type SessionBranchSelectResult = EmptyObject;

pub type SessionCloneParams = EmptyObject;

pub type SessionCloneResult = SessionsCreateResult;

pub type SessionDeleteParams = EmptyObject;

pub type SessionDeleteResult = EmptyObject;

pub type SessionEntryLabelResult = EmptyObject;

pub type SessionHistoryResult = HistoryPage;

pub type SessionImportResult = SessionsCreateResult;

pub type SessionReloadParams = EmptyObject;

pub type SessionReloadResult = EmptyObject;

pub type SessionRemoteResult = EmptyObject;

pub type SessionRenameResult = EmptyObject;

pub type SessionTreeParams = PageRequest;

pub type SessionTreeResult = TreePage;

pub type SessionsListResult = SessionsPage;

pub type SetModelParams = Model;

pub type SetModelResult = EmptyObject;

pub type SetThinkingResult = EmptyObject;

pub type SteerParams = Prompt;

pub type UiActionParams = UiActionRequest;

pub type UiActionResult = EmptyObject;

strings!(ConfigScope { Session="session",Project="project",Global="global" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigValues {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub extension_config: Option<ConfigValuesExtensionConfig>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub codemode: Option<ConfigValuesCodemode>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub image_auto_resize: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub block_images: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub auto_compact: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub skill_commands: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub steering_mode: Option<ConfigValuesSteeringMode>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub follow_up_mode: Option<ConfigValuesSteeringMode>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub transport: Option<ConfigValuesTransport>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cache_warming: Option<ConfigValuesCacheWarming>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub http_idle_timeout_ms: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_thinking_levels: Option<ConfigValuesModelThinkingLevels>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub scoped_models: Option<ConfigValuesScopedModels>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_model: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_thinking: Option<Thinking>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub classifier_model: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub voice: Option<VoiceConfig>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub builtin_extensions: Option<ConfigValuesBuiltinExtensions>,
}

pub type ExtensionSettings = Vec<ExtensionSettingsItem>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloResult {
    pub attachment_id: String,
    pub principal: String,
    pub daemon_version: String,
    pub protocol: literal::One,
    pub identity: DaemonIdentity,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub composition: Option<HostComposition>,
    pub operations: ConfigValuesScopedModels,
    pub interaction_kinds: HelloResultInteractionKinds,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub capabilities: Option<HelloResultCapabilities>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostComposition {
    pub manager_package: String,
    pub manager_version: String,
    pub provider_digest: String,
    pub config_digest: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub restart_required: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub state: ControlResponseState,
    pub identity: DaemonIdentity,
    pub daemon_version: String,
    pub protocol: literal::One,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub composition: Option<HostComposition>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub blocked: Option<HostBlocked>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub held: Option<HostHeld>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub stop_modes: Option<ControlResponseStopModes>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub holds_runs: Option<literal::True>,
    pub active: HostStatusActive,
    pub setup_needs: HostStatusSetupNeeds,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostSubscriptions {
    pub subscriptions: HostSubscriptionsSubscriptions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RemoteConfigureParams {
    Login(Box<RemoteConfigureParamsLogin>),
    Logout(Box<RemoteConfigureParamsLogout>),
    CancelPairing(Box<RemoteConfigureParamsCancelPairing>),
    Share(Box<RemoteConfigureParamsShare>),
    OpenProject(Box<RemoteConfigureParamsOpenProject>),
    CloseProject(Box<RemoteConfigureParamsCloseProject>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SessionCommand {
    Attach(Box<SessionCommandAttach>),
    Detach(Box<SessionCommandDetach>),
    Close(Box<SessionCommandClose>),
    Prompt(Box<SessionCommandPrompt>),
    Steer(Box<SessionCommandSteer>),
    FollowUp(Box<SessionCommandFollowUp>),
    Cancel(Box<SessionCommandCancel>),
    SetModel(Box<SessionCommandSetModel>),
    SetThinking(Box<SessionCommandSetThinking>),
    Compact(Box<SessionCommandCompact>),
    Fork(Box<SessionCommandFork>),
    CommandInvoke(Box<SessionCommandCommandInvoke>),
    InteractionAnswer(Box<SessionCommandInteractionAnswer>),
    UiAction(Box<SessionCommandUiAction>),
    SessionRemote(Box<SessionCommandSessionRemote>),
    SessionRename(Box<SessionCommandSessionRename>),
    SessionTree(Box<SessionCommandSessionTree>),
    SessionBranchSelect(Box<SessionCommandSessionBranchSelect>),
    SessionEntryLabel(Box<SessionCommandSessionEntryLabel>),
    SessionClone(Box<SessionCommandSessionClone>),
    SessionExport(Box<SessionCommandSessionExport>),
    SessionDelete(Box<SessionCommandSessionDelete>),
    SessionHistory(Box<SessionCommandSessionHistory>),
    QueueUpdate(Box<SessionCommandQueueUpdate>),
    QueueClear(Box<SessionCommandQueueClear>),
    ShellExecute(Box<SessionCommandShellExecute>),
    ConfigGet(Box<SessionCommandConfigGet>),
    ConfigSet(Box<SessionCommandConfigSet>),
    SessionReload(Box<SessionCommandSessionReload>),
    ProcessesList(Box<SessionCommandProcessesList>),
    ProcessesRead(Box<SessionCommandProcessesRead>),
    ProcessesWrite(Box<SessionCommandProcessesWrite>),
    ProcessesStop(Box<SessionCommandProcessesStop>),
    ExecutionsList(Box<SessionCommandExecutionsList>),
    ExecutionsRead(Box<SessionCommandExecutionsRead>),
    ExecutionsSteer(Box<SessionCommandExecutionsSteer>),
    ExecutionsCancel(Box<SessionCommandExecutionsCancel>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupCatalog {
    pub providers: SetupCatalogProviders,
    pub credentials: SetupCatalogCredentials,
    pub dependencies: SetupCatalogDependencies,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupStatus {
    pub providers: SetupCatalogProviders,
    pub credentials: SetupCatalogCredentials,
    pub dependencies: Vec<SetupStatusDependency>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub dependency_installs: Option<DependencyInstalls>,
}

strings!(DependencyTiming { Start="start",FirstUse="first-use" });
strings!(DependencySource { Managed="managed",Path="path" });
strings!(DependencyInstalls { Allow="allow",Ask="ask",Deny="deny" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupJob {
    pub id: String,
    pub kind: SetupJobKind,
    pub state: SetupJobState,
    pub message: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub prompt: Option<SetupPrompt>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub links: Option<SetupJobLinks>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SetupPrompt {
    Input(Box<SetupPromptInput>),
    Select(Box<SetupPromptSelect>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SetupStart {
    Logout(Box<SetupStartLogout>),
    Login(Box<SetupStartLogin>),
    Dependencies(Box<SetupStartDependencies>),
}

strings!(SubscriptionProvider { Anthropic="anthropic",Codex="codex",Xai="xai",Openai="openai" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionUsage {
    pub provider: SubscriptionProvider,
    pub model_provider: String,
    pub label: String,
    pub windows: SubscriptionUsageWindows,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub updated_at: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub error: Option<SubscriptionUsageError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionUsageWindow {
    pub label: String,
    pub used_percent: f64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reset_at: Option<String>,
}

strings!(Operation { Hello="hello",HostStatus="host.status",RemoteStatus="remote.status",RemoteConfigure="remote.configure",SessionsList="sessions.list",SessionsCreate="sessions.create",Attach="attach",Detach="detach",Close="close",Prompt="prompt",Steer="steer",FollowUp="follow_up",Cancel="cancel",SetModel="set_model",SetThinking="set_thinking",Compact="compact",Fork="fork",CommandInvoke="command.invoke",InteractionAnswer="interaction.answer",SessionRename="session.rename",UiAction="ui.action",SessionRemote="session.remote",SessionTree="session.tree",SessionBranchSelect="session.branch.select",SessionEntryLabel="session.entry.label",SessionClone="session.clone",SessionImport="session.import",SessionExport="session.export",SessionDelete="session.delete",SessionHistory="session.history",QueueUpdate="queue.update",QueueClear="queue.clear",ShellExecute="shell.execute",ConfigGet="config.get",ConfigSet="config.set",SessionReload="session.reload",HostSetupCatalog="host.setup.catalog",HostSetupStatus="host.setup.status",HostSetupStart="host.setup.start",HostSetupRead="host.setup.read",HostSetupAnswer="host.setup.answer",HostSetupCancel="host.setup.cancel",HostOpenInteraction="host.open_interaction",HostSetupOpenLink="host.setup.open_link",HostSubscriptions="host.subscriptions",HostVoiceModels="host.voice.models",HostVoiceConnect="host.voice.connect",HostVoiceRoute="host.voice.route",ProcessesList="processes.list",ProcessesRead="processes.read",ProcessesWrite="processes.write",ProcessesStop="processes.stop",HostStop="host.stop",ExecutionsList="executions.list",ExecutionsRead="executions.read",ExecutionsSteer="executions.steer",ExecutionsCancel="executions.cancel",HostRestart="host.restart",HostLogs="host.logs" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloParams {
    pub client_version: String,
    pub protocol: literal::One,
    pub kind: ClientKind,
    pub interaction_kinds: HelloResultInteractionKinds,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub capabilities: Option<HelloResultCapabilities>,
    pub target: DaemonTarget,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsListParams {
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
    pub limit: Option<serde_json::Number>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cwd: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsCreateParams {
    pub cwd: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session_dir: Option<String>,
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
    pub thinking: Option<Thinking>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub config: Option<ConfigValues>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub require_policy: Option<literal::AcpStrict>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub extensions: Option<SessionsCreateParamsExtensions>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsCreateResult {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachParams {
    pub expected: DaemonIdentity,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub require_policy: Option<literal::AcpStrict>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachResult {
    pub attachment_id: String,
    pub snapshot: SessionSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetachParams {
    pub attachment_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResult {
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SteerResult {
    Variant1(Box<SteerResultVariant1>),
    Variant2(Box<SteerResultVariant2>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelParams {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetThinkingParams {
    pub thinking: Thinking,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactParams {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub instructions: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub method: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkParams {
    pub from: ForkParamsFrom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInvokeParams {
    pub name: String,
    pub arguments: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub attachments: Option<PromptAttachments>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub delivery: Option<QueueItemKind>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInvokeResult {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub run_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub item_id: Option<String>,
    pub status: CommandInvokeResultStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAnswerParams {
    pub interaction_id: String,
    pub answer: InteractionAnswerParamsAnswer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRenameParams {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRemoteParams {
    pub shared: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionBranchSelectParams {
    pub entry_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub summarize: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEntryLabelParams {
    pub entry_id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionImportParams {
    pub path: String,
    pub cwd: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub require_policy: Option<literal::AcpStrict>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionExportParams {
    pub format: SessionExportParamsFormat,
    pub destination: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionExportResult {
    pub destination: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHistoryParams {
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
    pub limit: Option<serde_json::Number>,
    pub revision: u64,
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueUpdateParams {
    pub kind: QueueItemKind,
    pub expected_revision: u64,
    pub edits: QueueUpdateParamsEdits,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueClearResult {
    pub steering: QueueClearResultSteering,
    pub follow_up: QueueClearResultSteering,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellExecuteParams {
    pub command: String,
    pub include_in_context: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellExecuteResult {
    pub resource_id: String,
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigGetParams {
    pub scope: ConfigScope,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigGetResult {
    pub writable: bool,
    pub values: ConfigValues,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub extensions: Option<ExtensionSettings>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub catalog: Option<Catalog>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub credential_setup: Option<ConfigGetResultCredentialSetup>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSetParams {
    pub scope: ConfigScope,
    pub values: ConfigValues,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSetupReadParams {
    pub job_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSetupAnswerParams {
    pub job_id: String,
    pub prompt_id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostOpenInteractionParams {
    pub interaction_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSetupOpenLinkParams {
    pub job_id: String,
    pub index: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessesListParams {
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
    pub limit: Option<serde_json::Number>,
    pub root: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessesReadParams {
    pub root: String,
    pub resource_id: String,
    pub offset: u64,
    pub limit: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessesReadResult {
    pub resource_id: String,
    pub offset: u64,
    pub next_offset: u64,
    pub data: String,
    pub state: ProcessState,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub exit_code: Option<serde_json::Number>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessesWriteParams {
    pub root: String,
    pub resource_id: String,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessesWriteResult {
    pub written_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessesStopParams {
    pub root: String,
    pub resource_id: String,
    pub signal: ProcessesStopParamsSignal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStopParams {
    pub expected: DaemonIdentity,
    pub mode: HostMode,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub step_timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStopResult {
    pub state: ControlResponseState,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub held: Option<HostHeld>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionsListParams {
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
    pub limit: Option<serde_json::Number>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub include_descendants: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionsReadParams {
    pub execution_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionsSteerParams {
    pub execution_id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionsCancelParams {
    pub execution_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLogsResult {
    pub entries: HostLogsResultEntries,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
}

pub type ConfigValuesExtensionConfig = indexmap::IndexMap<String, ConfigValuesExtensionConfigEntry>;

strings!(ConfigValuesCodemode { Off="off",On="on",Only="only" });

strings!(ConfigValuesSteeringMode { OneAtATime="one-at-a-time",All="all" });

strings!(ConfigValuesTransport { Sse="sse",Websocket="websocket",WebsocketCached="websocket-cached",Auto="auto" });

strings!(ConfigValuesCacheWarming { Off="off",Streaming="streaming",Idle="idle" });

pub type ConfigValuesModelThinkingLevels = indexmap::IndexMap<String, Thinking>;

pub type ConfigValuesScopedModels = Vec<String>;

pub type ConfigValuesBuiltinExtensions = indexmap::IndexMap<String, bool>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSettingsItem {
    pub id: String,
    pub title: String,
    pub fields: ExtensionSettingsItemFields,
}

pub type HelloResultInteractionKinds = Vec<InteractionKind>;

pub type HelloResultCapabilities = Vec<UiCapability>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatusActive {
    pub sessions: u64,
    pub runs: u64,
    pub work: u64,
    pub attachments: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub work_by_kind: Option<HostStatusActiveWorkByKind>,
}

pub type HostStatusSetupNeeds = Vec<HostStatusSetupNeedsItem>;

pub type HostSubscriptionsSubscriptions = Vec<SubscriptionUsage>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConfigureParamsLogin {
    pub action: literal::Login,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub api_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConfigureParamsLogout {
    pub action: literal::Logout,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConfigureParamsCancelPairing {
    pub action: literal::CancelPairing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConfigureParamsShare {
    pub action: literal::Share,
    pub share: RemoteStatusShare,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConfigureParamsOpenProject {
    pub action: literal::OpenProject,
    pub path: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConfigureParamsCloseProject {
    pub action: literal::CloseProject,
    pub id: String,
}

pub type SessionCommandAttach = ScopedCommand<literal::Attach, AttachParams>;

pub type SessionCommandDetach = ScopedCommand<literal::Detach, DetachParams>;

pub type SessionCommandClose = ScopedCommand<literal::Close, HostStatusParams>;

pub type SessionCommandPrompt = ScopedCommand<literal::Prompt, Prompt>;

pub type SessionCommandSteer = ScopedCommand<literal::Steer, Prompt>;

pub type SessionCommandFollowUp = ScopedCommand<literal::FollowUp, Prompt>;

pub type SessionCommandCancel = ScopedCommand<literal::Cancel, CancelParams>;

pub type SessionCommandSetModel = ScopedCommand<literal::SetModel, Model>;

pub type SessionCommandSetThinking = ScopedCommand<literal::SetThinking, SetThinkingParams>;

pub type SessionCommandCompact = ScopedCommand<literal::Compact, CompactParams>;

pub type SessionCommandFork = ScopedCommand<literal::Fork, ForkParams>;

pub type SessionCommandCommandInvoke = ScopedCommand<literal::CommandInvoke, CommandInvokeParams>;

pub type SessionCommandInteractionAnswer =
    ScopedCommand<literal::InteractionAnswer, InteractionAnswerParams>;

pub type SessionCommandUiAction = ScopedCommand<literal::UiAction, UiActionRequest>;

pub type SessionCommandSessionRemote = ScopedCommand<literal::SessionRemote, SessionRemoteParams>;

pub type SessionCommandSessionRename = ScopedCommand<literal::SessionRename, SessionRenameParams>;

pub type SessionCommandSessionTree = ScopedCommand<literal::SessionTree, PageRequest>;

pub type SessionCommandSessionBranchSelect =
    ScopedCommand<literal::SessionBranchSelect, SessionBranchSelectParams>;

pub type SessionCommandSessionEntryLabel =
    ScopedCommand<literal::SessionEntryLabel, SessionEntryLabelParams>;

pub type SessionCommandSessionClone = ScopedCommand<literal::SessionClone, HostStatusParams>;

pub type SessionCommandSessionExport = ScopedCommand<literal::SessionExport, SessionExportParams>;

pub type SessionCommandSessionDelete = ScopedCommand<literal::SessionDelete, HostStatusParams>;

pub type SessionCommandSessionHistory =
    ScopedCommand<literal::SessionHistory, SessionHistoryParams>;

pub type SessionCommandQueueUpdate = ScopedCommand<literal::QueueUpdate, QueueUpdateParams>;

pub type SessionCommandQueueClear = ScopedCommand<literal::QueueClear, HostStatusParams>;

pub type SessionCommandShellExecute = ScopedCommand<literal::ShellExecute, ShellExecuteParams>;

pub type SessionCommandConfigGet = ScopedCommand<literal::ConfigGet, ConfigGetParams>;

pub type SessionCommandConfigSet = ScopedCommand<literal::ConfigSet, ConfigSetParams>;

pub type SessionCommandSessionReload = ScopedCommand<literal::SessionReload, HostStatusParams>;

pub type SessionCommandProcessesList = ScopedCommand<literal::ProcessesList, ProcessesListParams>;

pub type SessionCommandProcessesRead = ScopedCommand<literal::ProcessesRead, ProcessesReadParams>;

pub type SessionCommandProcessesWrite =
    ScopedCommand<literal::ProcessesWrite, ProcessesWriteParams>;

pub type SessionCommandProcessesStop = ScopedCommand<literal::ProcessesStop, ProcessesStopParams>;

pub type SessionCommandExecutionsList =
    ScopedCommand<literal::ExecutionsList, ExecutionsListParams>;

pub type SessionCommandExecutionsRead =
    ScopedCommand<literal::ExecutionsRead, ExecutionsReadParams>;

pub type SessionCommandExecutionsSteer =
    ScopedCommand<literal::ExecutionsSteer, ExecutionsSteerParams>;

pub type SessionCommandExecutionsCancel =
    ScopedCommand<literal::ExecutionsCancel, ExecutionsCancelParams>;

pub type SetupCatalogProviders = Vec<SetupCatalogProvidersItem>;

pub type SetupCatalogCredentials = Vec<SetupCatalogCredentialsItem>;

pub type SetupCatalogDependencies = Vec<SetupCatalogDependenciesItem>;

strings!(SetupJobKind { Login="login",Logout="logout",Dependencies="dependencies" });

strings!(SetupJobState { Running="running",Waiting="waiting",Cancelling="cancelling",Completed="completed",Cancelled="cancelled",Failed="failed" });

pub type SetupJobLinks = Vec<SetupJobLinksItem>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupPromptInput {
    pub id: String,
    pub kind: literal::Input,
    pub message: String,
    pub secret: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub placeholder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupPromptSelect {
    pub id: String,
    pub kind: literal::Select,
    pub message: String,
    pub choices: SetupPromptSelectChoices,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupStartLogout {
    pub kind: literal::Logout,
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupStartLogin {
    pub kind: literal::Login,
    pub provider: String,
    pub method: SetupStartLoginMethod,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupStartDependencies {
    pub kind: literal::Dependencies,
    pub choices: SetupStartDependenciesChoices,
}

pub type SubscriptionUsageWindows = Vec<SubscriptionUsageWindow>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionUsageError {
    pub code: SubscriptionUsageErrorCode,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub http_status: Option<u64>,
}

pub type SessionsCreateParamsExtensions = Vec<String>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerResultVariant1 {
    pub item_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub status: Option<Never>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerResultVariant2 {
    pub status: literal::Handled,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub item_id: Option<Never>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ForkParamsFrom {
    Entry(Box<ForkParamsFromEntry>),
    Position(Box<ForkParamsFromPosition>),
}

strings!(CommandInvokeResultStatus { Completed="completed",Started="started",Waiting="waiting",Queued="queued" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InteractionAnswerParamsAnswer {
    InteractionAnswer(Box<InteractionAnswer>),
    UserCancellation(Box<UserCancellation>),
}

strings!(SessionExportParamsFormat { Html="html",Jsonl="jsonl" });

pub type QueueUpdateParamsEdits = Vec<QueueUpdateParamsEditsItem>;

pub type QueueClearResultSteering = Vec<String>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigGetResultCredentialSetup {
    pub provisioning_id: String,
}

strings!(ProcessesStopParamsSignal { Sigterm="SIGTERM",Sigkill="SIGKILL" });

pub type HostLogsResultEntries = Vec<HostLogsResultEntriesItem>;

pub type ConfigValuesExtensionConfigEntry = indexmap::IndexMap<String, serde_json::Value>;

pub type ExtensionSettingsItemFields = Vec<ExtensionSettingsItemFieldsItem>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatusActiveWorkByKind {
    pub sessions: u64,
    pub processes: u64,
    pub interactions: u64,
    pub providers: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatusSetupNeedsItem {
    pub code: String,
    pub message: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub provisioning_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupCatalogProvidersItem {
    pub id: String,
    pub label: String,
    pub configured: bool,
    pub subscription: bool,
    pub api_key_login: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub api_key_name: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub status: Option<SetupCatalogProvidersItemStatus>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub oauth_label: Option<String>,
    pub methods: SetupCatalogProvidersItemMethods,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupCatalogCredentialsItem {
    pub id: String,
    pub label: String,
    pub r#type: SetupStartLoginMethod,
    pub subscription: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupCatalogDependenciesItem {
    pub id: String,
    pub label: String,
    pub description: String,
    pub enabled: bool,
    pub available: bool,
    pub installable: bool,
    pub needs_setup: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub version: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupStatusDependency {
    pub id: String,
    pub label: String,
    pub description: String,
    pub enabled: bool,
    pub available: bool,
    pub installable: bool,
    pub needs_setup: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub version: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub purpose: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub timing: Option<DependencyTiming>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub source: Option<DependencySource>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub installing: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupJobLinksItem {
    pub label: String,
    pub url: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub auto_open: Option<literal::True>,
}

pub type SetupPromptSelectChoices = Vec<SetupPromptSelectChoicesItem>;

strings!(SetupStartLoginMethod { Oauth="oauth",ApiKey="api_key" });

pub type SetupStartDependenciesChoices = Vec<SetupStartDependenciesChoicesItem>;

strings!(SubscriptionUsageErrorCode { NoCredentials="NO_CREDENTIALS",CompanionUnavailable="COMPANION_UNAVAILABLE",FetchFailed="FETCH_FAILED",HttpError="HTTP_ERROR" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkParamsFromEntry {
    pub kind: literal::Entry,
    pub entry_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkParamsFromPosition {
    pub kind: literal::Position,
    pub position: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum QueueUpdateParamsEditsItem {
    Remove(Box<QueueUpdateParamsEditsItemRemove>),
    Replace(Box<QueueUpdateParamsEditsItemReplace>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLogsResultEntriesItem {
    pub timestamp: u64,
    pub level: UiStatusSeverity,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSettingsItemFieldsItem {
    pub id: String,
    pub label: String,
    pub description: String,
    pub r#type: ExtensionSettingsItemFieldsItemType,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sensitive: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub values: Option<ExtensionSettingsItemFieldsItemValues>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupCatalogProvidersItemStatus {
    pub r#type: SetupStartLoginMethod,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub source: Option<String>,
}

pub type SetupCatalogProvidersItemMethods = Vec<SetupStartLoginMethod>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupPromptSelectChoicesItem {
    pub id: String,
    pub label: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetupStartDependenciesChoicesItem {
    pub id: String,
    pub action: SetupStartDependenciesChoicesItemAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueUpdateParamsEditsItemRemove {
    pub op: literal::Remove,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueUpdateParamsEditsItemReplace {
    pub op: literal::Replace,
    pub id: String,
    pub prompt: Prompt,
}

strings!(ExtensionSettingsItemFieldsItemType { Boolean="boolean",String="string",Number="number",Json="json" });

pub type ExtensionSettingsItemFieldsItemValues = Vec<serde_json::Value>;

strings!(SetupStartDependenciesChoicesItemAction { Install="install",Enable="enable",Disable="disable",Skip="skip" });

pub trait OperationSpec {
    const OP: Operation;
    type Params: serde::de::DeserializeOwned + Serialize;
    type Result: serde::de::DeserializeOwned + Serialize;
}
pub type OperationParams<O> = <O as OperationSpec>::Params;
pub type OperationResult<O> = <O as OperationSpec>::Result;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OperationResponse<R> {
    Accepted {
        v: literal::One,
        re: String,
        outcome: literal::Accepted,
        result: R,
    },
    Rejected(RejectedResponse),
}
macro_rules! operation {
    ($op:ident,$params:ty,$result:ty) => {
        impl OperationSpec for literal::$op {
            const OP: Operation = Operation::$op;
            type Params = $params;
            type Result = $result;
        }
    };
}
operation!(Hello, HelloParams, HelloResult);
operation!(HostStatus, EmptyObject, HostStatusResult);
operation!(RemoteStatus, RemoteStatusParams, RemoteStatusResult);
operation!(
    RemoteConfigure,
    RemoteConfigureParams,
    RemoteConfigureResult
);
operation!(SessionsList, SessionsListParams, SessionsListResult);
operation!(SessionsCreate, SessionsCreateParams, SessionsCreateResult);
operation!(Attach, AttachParams, AttachResult);
operation!(Detach, DetachParams, DetachResult);
operation!(Close, CloseParams, CloseResult);
operation!(Prompt, PromptParams, PromptResult);
operation!(Steer, SteerParams, SteerResult);
operation!(FollowUp, FollowUpParams, FollowUpResult);
operation!(Cancel, CancelParams, CancelResult);
operation!(SetModel, SetModelParams, SetModelResult);
operation!(SetThinking, SetThinkingParams, SetThinkingResult);
operation!(Compact, CompactParams, CompactResult);
operation!(Fork, ForkParams, ForkResult);
operation!(CommandInvoke, CommandInvokeParams, CommandInvokeResult);
operation!(
    InteractionAnswer,
    InteractionAnswerParams,
    InteractionAnswerResult
);
operation!(SessionRename, SessionRenameParams, SessionRenameResult);
operation!(UiAction, UiActionParams, UiActionResult);
operation!(SessionRemote, SessionRemoteParams, SessionRemoteResult);
operation!(SessionTree, SessionTreeParams, SessionTreeResult);
operation!(
    SessionBranchSelect,
    SessionBranchSelectParams,
    SessionBranchSelectResult
);
operation!(
    SessionEntryLabel,
    SessionEntryLabelParams,
    SessionEntryLabelResult
);
operation!(SessionClone, SessionCloneParams, SessionCloneResult);
operation!(SessionImport, SessionImportParams, SessionImportResult);
operation!(SessionExport, SessionExportParams, SessionExportResult);
operation!(SessionDelete, SessionDeleteParams, SessionDeleteResult);
operation!(SessionHistory, SessionHistoryParams, SessionHistoryResult);
operation!(QueueUpdate, QueueUpdateParams, QueueUpdateResult);
operation!(QueueClear, QueueClearParams, QueueClearResult);
operation!(ShellExecute, ShellExecuteParams, ShellExecuteResult);
operation!(ConfigGet, ConfigGetParams, ConfigGetResult);
operation!(ConfigSet, ConfigSetParams, ConfigSetResult);
operation!(SessionReload, SessionReloadParams, SessionReloadResult);
operation!(
    HostSetupCatalog,
    HostSetupCatalogParams,
    HostSetupCatalogResult
);
operation!(
    HostSetupStatus,
    HostSetupStatusParams,
    HostSetupStatusResult
);
operation!(HostSetupStart, HostSetupStartParams, HostSetupStartResult);
operation!(HostSetupRead, HostSetupReadParams, HostSetupReadResult);
operation!(
    HostSetupAnswer,
    HostSetupAnswerParams,
    HostSetupAnswerResult
);
operation!(
    HostSetupCancel,
    HostSetupCancelParams,
    HostSetupCancelResult
);
operation!(
    HostOpenInteraction,
    HostOpenInteractionParams,
    HostOpenInteractionResult
);
operation!(
    HostSetupOpenLink,
    HostSetupOpenLinkParams,
    HostSetupOpenLinkResult
);
operation!(
    HostSubscriptions,
    HostSubscriptionsParams,
    HostSubscriptionsResult
);
operation!(ProcessesList, ProcessesListParams, ProcessesListResult);
operation!(ProcessesRead, ProcessesReadParams, ProcessesReadResult);
operation!(ProcessesWrite, ProcessesWriteParams, ProcessesWriteResult);
operation!(ProcessesStop, ProcessesStopParams, ProcessesStopResult);
operation!(HostStop, HostStopParams, HostStopResult);
operation!(ExecutionsList, ExecutionsListParams, ExecutionsListResult);
operation!(ExecutionsRead, ExecutionsReadParams, ExecutionsReadResult);
operation!(
    ExecutionsSteer,
    ExecutionsSteerParams,
    ExecutionsSteerResult
);
operation!(
    ExecutionsCancel,
    ExecutionsCancelParams,
    ExecutionsCancelResult
);
operation!(HostRestart, HostRestartParams, HostRestartResult);
operation!(HostLogs, HostLogsParams, HostLogsResult);
operation!(
    HostVoiceModels,
    HostVoiceModelsParams,
    HostVoiceModelsResult
);
operation!(
    HostVoiceConnect,
    HostVoiceConnectParams,
    HostVoiceConnectResult
);
operation!(HostVoiceRoute, HostVoiceRouteParams, HostVoiceRouteResult);
pub type RejectedResponse = ResponseRejected;

pub type HostStatusParams = EmptyObject;
pub type ResponseFor<O> = OperationResponse<OperationResult<O>>;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostRequest<O, P> {
    pub v: literal::One,
    pub id: String,
    pub op: O,
    pub params: P,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopedRequest<O, P> {
    pub v: literal::One,
    pub id: String,
    pub op: O,
    pub session: String,
    pub params: P,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EitherRequest<O, P> {
    pub v: literal::One,
    pub id: String,
    pub op: O,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub params: P,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopedCommand<O, P> {
    pub op: O,
    pub params: P,
}
