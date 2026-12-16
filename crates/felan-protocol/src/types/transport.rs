use super::*;

pub type ErrorCode = String;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapHello {
    pub v: u64,
    pub id: String,
    pub op: literal::Hello,
    pub params: BootstrapHelloParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ClientEnvelope {
    Hello(Box<ClientEnvelopeHello>),
    HostStatus(Box<ClientEnvelopeHostStatus>),
    RemoteStatus(Box<ClientEnvelopeRemoteStatus>),
    RemoteConfigure(Box<ClientEnvelopeRemoteConfigure>),
    SessionsList(Box<ClientEnvelopeSessionsList>),
    SessionsCreate(Box<ClientEnvelopeSessionsCreate>),
    Attach(Box<ClientEnvelopeAttach>),
    Detach(Box<ClientEnvelopeDetach>),
    Close(Box<ClientEnvelopeClose>),
    Prompt(Box<ClientEnvelopePrompt>),
    Steer(Box<ClientEnvelopeSteer>),
    FollowUp(Box<ClientEnvelopeFollowUp>),
    Cancel(Box<ClientEnvelopeCancel>),
    SetModel(Box<ClientEnvelopeSetModel>),
    SetThinking(Box<ClientEnvelopeSetThinking>),
    Compact(Box<ClientEnvelopeCompact>),
    Fork(Box<ClientEnvelopeFork>),
    CommandInvoke(Box<ClientEnvelopeCommandInvoke>),
    InteractionAnswer(Box<ClientEnvelopeInteractionAnswer>),
    UiAction(Box<ClientEnvelopeUiAction>),
    SessionRemote(Box<ClientEnvelopeSessionRemote>),
    SessionRename(Box<ClientEnvelopeSessionRename>),
    SessionTree(Box<ClientEnvelopeSessionTree>),
    SessionBranchSelect(Box<ClientEnvelopeSessionBranchSelect>),
    SessionEntryLabel(Box<ClientEnvelopeSessionEntryLabel>),
    SessionClone(Box<ClientEnvelopeSessionClone>),
    SessionImport(Box<ClientEnvelopeSessionImport>),
    SessionExport(Box<ClientEnvelopeSessionExport>),
    SessionDelete(Box<ClientEnvelopeSessionDelete>),
    SessionHistory(Box<ClientEnvelopeSessionHistory>),
    QueueUpdate(Box<ClientEnvelopeQueueUpdate>),
    QueueClear(Box<ClientEnvelopeQueueClear>),
    ShellExecute(Box<ClientEnvelopeShellExecute>),
    ConfigGet(Box<ClientEnvelopeConfigGet>),
    ConfigSet(Box<ClientEnvelopeConfigSet>),
    HostSetupCatalog(Box<ClientEnvelopeHostSetupCatalog>),
    HostSetupStatus(Box<ClientEnvelopeHostSetupStatus>),
    HostSetupStart(Box<ClientEnvelopeHostSetupStart>),
    HostSetupRead(Box<ClientEnvelopeHostSetupRead>),
    HostSetupAnswer(Box<ClientEnvelopeHostSetupAnswer>),
    HostSetupCancel(Box<ClientEnvelopeHostSetupCancel>),
    HostSetupOpenLink(Box<ClientEnvelopeHostSetupOpenLink>),
    HostOpenInteraction(Box<ClientEnvelopeHostOpenInteraction>),
    HostSubscriptions(Box<ClientEnvelopeHostSubscriptions>),
    HostVoiceModels(Box<ClientEnvelopeHostVoiceModels>),
    HostVoiceConnect(Box<ClientEnvelopeHostVoiceConnect>),
    HostVoiceRoute(Box<ClientEnvelopeHostVoiceRoute>),
    SessionReload(Box<ClientEnvelopeSessionReload>),
    ProcessesList(Box<ClientEnvelopeProcessesList>),
    ProcessesRead(Box<ClientEnvelopeProcessesRead>),
    ProcessesWrite(Box<ClientEnvelopeProcessesWrite>),
    ProcessesStop(Box<ClientEnvelopeProcessesStop>),
    ExecutionsList(Box<ClientEnvelopeExecutionsList>),
    ExecutionsRead(Box<ClientEnvelopeExecutionsRead>),
    ExecutionsSteer(Box<ClientEnvelopeExecutionsSteer>),
    ExecutionsCancel(Box<ClientEnvelopeExecutionsCancel>),
    HostStop(Box<ClientEnvelopeHostStop>),
    HostRestart(Box<ClientEnvelopeHostRestart>),
    HostLogs(Box<ClientEnvelopeHostLogs>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ControlRequest {
    HostStatus(Box<ControlRequestHostStatus>),
    Variant2(Box<ControlRequestVariant2>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlResponse {
    pub control: literal::One,
    pub re: String,
    pub daemon_version: String,
    pub supported_protocol: u64,
    pub identity: DaemonIdentity,
    pub state: ControlResponseState,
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
    pub outcome: ControlResponseOutcome,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub error: Option<ProtocolError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionNotification {
    pub v: literal::One,
    pub interaction: Interaction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Response {
    Accepted(Box<ResponseAccepted>),
    Rejected(Box<ResponseRejected>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ServerEnvelope {
    Response(Box<Response>),
    SessionEvent(Box<SessionEvent>),
    TextStreamEvent(Box<TextStreamEvent>),
    InteractionNotification(Box<InteractionNotification>),
    PresentationEvent(Box<PresentationEvent>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredRequestRecord {
    pub schema_version: literal::One,
    pub id: String,
    pub owner: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session: Option<String>,
    pub admitted_at: u64,
    pub retain_until: u64,
    pub payload: String,
    pub state: StoredRequestRecordState,
}

strings!(KnownErrorCode { InvalidRequest="invalid_request",UnsupportedOperation="unsupported_operation",ProtocolMismatch="protocol_mismatch",Unavailable="unavailable",AuthenticationRequired="authentication_required",Busy="busy",RequestConflict="request_conflict",StaleRequest="stale_request",Expired="expired",NotFound="not_found",Forbidden="forbidden",AlreadyResolved="already_resolved",StorageFailure="storage_failure",OwnershipLost="ownership_lost",ResyncRequired="resync_required",Indeterminate="indeterminate",RequestCapacity="request_capacity",TargetMismatch="target_mismatch" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapHelloParams {
    pub protocol: u64,
    pub client_version: String,
}

pub type ClientEnvelopeHello = HostRequest<literal::Hello, HelloParams>;

pub type ClientEnvelopeHostStatus = HostRequest<literal::HostStatus, HostStatusParams>;

pub type ClientEnvelopeRemoteStatus = HostRequest<literal::RemoteStatus, HostStatusParams>;

pub type ClientEnvelopeRemoteConfigure =
    HostRequest<literal::RemoteConfigure, RemoteConfigureParams>;

pub type ClientEnvelopeSessionsList = HostRequest<literal::SessionsList, SessionsListParams>;

pub type ClientEnvelopeSessionsCreate = HostRequest<literal::SessionsCreate, SessionsCreateParams>;

pub type ClientEnvelopeAttach = ScopedRequest<literal::Attach, AttachParams>;

pub type ClientEnvelopeDetach = ScopedRequest<literal::Detach, DetachParams>;

pub type ClientEnvelopeClose = ScopedRequest<literal::Close, HostStatusParams>;

pub type ClientEnvelopePrompt = ScopedRequest<literal::Prompt, Prompt>;

pub type ClientEnvelopeSteer = ScopedRequest<literal::Steer, Prompt>;

pub type ClientEnvelopeFollowUp = ScopedRequest<literal::FollowUp, Prompt>;

pub type ClientEnvelopeCancel = ScopedRequest<literal::Cancel, CancelParams>;

pub type ClientEnvelopeSetModel = ScopedRequest<literal::SetModel, Model>;

pub type ClientEnvelopeSetThinking = ScopedRequest<literal::SetThinking, SetThinkingParams>;

pub type ClientEnvelopeCompact = ScopedRequest<literal::Compact, CompactParams>;

pub type ClientEnvelopeFork = ScopedRequest<literal::Fork, ForkParams>;

pub type ClientEnvelopeCommandInvoke = ScopedRequest<literal::CommandInvoke, CommandInvokeParams>;

pub type ClientEnvelopeInteractionAnswer =
    EitherRequest<literal::InteractionAnswer, InteractionAnswerParams>;

pub type ClientEnvelopeUiAction = ScopedRequest<literal::UiAction, UiActionRequest>;

pub type ClientEnvelopeSessionRemote = ScopedRequest<literal::SessionRemote, SessionRemoteParams>;

pub type ClientEnvelopeSessionRename = ScopedRequest<literal::SessionRename, SessionRenameParams>;

pub type ClientEnvelopeSessionTree = ScopedRequest<literal::SessionTree, PageRequest>;

pub type ClientEnvelopeSessionBranchSelect =
    ScopedRequest<literal::SessionBranchSelect, SessionBranchSelectParams>;

pub type ClientEnvelopeSessionEntryLabel =
    ScopedRequest<literal::SessionEntryLabel, SessionEntryLabelParams>;

pub type ClientEnvelopeSessionClone = ScopedRequest<literal::SessionClone, HostStatusParams>;

pub type ClientEnvelopeSessionImport = HostRequest<literal::SessionImport, SessionImportParams>;

pub type ClientEnvelopeSessionExport = ScopedRequest<literal::SessionExport, SessionExportParams>;

pub type ClientEnvelopeSessionDelete = ScopedRequest<literal::SessionDelete, HostStatusParams>;

pub type ClientEnvelopeSessionHistory =
    ScopedRequest<literal::SessionHistory, SessionHistoryParams>;

pub type ClientEnvelopeQueueUpdate = ScopedRequest<literal::QueueUpdate, QueueUpdateParams>;

pub type ClientEnvelopeQueueClear = ScopedRequest<literal::QueueClear, HostStatusParams>;

pub type ClientEnvelopeShellExecute = ScopedRequest<literal::ShellExecute, ShellExecuteParams>;

pub type ClientEnvelopeConfigGet = EitherRequest<literal::ConfigGet, ConfigGetParams>;

pub type ClientEnvelopeConfigSet = EitherRequest<literal::ConfigSet, ConfigSetParams>;

pub type ClientEnvelopeHostSetupCatalog = HostRequest<literal::HostSetupCatalog, HostStatusParams>;

pub type ClientEnvelopeHostSetupStatus = HostRequest<literal::HostSetupStatus, HostStatusParams>;

pub type ClientEnvelopeHostSetupStart = HostRequest<literal::HostSetupStart, SetupStart>;

pub type ClientEnvelopeHostSetupRead = HostRequest<literal::HostSetupRead, HostSetupReadParams>;

pub type ClientEnvelopeHostSetupAnswer =
    HostRequest<literal::HostSetupAnswer, HostSetupAnswerParams>;

pub type ClientEnvelopeHostSetupCancel = HostRequest<literal::HostSetupCancel, HostSetupReadParams>;

pub type ClientEnvelopeHostSetupOpenLink =
    HostRequest<literal::HostSetupOpenLink, HostSetupOpenLinkParams>;

pub type ClientEnvelopeHostOpenInteraction =
    HostRequest<literal::HostOpenInteraction, HostOpenInteractionParams>;

pub type ClientEnvelopeHostSubscriptions =
    HostRequest<literal::HostSubscriptions, HostStatusParams>;

pub type ClientEnvelopeHostVoiceModels =
    HostRequest<literal::HostVoiceModels, HostVoiceModelsParams>;
pub type ClientEnvelopeHostVoiceConnect =
    HostRequest<literal::HostVoiceConnect, HostVoiceConnectParams>;
pub type ClientEnvelopeHostVoiceRoute = HostRequest<literal::HostVoiceRoute, HostVoiceRouteParams>;

pub type ClientEnvelopeSessionReload = ScopedRequest<literal::SessionReload, HostStatusParams>;

pub type ClientEnvelopeProcessesList = ScopedRequest<literal::ProcessesList, ProcessesListParams>;

pub type ClientEnvelopeProcessesRead = ScopedRequest<literal::ProcessesRead, ProcessesReadParams>;

pub type ClientEnvelopeProcessesWrite =
    ScopedRequest<literal::ProcessesWrite, ProcessesWriteParams>;

pub type ClientEnvelopeProcessesStop = ScopedRequest<literal::ProcessesStop, ProcessesStopParams>;

pub type ClientEnvelopeExecutionsList =
    ScopedRequest<literal::ExecutionsList, ExecutionsListParams>;

pub type ClientEnvelopeExecutionsRead =
    ScopedRequest<literal::ExecutionsRead, ExecutionsReadParams>;

pub type ClientEnvelopeExecutionsSteer =
    ScopedRequest<literal::ExecutionsSteer, ExecutionsSteerParams>;

pub type ClientEnvelopeExecutionsCancel =
    ScopedRequest<literal::ExecutionsCancel, ExecutionsCancelParams>;

pub type ClientEnvelopeHostStop = HostRequest<literal::HostStop, HostStopParams>;

pub type ClientEnvelopeHostRestart = HostRequest<literal::HostRestart, HostStopParams>;

pub type ClientEnvelopeHostLogs = HostRequest<literal::HostLogs, PageRequest>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlRequestHostStatus {
    pub control: literal::One,
    pub id: String,
    pub op: literal::HostStatus,
    pub params: ControlRequestHostStatusParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlRequestVariant2 {
    pub control: literal::One,
    pub id: String,
    pub op: ControlRequestVariant2Op,
    pub params: ControlRequestVariant2Params,
}

strings!(ControlResponseState { Starting="starting",Ready="ready",Draining="draining",Stopped="stopped",Blocked="blocked" });

pub type ControlResponseStopModes = Vec<HostMode>;

strings!(ControlResponseOutcome { Mismatch="mismatch",Accepted="accepted",Rejected="rejected" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseAccepted {
    pub v: literal::One,
    pub re: String,
    pub outcome: literal::Accepted,
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseRejected {
    pub v: literal::One,
    pub re: String,
    pub outcome: ResponseRejectedOutcome,
    pub error: ProtocolError,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StoredRequestRecordState {
    Intent(Box<StoredRequestRecordStateIntent>),
    Dispatched(Box<StoredRequestRecordStateDispatched>),
    Terminal(Box<StoredRequestRecordStateTerminal>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlRequestHostStatusParams {
    pub expected: DaemonIdentity,
}

strings!(ControlRequestVariant2Op { HostStop="host.stop",HostRestart="host.restart" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlRequestVariant2Params {
    pub expected: DaemonIdentity,
    pub mode: HostMode,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub step_timeout_ms: Option<u64>,
}

strings!(ResponseRejectedOutcome { Rejected="rejected",Indeterminate="indeterminate" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredRequestRecordStateIntent {
    pub phase: literal::Intent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredRequestRecordStateDispatched {
    pub phase: literal::Dispatched,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredRequestRecordStateTerminal {
    pub phase: literal::Terminal,
    pub response: Response,
}
