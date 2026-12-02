use crate::*;
use serde::de::DeserializeOwned;
fn typed<T: DeserializeOwned>(v: JsonValue) -> Result<T> {
    serde_json::from_value(v).map_err(|e| invalid(e.to_string()))
}
macro_rules! parser {
    ($name:ident,$ty:ident) => {
        pub fn $name(v: &JsonValue) -> Result<$ty> {
            typed(wire::$name(v)?)
        }
    };
}
parser!(parse_active_message_display, ActiveMessageDisplay);
parser!(parse_client_envelope, ClientEnvelope);
parser!(parse_control_request, ControlRequest);
parser!(parse_control_response, ControlResponse);
parser!(parse_host_pairing_error, HostPairingError);
parser!(parse_host_pairing_poll_request, HostPairingPollRequest);
parser!(parse_host_pairing_poll_response, HostPairingPollResponse);
parser!(parse_host_pairing_start_request, HostPairingStartRequest);
parser!(parse_host_pairing_start_response, HostPairingStartResponse);
parser!(parse_host_registration, HostRegistration);
parser!(parse_host_token_claims, HostTokenClaims);
parser!(parse_host_token_request, HostTokenRequest);
parser!(parse_host_token_response, HostTokenResponse);
parser!(parse_interaction, Interaction);
parser!(parse_message_display, MessageDisplay);
parser!(parse_presentation, Presentation);
parser!(parse_published_event, PublishedEvent);
parser!(parse_published_session, PublishedSession);
parser!(parse_published_task_details, PublishedTaskDetails);
parser!(parse_realtime_notification, RealtimeNotification);
parser!(parse_remote_command, RemoteCommand);
parser!(parse_remote_command_outcome, RemoteCommandOutcome);
parser!(parse_remote_configure_params, RemoteConfigureParams);
parser!(parse_remote_status, RemoteStatus);
parser!(parse_session_event, SessionEvent);
parser!(parse_session_snapshot, SessionSnapshot);
parser!(parse_stored_event_row, StoredEventRow);
parser!(parse_stored_request_record, StoredRequestRecord);
parser!(parse_ui_form, UiForm);
parser!(parse_ui_presentation, UiPresentation);
pub fn parse_server_envelope(v: &JsonValue, op: Option<Operation>) -> Result<ServerEnvelope> {
    typed(wire::parse_server_envelope(v, op.map(Operation::as_str))?)
}
pub fn parse_operation_result<O: OperationSpec>(v: &JsonValue) -> Result<OperationResult<O>> {
    typed(wire::parse_operation_result(O::OP.as_str(), v)?)
}
pub fn read_message_display(v: &JsonValue) -> Result<Option<MessageDisplay>> {
    wire::read_message_display(v)?.map(typed).transpose()
}
pub fn stop_reason_of(v: &JsonValue) -> Option<StopReason> {
    v.as_str().and_then(StopReason::from_wire)
}
pub fn validate_interaction_answer(
    interaction: &JsonValue,
    v: &JsonValue,
) -> Result<InteractionAnswer> {
    typed(wire::validate_interaction_answer(interaction, v)?)
}
pub fn validate_ui_form_answer(form: &JsonValue, v: &JsonValue) -> Result<UiFormAnswer> {
    typed(wire::validate_ui_form_answer(form, v)?)
}
pub fn validate_ui_action(source: &JsonValue, v: &JsonValue) -> Result<UiActionRequest> {
    typed(wire::validate_ui_action(source, v)?)
}
