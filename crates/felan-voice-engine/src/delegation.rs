use crate::protocol::{DELEGATION_TEXT_BYTES, identifier, js_trim, safe_line, utf8_prefix};
use felan_voice_protocol::{
    Cancellation, Clock, VoiceBroker, VoiceRole, VoiceRouteRequest, VoiceRouterItem,
    VoiceRouterOutput, VoiceSessionState, VoiceSessions, VoiceToolCall, VoiceTranscriptLine,
};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashSet, sync::Arc, time::Duration};

const TOO_LONG: &str = "That took too long, so I stopped.";
const ROUTER_FAILED: &str = "I couldn't do that: the session router failed.";
const STEP_LIMIT: &str = "I couldn't do that: the request needed too many steps.";
const TOOL_TOO_LARGE: &str =
    r#"{"error":"session tool output exceeded the limit; the action may have occurred"}"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exchange {
    pub user: String,
    pub assistant: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub text: String,
    pub deadline: Duration,
}

pub struct RouteContext {
    pub broker: Arc<dyn VoiceBroker>,
    pub provider: String,
    pub sessions: Arc<dyn VoiceSessions>,
    pub clock: Arc<dyn Clock>,
    pub cancel: Cancellation,
    pub memory: Vec<Exchange>,
    pub refresh:
        Arc<dyn Fn() -> BoxFuture<'static, (String, Vec<VoiceTranscriptLine>)> + Send + Sync>,
    pub effects: Arc<dyn Fn(DelegationEffect) + Send + Sync>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelegationEffect {
    Started { id: String, session: String },
    Action(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    pub started_work: bool,
}

pub async fn route_one(request: Request, options: RouteContext) -> Answer {
    let mut started_work = false;
    let text = if options.clock.now() >= request.deadline {
        TOO_LONG.to_owned()
    } else if options.cancel.is_cancelled() {
        ROUTER_FAILED.to_owned()
    } else {
        let cancel = Cancellation::new();
        let mut guard = CancelOnDrop(vec![cancel.clone()]);
        let (result, completed) = tokio::select! {
            biased;
            () = options.cancel.cancelled() => {
                (ROUTER_FAILED.to_owned(), false)
            }
            () = options.clock.sleep_until(request.deadline) => {
                (TOO_LONG.to_owned(), false)
            }
            result = route(&request, &options, cancel, &mut guard, &mut started_work) => (result, true),
        };
        if completed && !options.cancel.is_cancelled() {
            guard.0.clear();
        }
        result
    };
    Answer { text, started_work }
}

async fn route(
    request: &Request,
    options: &RouteContext,
    cancel: Cancellation,
    lifetime: &mut CancelOnDrop,
    started_work: &mut bool,
) -> String {
    let mut input = Vec::with_capacity(options.memory.len() * 2 + 1);
    for exchange in &options.memory {
        input.push(VoiceRouterItem::Message {
            role: VoiceRole::User,
            text: exchange.user.clone(),
        });
        input.push(VoiceRouterItem::Message {
            role: VoiceRole::Assistant,
            text: exchange.assistant.clone(),
        });
    }
    input.push(VoiceRouterItem::Message {
        role: VoiceRole::User,
        text: request.text.clone(),
    });
    let mut seen_calls = HashSet::new();
    for _ in 0..6 {
        let (instructions, _) = (options.refresh)().await;
        if cancel.is_cancelled() || options.cancel.is_cancelled() {
            return ROUTER_FAILED.to_owned();
        }
        let result = options
            .broker
            .route(
                VoiceRouteRequest {
                    provider: options.provider.clone(),
                    instructions,
                    tools: options.sessions.tools().to_vec(),
                    input: input.clone(),
                },
                cancel.clone(),
            )
            .await;
        let Ok(result) = result else {
            return ROUTER_FAILED.to_owned();
        };
        if cancel.is_cancelled() || options.cancel.is_cancelled() {
            return ROUTER_FAILED.to_owned();
        }
        let calls: Vec<_> = result
            .output
            .iter()
            .filter_map(|item| match item {
                VoiceRouterOutput::FunctionCall {
                    call_id,
                    name,
                    arguments,
                } => Some(VoiceToolCall {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    arguments: arguments.clone(),
                }),
                _ => None,
            })
            .collect();
        if calls.is_empty() {
            let text = result
                .output
                .iter()
                .filter_map(|item| match item {
                    VoiceRouterOutput::Message { text } => Some(js_trim(text)),
                    _ => None,
                })
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let text = js_trim(utf8_prefix(&text, DELEGATION_TEXT_BYTES)).to_owned();
            return if text.is_empty() {
                "I couldn't do that: the session router did not return an answer.".to_owned()
            } else {
                text
            };
        }
        if input.len() + 2 * calls.len() > 64 {
            return STEP_LIMIT.to_owned();
        }
        let previous_len = input.len();
        for call in calls {
            if !seen_calls.insert(call.call_id.clone()) {
                continue;
            }
            if cancel.is_cancelled() || options.cancel.is_cancelled() {
                return ROUTER_FAILED.to_owned();
            }
            let caption = Caption::new(&call, options.sessions.as_ref());
            let output = if options
                .sessions
                .tools()
                .iter()
                .any(|tool| tool.name == call.name)
            {
                execute_tool(options, call.clone(), lifetime).await
            } else {
                r#"{"error":"unknown session tool"}"#.to_owned()
            };
            if cancel.is_cancelled() || options.cancel.is_cancelled() {
                return ROUTER_FAILED.to_owned();
            }
            if matches!(
                call.name.as_str(),
                "send_message" | "create_session" | "answer_question"
            ) && let Some(result) = json_record(&output)
                && !result.contains_key("error")
                && let Some(session) = result.get("session_id").and_then(Value::as_str)
            {
                *started_work = true;
                (options.effects)(DelegationEffect::Started {
                    id: request.id.clone(),
                    session: session.to_owned(),
                });
            }
            (options.effects)(DelegationEffect::Action(caption.text(&output)));
            input.push(VoiceRouterItem::FunctionCall {
                call_id: call.call_id.clone(),
                name: call.name,
                arguments: call.arguments,
            });
            input.push(VoiceRouterItem::FunctionCallOutput {
                call_id: call.call_id,
                output,
            });
        }
        if input.len() == previous_len {
            return ROUTER_FAILED.to_owned();
        }
    }
    STEP_LIMIT.to_owned()
}

async fn execute_tool(
    options: &RouteContext,
    call: VoiceToolCall,
    lifetime: &mut CancelOnDrop,
) -> String {
    let (_, transcript) = (options.refresh)().await;
    if options.cancel.is_cancelled() {
        return ROUTER_FAILED.to_owned();
    }
    let cancel = Cancellation::new();
    lifetime.0.push(cancel.clone());
    let mut guard = CancelOnDrop(vec![cancel.clone()]);
    let deadline = options.clock.now().saturating_add(Duration::from_secs(30));
    let output = tokio::select! {
        biased;
        () = options.clock.sleep_until(deadline) => {
            cancel.cancel();
            r#"{"error":"timed out"}"#.to_owned()
        }
        output = options.sessions.execute(call, cancel.clone(), &transcript) => {
            if output.len() > 16_384 { TOOL_TOO_LARGE.to_owned() } else { output }
        }
    };
    guard.0.clear();
    output
}

struct CancelOnDrop(Vec<Cancellation>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        for cancel in &self.0 {
            cancel.cancel();
        }
    }
}

struct Caption {
    name: String,
    args: Option<serde_json::Map<String, Value>>,
    target: String,
    working: bool,
}
impl Caption {
    fn new(call: &VoiceToolCall, sessions: &dyn VoiceSessions) -> Self {
        let args = json_record(&call.arguments);
        let id = args
            .as_ref()
            .and_then(|args| args.get("session_id"))
            .and_then(identifier)
            .map(str::to_owned)
            .or_else(|| sessions.focus());
        let snapshot = sessions.snapshot();
        let summary = snapshot
            .iter()
            .find(|summary| Some(summary.session.as_str()) == id.as_deref());
        let target = summary
            .map(|summary| safe_line(&summary.title, 80))
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "the session".to_owned());
        Self {
            name: call.name.clone(),
            args,
            target,
            working: summary.is_some_and(|s| s.state == VoiceSessionState::Working),
        }
    }

    fn text(&self, output: &str) -> String {
        let result = json_record(output);
        let failed = result
            .as_ref()
            .and_then(|result| result.get("error"))
            .is_some_and(truthy);
        let target = &self.target;
        match self.name.as_str() {
            "list_sessions" => if failed {
                "Could not list sessions"
            } else {
                "Listed sessions"
            }
            .to_owned(),
            "read_session" => {
                if failed {
                    format!("Could not read {target}")
                } else {
                    format!("Read {target}")
                }
            }
            "create_session" => if failed {
                "Could not start a session"
            } else {
                "Started a session"
            }
            .to_owned(),
            "send_message" => {
                let delivery = result
                    .as_ref()
                    .and_then(|r| r.get("delivery"))
                    .filter(|v| !v.is_null())
                    .or_else(|| {
                        self.args
                            .as_ref()
                            .and_then(|args| args.get("delivery"))
                            .filter(|v| !v.is_null())
                    });
                let steer = delivery.map_or(self.working, |v| v.as_str() == Some("steer"));
                match (steer, failed) {
                    (true, true) => format!("Could not steer {target}"),
                    (true, false) => format!("Steered {target}"),
                    (false, true) => format!("Could not send a message to {target}"),
                    (false, false) => format!("Sent a message to {target}"),
                }
            }
            "read_question" => {
                if failed {
                    format!("Could not read the question in {target}")
                } else {
                    format!("Read the question in {target}")
                }
            }
            "answer_question" => {
                if failed {
                    format!("Could not answer {target}")
                } else {
                    format!("Answered {target}")
                }
            }
            "cancel_run" => {
                if failed {
                    format!("Could not cancel the run in {target}")
                } else {
                    format!("Cancelled the run in {target}")
                }
            }
            "switch_model" => {
                if failed {
                    format!("Could not switch the model in {target}")
                } else {
                    format!("Switched the model in {target}")
                }
            }
            "focus_session" => {
                if failed {
                    format!("Could not focus {target}")
                } else {
                    format!("Focused {target}")
                }
            }
            _ => if failed {
                "Could not run a session action"
            } else {
                "Ran a session action"
            }
            .to_owned(),
        }
    }
}

fn json_record(text: &str) -> Option<serde_json::Map<String, Value>> {
    match felan_json::parse(text).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        _ => true,
    }
}
