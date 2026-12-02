use super::*;

pub type HostTokenRequest = HostPairingStartRequest;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCapabilities {
    pub operations: HostCapabilitiesOperations,
    pub interaction_kinds: HostCapabilitiesInteractionKinds,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub features: Option<HostCapabilitiesFeatures>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPairingError {
    pub code: HostPairingErrorCode,
    pub message: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub supported: Option<HostPairingErrorSupported>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPairingPollRequest {
    pub device_code: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPairingPollResponse {
    pub credential: String,
    pub host: HostPairingPollResponseHost,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPairingStartRequest {
    pub install_id: String,
    pub name: String,
    pub daemon_version: String,
    pub protocol: literal::One,
    pub row_schema_version: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPairingStartResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub interval: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostProject {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRegistration {
    pub name: String,
    pub daemon_version: String,
    pub row_schema_version: u64,
    pub capabilities: HostCapabilities,
    pub projects: HostRegistrationProjects,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTokenClaims {
    pub iss: String,
    pub aud: literal::Authenticated,
    pub role: literal::Authenticated,
    pub sub: String,
    pub iat: u64,
    pub exp: u64,
    pub felan: HostTokenClaimsFelan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTokenError {
    pub code: String,
    pub message: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub supported: Option<HostPairingErrorSupported>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTokenResponse {
    pub token: String,
    pub expires_at: u64,
    pub refresh_at: u64,
    pub host: HostTokenResponseHost,
    pub supabase: HostTokenResponseSupabase,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedEvent {
    pub schema_version: literal::One,
    pub session: String,
    pub seq: u64,
    pub rev: u64,
    pub change: KnownSessionChange,
    pub occurred_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedProcess {
    pub id: String,
    pub command: String,
    pub kind: ProcessKind,
    pub state: ProcessState,
    pub started_at: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub exit_code: Option<serde_json::Number>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedSession {
    pub schema_version: literal::One,
    pub session: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent: Option<String>,
    pub directory: String,
    pub shared: bool,
    pub title: String,
    pub state: ChildState,
    pub run_state: PublishedSessionRunState,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_activity: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub skills: Option<PublishedSessionSkills>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub processes: Option<PublishedSessionProcesses>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub tasks: Option<PublishedSessionTasks>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedSkill {
    pub name: String,
    pub description: String,
    pub path: String,
    pub scope: PublishedSkillScope,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedTaskDetail {
    pub id: String,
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
    pub acceptance_criteria: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub notes: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub result: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedTaskDetails {
    pub session: String,
    pub tasks: PublishedTaskDetailsTasks,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedTask {
    pub id: String,
    pub title: String,
    pub status: PublishedTaskStatus,
    pub blocked_by: PublishedTaskBlockedBy,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub priority: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub owner_session_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub created_at: Option<u64>,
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
    pub claimed_at: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub completed_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RealtimeNotification {
    Variant1(Box<RealtimeNotificationVariant1>),
    Variant2(Box<RealtimeNotificationVariant2>),
    Variant3(Box<RealtimeNotificationVariant3>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RemoteCommandOutcome {
    Response(Box<Response>),
    Expired(Box<RemoteCommandOutcomeExpired>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandRow {
    pub id: String,
    pub host: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub requester: Option<String>,
    pub command: RemoteCommand,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub channel: Option<RemoteCommandRowChannel>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub automation: Option<RemoteCommandRowAutomation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RemoteCommand {
    SessionsCreate(Box<RemoteCommandSessionsCreate>),
    Prompt(Box<RemoteCommandPrompt>),
    Steer(Box<RemoteCommandSteer>),
    FollowUp(Box<RemoteCommandFollowUp>),
    CommandInvoke(Box<RemoteCommandCommandInvoke>),
    Cancel(Box<RemoteCommandCancel>),
    InteractionAnswer(Box<RemoteCommandInteractionAnswer>),
    SetModel(Box<RemoteCommandSetModel>),
    SetThinking(Box<RemoteCommandSetThinking>),
    Compact(Box<RemoteCommandCompact>),
}

strings!(RemoteOperation { SessionsCreate="sessions.create",Prompt="prompt",Steer="steer",FollowUp="follow_up",CommandInvoke="command.invoke",Cancel="cancel",InteractionAnswer="interaction.answer",SetModel="set_model",SetThinking="set_thinking",Compact="compact" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatus {
    pub configured: bool,
    pub share: RemoteStatusShare,
    pub state: RemoteStatusState,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<RemoteStatusReason>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub message: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub pairing: Option<RemoteStatusPairing>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub host: Option<RemoteStatusHost>,
    pub api_url: String,
    pub projects: RemoteStatusProjects,
    pub pending: u64,
    pub sessions: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub supported: Option<HostPairingErrorSupported>,
}

pub type HostCapabilitiesOperations = Vec<RemoteOperation>;

pub type HostCapabilitiesInteractionKinds = Vec<InteractionKind>;

pub type HostCapabilitiesFeatures = Vec<String>;

strings!(HostPairingErrorCode { AuthorizationPending="authorization_pending",SlowDown="slow_down",AccessDenied="access_denied",ExpiredToken="expired_token",UnsupportedSchema="unsupported_schema",RateLimited="rate_limited" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPairingErrorSupported {
    pub protocol: HostPairingErrorSupportedProtocol,
    pub row_schema_version: HostPairingErrorSupportedProtocol,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPairingPollResponseHost {
    pub id: String,
    pub team_id: String,
    pub user_id: String,
}

pub type HostRegistrationProjects = Vec<HostProject>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTokenClaimsFelan {
    pub kind: literal::Host,
    #[serde(rename = "host_id")]
    pub host_id: String,
    #[serde(rename = "team_id")]
    pub team_id: String,
    #[serde(
        rename = "user_id",
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub user_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTokenResponseHost {
    pub id: String,
    pub team_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub user_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTokenResponseSupabase {
    pub url: String,
    pub publishable_key: String,
}

strings!(PublishedSessionRunState { Idle="idle",Running="running",Waiting="waiting",Cancelling="cancelling",Interrupted="interrupted" });

pub type PublishedSessionSkills = Vec<PublishedSkill>;

pub type PublishedSessionProcesses = Vec<PublishedProcess>;

pub type PublishedSessionTasks = Vec<PublishedTask>;

strings!(PublishedSkillScope { Project="project",User="user",Temporary="temporary" });

pub type PublishedTaskDetailsTasks = Vec<PublishedTaskDetail>;

strings!(PublishedTaskStatus { Pending="pending",InProgress="in_progress",Blocked="blocked",Completed="completed",Cancelled="cancelled" });

pub type PublishedTaskBlockedBy = Vec<String>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeNotificationVariant1 {
    pub event: literal::Command,
    pub payload: RealtimeNotificationVariant1Payload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeNotificationVariant2 {
    pub event: literal::Events,
    pub payload: RealtimeNotificationVariant2Payload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeNotificationVariant3 {
    pub event: literal::Outcome,
    pub payload: RealtimeNotificationVariant3Payload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandOutcomeExpired {
    pub v: literal::One,
    pub re: String,
    pub outcome: literal::Expired,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandRowChannel {
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandRowAutomation {
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandSessionsCreate {
    pub op: literal::SessionsCreate,
    pub params: RemoteCommandSessionsCreateParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandPrompt {
    pub op: literal::Prompt,
    pub session: String,
    pub params: Prompt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandSteer {
    pub op: literal::Steer,
    pub session: String,
    pub params: Prompt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandFollowUp {
    pub op: literal::FollowUp,
    pub session: String,
    pub params: Prompt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandCommandInvoke {
    pub op: literal::CommandInvoke,
    pub session: String,
    pub params: CommandInvokeParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandCancel {
    pub op: literal::Cancel,
    pub session: String,
    pub params: CancelParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandInteractionAnswer {
    pub op: literal::InteractionAnswer,
    pub session: String,
    pub params: InteractionAnswerParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandSetModel {
    pub op: literal::SetModel,
    pub session: String,
    pub params: Model,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandSetThinking {
    pub op: literal::SetThinking,
    pub session: String,
    pub params: SetThinkingParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandCompact {
    pub op: literal::Compact,
    pub session: String,
    pub params: RemoteCommandCompactParams,
}

strings!(RemoteStatusShare { All="all",OnRequest="on-request" });

strings!(RemoteStatusState { Off="off",Connecting="connecting",Connected="connected",Offline="offline",Stopped="stopped" });

strings!(RemoteStatusReason { InvalidPat="invalid_pat",NotAMember="not_a_member",HostRevoked="host_revoked",UnsupportedSchema="unsupported_schema",RateLimited="rate_limited",Unavailable="unavailable",PairingDenied="pairing_denied",PairingExpired="pairing_expired" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatusPairing {
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatusHost {
    pub id: String,
}

pub type RemoteStatusProjects = Vec<HostProject>;

pub type HostPairingErrorSupportedProtocol = Vec<u64>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeNotificationVariant1Payload {
    pub id: String,
    pub op: RemoteOperation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeNotificationVariant2Payload {
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeNotificationVariant3Payload {
    pub id: String,
    pub state: RealtimeNotificationVariant3PayloadState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandSessionsCreateParams {
    pub project: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub prompt: Option<Prompt>,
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
    pub instructions: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandCompactParams {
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
    pub method: Option<literal::Summary>,
}

strings!(RealtimeNotificationVariant3PayloadState { Completed="completed",Expired="expired" });
