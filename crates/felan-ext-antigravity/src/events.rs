use crate::{PROVIDER_ID, tool_bridge::Call};
use felan_models::{
    AssistantMessage, AssistantMessageEvent as Event, AssistantMessageSnapshot, ContentBlock,
    EventSender, StopReason,
};
use serde_json::Value;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub(crate) struct Output {
    out: EventSender,
    partial: AssistantMessageSnapshot,
    text: Option<usize>,
    thinking: Option<usize>,
    start: Instant,
}

impl Output {
    pub(crate) fn new(out: EventSender, model: String) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        Self {
            out,
            text: None,
            thinking: None,
            start: Instant::now(),
            partial: AssistantMessage {
                role: Default::default(),
                content: vec![],
                api: PROVIDER_ID.into(),
                provider: PROVIDER_ID.into(),
                model,
                usage: Default::default(),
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
            },
        }
    }
    pub(crate) fn start(&self) {
        self.out.push(Event::Start {
            partial: self.partial.clone(),
        });
    }
    pub(crate) fn has_text(&self) -> bool {
        self.text.is_some()
    }
    pub(crate) fn delta(&mut self, delta: &str, think: bool) {
        if delta.is_empty() {
            return;
        }
        let index = if think {
            &mut self.thinking
        } else {
            &mut self.text
        };
        let content_index = *index.get_or_insert_with(|| {
            let content_index = self.partial.content.len();
            if think {
                self.partial.content.push(ContentBlock::Thinking {
                    thinking: Default::default(),
                    thinking_signature: None,
                    redacted: None,
                });
                self.out.push(Event::ThinkingStart {
                    content_index,
                    partial: self.partial.clone(),
                });
            } else {
                self.partial.content.push(ContentBlock::Text {
                    text: Default::default(),
                    text_signature: None,
                });
                self.out.push(Event::TextStart {
                    content_index,
                    partial: self.partial.clone(),
                });
            }
            content_index
        });
        match &mut self.partial.content[content_index] {
            ContentBlock::Text { text, .. } => text.push_str(delta),
            ContentBlock::Thinking { thinking, .. } => thinking.push_str(delta),
            _ => return,
        }
        let partial = self.partial.clone();
        let delta = delta.to_owned();
        self.out.push(if think {
            Event::ThinkingDelta {
                content_index,
                delta,
                partial,
            }
        } else {
            Event::TextDelta {
                content_index,
                delta,
                partial,
            }
        });
    }
    pub(crate) fn usage(&mut self, usage: &Value) {
        let out = &mut self.partial.usage;
        out.input += usage["input_tokens"].as_f64().unwrap_or_default();
        out.output += usage["output_tokens"].as_f64().unwrap_or_default();
        out.cache_read += usage["cache_read_tokens"].as_f64().unwrap_or_default();
        if let Some(thinking) = usage["thinking_tokens"].as_f64() {
            *out.reasoning.get_or_insert(0.0) += thinking;
        }
        out.total_tokens = out.input + out.output + out.cache_read;
    }
    pub(crate) fn finish(mut self, reason: StopReason, detail: Option<String>, call: Option<Call>) {
        for (content_index, block) in self.partial.content.iter().enumerate() {
            let partial = self.partial.clone();
            match block {
                ContentBlock::Text { text, .. } => self.out.push(Event::TextEnd {
                    content_index,
                    content: text.to_string(),
                    partial,
                }),
                ContentBlock::Thinking { thinking, .. } => self.out.push(Event::ThinkingEnd {
                    content_index,
                    content: thinking.to_string(),
                    partial,
                }),
                _ => {}
            }
        }
        if let Some(call) = call {
            let content_index = self.partial.content.len();
            let tool_call = ContentBlock::ToolCall {
                id: call.id,
                name: call.name,
                arguments: call.arguments,
                thought_signature: None,
                namespace: None,
                arguments_error: None,
            };
            self.partial.content.push(tool_call.clone().convert_text());
            self.out.push(Event::ToolcallStart {
                content_index,
                partial: self.partial.clone(),
            });
            self.out.push(Event::ToolcallEnd {
                content_index,
                tool_call,
                partial: self.partial.clone(),
            });
        }
        self.partial.stop_reason = reason;
        self.partial.error_message = detail;
        self.partial.duration_ms = Some(self.start.elapsed().as_millis() as u64);
        let message = self.partial.convert_text();
        self.out.push(
            if matches!(reason, StopReason::Error | StopReason::Aborted) {
                Event::Error {
                    reason,
                    error: message,
                }
            } else {
                Event::Done { reason, message }
            },
        );
    }
}
