use super::*;

pub type UiFallback = String;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InteractionAnswer {
    Select(Box<InteractionAnswerSelect>),
    Confirm(Box<InteractionAnswerConfirm>),
    Input(Box<InteractionAnswerInput>),
    Editor(Box<InteractionAnswerEditor>),
    ToolApproval(Box<InteractionAnswerToolApproval>),
    Dependency(Box<InteractionAnswerDependency>),
    Form(Box<UiFormAnswer>),
}

strings!(InteractionAuthority { Owner="owner",LocalConsole="local-console" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionCancellation {
    pub cancelled: literal::True,
    pub reason: InteractionCancellationReason,
}

strings!(InteractionKind { Select="select",Confirm="confirm",Input="input",Editor="editor",ToolApproval="tool_approval",Dependency="dependency",Form="form" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InteractionRequest {
    Select(Box<InteractionRequestSelect>),
    Confirm(Box<InteractionRequestConfirm>),
    Input(Box<InteractionRequestInput>),
    Editor(Box<InteractionRequestEditor>),
    ToolApproval(Box<InteractionRequestToolApproval>),
    Dependency(Box<InteractionRequestDependency>),
    Form(Box<UiFormRequest>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Interaction {
    Waiting(Box<InteractionWaiting>),
    Deferred(Box<InteractionDeferred>),
    Answered(Box<InteractionAnswered>),
    Cancelled(Box<InteractionCancelled>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiActionRequest {
    pub element_id: String,
    pub revision: u64,
    pub action_id: String,
    pub outcome: UiActionRequestOutcome,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub item_id: Option<String>,
    pub values: UiValues,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiAction {
    pub id: String,
    pub label: String,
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
    pub destructive: Option<bool>,
    pub target: UiActionTarget,
    pub outcome: UiActionRequestOutcome,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub input: Option<UiInput>,
}

strings!(UiCapability { UiStatus="ui.status",UiProgress="ui.progress",UiDocument="ui.document",UiView="ui.view",UiAction="ui.action",NativeEvents="native.events" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiDocument {
    pub id: String,
    pub revision: u64,
    pub fallback: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub hint: Option<UiHint>,
    pub kind: literal::Document,
    pub title: String,
    pub markdown: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<UiValues>,
    pub actions: UiDocumentActions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UiField {
    String(Box<UiFieldString>),
    Boolean(Box<UiFieldBoolean>),
    Number(Box<UiFieldNumber>),
    Enum(Box<UiFieldEnum>),
    MultiSelect(Box<UiFieldMultiSelect>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiFormAnswer {
    pub kind: literal::Form,
    pub action_id: String,
    pub outcome: UiActionRequestOutcome,
    pub values: UiValues,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiFormRequest {
    pub kind: literal::Form,
    pub form: UiForm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiForm {
    pub title: String,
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
    pub markdown: Option<String>,
    pub fallback: String,
    pub input: UiInput,
    pub actions: UiFormActions,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub hint: Option<UiHint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiHint {
    pub id: String,
    pub version: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiInput {
    pub fields: UiInputFields,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub defaults: Option<UiValues>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UiPresentation {
    Document(Box<UiDocument>),
    View(Box<UiView>),
    Progress(Box<UiProgress>),
    Status(Box<UiStatus>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiProgress {
    pub id: String,
    pub revision: u64,
    pub fallback: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub hint: Option<UiHint>,
    pub kind: literal::Progress,
    pub label: String,
    pub state: UiProgressState,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub fraction: Option<f64>,
    pub actions: UiDocumentActions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiStatus {
    pub id: String,
    pub kind: literal::Status,
    pub key: String,
    pub value: UiStatusValue,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub severity: Option<UiStatusSeverity>,
    pub fallback: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub hint: Option<UiHint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UiStatusValue {
    Text(Box<UiStatusValueText>),
    Tokens(Box<UiStatusValueTokens>),
    Percent(Box<UiStatusValuePercent>),
    Money(Box<UiStatusValueMoney>),
    Duration(Box<UiStatusValueDuration>),
}

pub type UiValues = indexmap::IndexMap<String, UiValuesEntry>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiView {
    pub id: String,
    pub revision: u64,
    pub fallback: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub hint: Option<UiHint>,
    pub kind: literal::View,
    pub title: String,
    pub fields: UiViewFields,
    pub items: UiViewItems,
    pub actions: UiDocumentActions,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub query: Option<UiViewQuery>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub paging: Option<UiViewPaging>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserCancellation {
    pub cancelled: literal::True,
    pub reason: literal::User,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UiActionSource {
    Document(Box<UiDocument>),
    View(Box<UiView>),
    Progress(Box<UiProgress>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAnswerSelect {
    pub kind: literal::Select,
    pub choices: InteractionAnswerSelectChoices,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAnswerConfirm {
    pub kind: literal::Confirm,
    pub confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAnswerInput {
    pub kind: literal::Input,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAnswerEditor {
    pub kind: literal::Editor,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAnswerToolApproval {
    pub kind: literal::ToolApproval,
    pub option_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAnswerDependency {
    pub kind: literal::Dependency,
    pub approved: bool,
}

strings!(InteractionCancellationReason { User="user",Abort="abort",Timeout="timeout",Unsupported="unsupported",Drain="drain",Restart="restart" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionRequestSelect {
    pub kind: literal::Select,
    pub title: String,
    pub choices: InteractionRequestSelectChoices,
    pub multiple: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionRequestConfirm {
    pub kind: literal::Confirm,
    pub title: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionRequestInput {
    pub kind: literal::Input,
    pub title: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub placeholder: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub initial_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionRequestEditor {
    pub kind: literal::Editor,
    pub title: String,
    pub initial_value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionRequestToolApproval {
    pub kind: literal::ToolApproval,
    pub tool_call_id: String,
    pub tool_name: String,
    pub summary: String,
    pub options: InteractionRequestSelectChoices,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionRequestDependency {
    pub kind: literal::Dependency,
    pub dependency: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionWaiting {
    pub id: String,
    pub scope: InteractionWaitingScope,
    pub request: InteractionRequest,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub authority: Option<InteractionAuthority>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub deferrable: Option<bool>,
    pub created_at: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub expires_at: Option<u64>,
    pub state: literal::Waiting,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionDeferred {
    pub id: String,
    pub scope: InteractionWaitingScope,
    pub request: InteractionRequest,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub authority: Option<InteractionAuthority>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub deferrable: Option<bool>,
    pub created_at: u64,
    pub expires_at: u64,
    pub state: literal::Deferred,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionAnswered {
    pub id: String,
    pub scope: InteractionWaitingScope,
    pub request: InteractionRequest,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub authority: Option<InteractionAuthority>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub deferrable: Option<bool>,
    pub created_at: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub expires_at: Option<u64>,
    pub state: literal::Answered,
    pub responder: String,
    pub resolved_at: u64,
    pub result: InteractionAnswer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionCancelled {
    pub id: String,
    pub scope: InteractionWaitingScope,
    pub request: InteractionRequest,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub authority: Option<InteractionAuthority>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub deferrable: Option<bool>,
    pub created_at: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub expires_at: Option<u64>,
    pub state: InteractionCancelledState,
    pub resolved_at: u64,
    pub result: InteractionCancellation,
}

strings!(UiActionRequestOutcome { Submit="submit",Cancel="cancel" });

strings!(UiActionTarget { Element="element",Item="item" });

pub type UiDocumentActions = Vec<UiAction>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiFieldString {
    pub id: String,
    pub label: String,
    pub required: bool,
    pub kind: literal::String,
    pub max_length: serde_json::Number,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub placeholder: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub multiline: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiFieldBoolean {
    pub id: String,
    pub label: String,
    pub required: bool,
    pub kind: literal::Boolean,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiFieldNumber {
    pub id: String,
    pub label: String,
    pub required: bool,
    pub kind: literal::Number,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub minimum: Option<f64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub maximum: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiFieldEnum {
    pub id: String,
    pub label: String,
    pub required: bool,
    pub kind: literal::Enum,
    pub options: UiFieldEnumOptions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiFieldMultiSelect {
    pub id: String,
    pub label: String,
    pub required: bool,
    pub kind: literal::MultiSelect,
    pub options: UiFieldEnumOptions,
    pub max_selections: u64,
}

pub type UiFormActions = Vec<UiAction>;

pub type UiInputFields = Vec<UiField>;

strings!(UiProgressState { Running="running",Completed="completed",Failed="failed",Cancelled="cancelled" });

strings!(UiStatusSeverity { Info="info",Warning="warning",Error="error" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiStatusValueText {
    pub kind: literal::Text,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiStatusValueTokens {
    pub kind: literal::Tokens,
    pub value: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiStatusValuePercent {
    pub kind: literal::Percent,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiStatusValueMoney {
    pub kind: literal::Money,
    pub value: f64,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiStatusValueDuration {
    pub kind: literal::Duration,
    pub milliseconds: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UiValuesEntry {
    String(String),
    Number(f64),
    Boolean(bool),
    ConfigValuesScopedModels(Box<ConfigValuesScopedModels>),
}

pub type UiViewFields = Vec<UiViewFieldsItem>;

pub type UiViewItems = Vec<UiViewItemsItem>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiViewQuery {
    pub action_id: String,
    pub values: UiValues,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiViewPaging {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub previous_action_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub next_action_id: Option<String>,
}

pub type InteractionAnswerSelectChoices = Vec<String>;

pub type InteractionRequestSelectChoices = Vec<InteractionRequestSelectChoicesItem>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InteractionWaitingScope {
    Host(Box<InteractionWaitingScopeHost>),
    Session(Box<InteractionWaitingScopeSession>),
}

strings!(InteractionCancelledState { Cancelled="cancelled",Expired="expired" });

pub type UiFieldEnumOptions = Vec<UiFieldEnumOptionsItem>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiViewFieldsItem {
    pub id: String,
    pub label: String,
    pub value_kind: UiViewFieldsItemValueKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiViewItemsItem {
    pub id: String,
    pub values: UiViewItemsItemValues,
    pub fallback: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionRequestSelectChoicesItem {
    pub id: String,
    pub title: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionWaitingScopeHost {
    pub kind: literal::Host,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub recipient: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionWaitingScopeSession {
    pub kind: literal::Session,
    pub session: String,
    pub root: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiFieldEnumOptionsItem {
    pub id: String,
    pub label: String,
}

strings!(UiViewFieldsItemValueKind { Text="text",Number="number",Boolean="boolean",Date="date" });

pub type UiViewItemsItemValues = indexmap::IndexMap<String, UiViewItemsItemValuesEntry>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UiViewItemsItemValuesEntry {
    String(String),
    Number(f64),
    Boolean(bool),
}
