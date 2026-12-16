use crate::now;
use felan_models::{
    AssistantMessageEvent as Event, AssistantMessageSnapshot as Message, ContentBlock as Block,
    EventSender, Model, SnapshotText, StopReason, Usage, arguments::Arguments,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(crate) fn empty(model: &Model) -> Message {
    empty_at(model, now())
}

pub(crate) fn empty_at(model: &Model, timestamp: i64) -> Message {
    Message {
        role: Default::default(),
        content: Vec::new(),
        api: model.api.clone(),
        provider: model.provider.clone(),
        model: model.id.clone(),
        usage: Usage::default(),
        stop_reason: StopReason::Pending,
        timestamp,
        response_id: None,
        response_model: None,
        end_turn: None,
        raw_stop_reason: None,
        provider_thinking_level: None,
        thinking_level: None,
        diagnostics: None,
        deferred: None,
        error_message: None,
        duration_ms: None,
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum WireEvent {
    Start,
    TextStart {
        content_index: usize,
    },
    TextDelta {
        content_index: usize,
        delta: String,
    },
    TextEnd {
        content_index: usize,
        content: String,
        content_signature: Option<String>,
    },
    ThinkingStart {
        content_index: usize,
    },
    ThinkingDelta {
        content_index: usize,
        delta: String,
    },
    ThinkingEnd {
        content_index: usize,
        content: String,
        content_signature: Option<String>,
        redacted: Option<bool>,
    },
    ToolcallStart {
        content_index: usize,
        id: String,
        tool_name: String,
    },
    ToolcallDelta {
        content_index: usize,
        delta: String,
    },
    ToolcallEnd {
        content_index: usize,
        tool_call: Block,
    },
    Done(Terminal),
    Error(Terminal),
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Terminal {
    reason: StopReason,
    usage: Usage,
    response_id: Option<String>,
    response_model: Option<String>,
    provider_thinking_level: Option<String>,
    error_message: Option<String>,
    rewrite: Option<Value>,
}

pub(crate) struct Reply {
    pub(crate) output: Message,
    arguments: HashMap<usize, Arguments>,
}

impl Reply {
    pub(crate) fn new(output: Message) -> Self {
        Self {
            output,
            arguments: HashMap::new(),
        }
    }

    pub(crate) fn apply(&mut self, mut wire: Value, sender: &EventSender) -> Result<bool, String> {
        if !wire.is_object() && !wire.is_array() {
            let value = wire
                .as_str()
                .map_or_else(|| felan_json::to_string(&wire), str::to_owned);
            return Err(format!(
                "Cannot use 'in' operator to search for 'contentIndex' in {value}"
            ));
        }
        if let Some(index) = wire.get("contentIndex") {
            let kind = wire["type"]
                .as_str()
                .ok_or("event.type.endsWith is not a function")?;
            let n = self.output.content.len();
            let idx = index.as_f64().filter(|i| {
                i.fract() == 0.
                    && *i >= 0.
                    && (*i < n as f64 || *i == n as f64 && kind.ends_with("_start"))
            });
            let Some(idx) = idx else {
                return Err(format!(
                    "Invalid contentIndex {} in pi-messages {kind} event",
                    felan_json::to_string(index)
                ));
            };
            wire["contentIndex"] = json!(idx as usize);
        }
        let event: WireEvent = serde_json::from_value(wire)
            .map_err(|error| format!("Invalid pi-messages event: {error}"))?;
        let event = match event {
            WireEvent::Start => Event::Start {
                partial: self.output.clone(),
            },
            WireEvent::TextStart { content_index } => {
                self.place(
                    content_index,
                    Block::Text {
                        text: SnapshotText::default(),
                        text_signature: None,
                    },
                );
                Event::TextStart {
                    content_index,
                    partial: self.output.clone(),
                }
            }
            WireEvent::TextDelta {
                content_index,
                delta,
            } => {
                let Some(Block::Text { text, .. }) = self.output.content.get_mut(content_index)
                else {
                    return Err("Invalid text block in pi-messages text_delta event".into());
                };
                text.push_str(&delta);
                Event::TextDelta {
                    content_index,
                    delta,
                    partial: self.output.clone(),
                }
            }
            WireEvent::TextEnd {
                content_index,
                content,
                content_signature,
            } => {
                let Some(Block::Text {
                    text,
                    text_signature,
                }) = self.output.content.get_mut(content_index)
                else {
                    return Err("Invalid text block in pi-messages text_end event".into());
                };
                *text = content.clone().into();
                *text_signature = content_signature;
                Event::TextEnd {
                    content_index,
                    content,
                    partial: self.output.clone(),
                }
            }
            WireEvent::ThinkingStart { content_index } => {
                self.place(
                    content_index,
                    Block::Thinking {
                        thinking: SnapshotText::default(),
                        thinking_signature: None,
                        redacted: None,
                    },
                );
                Event::ThinkingStart {
                    content_index,
                    partial: self.output.clone(),
                }
            }
            WireEvent::ThinkingDelta {
                content_index,
                delta,
            } => {
                let Some(Block::Thinking { thinking, .. }) =
                    self.output.content.get_mut(content_index)
                else {
                    return Err("Invalid thinking block in pi-messages thinking_delta event".into());
                };
                thinking.push_str(&delta);
                Event::ThinkingDelta {
                    content_index,
                    delta,
                    partial: self.output.clone(),
                }
            }
            WireEvent::ThinkingEnd {
                content_index,
                content,
                content_signature,
                redacted,
            } => {
                let Some(Block::Thinking {
                    thinking,
                    thinking_signature,
                    redacted: was_redacted,
                }) = self.output.content.get_mut(content_index)
                else {
                    return Err("Invalid thinking block in pi-messages thinking_end event".into());
                };
                *thinking = content.clone().into();
                *thinking_signature = content_signature;
                *was_redacted = redacted;
                Event::ThinkingEnd {
                    content_index,
                    content,
                    partial: self.output.clone(),
                }
            }
            WireEvent::ToolcallStart {
                content_index,
                id,
                tool_name,
            } => {
                self.place(
                    content_index,
                    Block::ToolCall {
                        id,
                        name: tool_name,
                        arguments: Default::default(),
                        thought_signature: None,
                        namespace: None,
                        arguments_error: None,
                    },
                );
                self.arguments.insert(content_index, Arguments::default());
                Event::ToolcallStart {
                    content_index,
                    partial: self.output.clone(),
                }
            }
            WireEvent::ToolcallDelta {
                content_index,
                delta,
            } => {
                if let Some(parser) = self.arguments.get_mut(&content_index)
                    && let Some(Block::ToolCall { arguments, .. }) =
                        self.output.content.get_mut(content_index)
                    && let Value::Object(next) = parser.append(&delta)
                {
                    *arguments = next;
                }
                Event::ToolcallDelta {
                    content_index,
                    delta,
                    partial: self.output.clone(),
                }
            }
            WireEvent::ToolcallEnd {
                content_index,
                tool_call,
            } => {
                if !matches!(tool_call, Block::ToolCall { .. }) {
                    return Err("Invalid tool call in pi-messages toolcall_end event".into());
                }
                self.place(content_index, tool_call.clone().convert_text());
                self.arguments.remove(&content_index);
                Event::ToolcallEnd {
                    content_index,
                    tool_call,
                    partial: self.output.clone(),
                }
            }
            WireEvent::Done(terminal)
                if matches!(
                    terminal.reason,
                    StopReason::Stop | StopReason::Length | StopReason::ToolUse
                ) =>
            {
                self.finish(terminal, false);
                return Ok(true);
            }
            WireEvent::Error(terminal)
                if matches!(terminal.reason, StopReason::Error | StopReason::Aborted) =>
            {
                self.finish(terminal, true);
                return Ok(true);
            }
            WireEvent::Done(_) | WireEvent::Error(_) => {
                return Err("Invalid pi-messages stop reason".into());
            }
            WireEvent::Unknown => return Ok(false),
        };
        sender.push(event);
        Ok(false)
    }

    fn place(&mut self, index: usize, block: Block<SnapshotText>) {
        if let Some(existing) = self.output.content.get_mut(index) {
            *existing = block;
        } else {
            self.output.content.push(block);
        }
    }

    fn finish(&mut self, terminal: Terminal, error: bool) {
        self.output.stop_reason = terminal.reason;
        self.output.usage = terminal.usage;
        self.output.response_id = terminal.response_id;
        self.output.response_model = terminal.response_model;
        self.output.provider_thinking_level = terminal.provider_thinking_level;
        if error {
            self.output.error_message = terminal.error_message;
        }
        if let Some(details) = terminal.rewrite {
            self.output.diagnostics = Some(vec![
                json!({"type":"pi_messages_rewrite", "timestamp":now(), "details":details}),
            ]);
        }
    }
}
