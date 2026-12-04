use crate::{Error, Result};
use felan_engine::SessionEvent;
use felan_models::{AssistantMessageEvent as E, ContentBlock};
use serde_json::{Value, json};

pub(crate) fn event(event: SessionEvent<'_>) -> Result<Value> {
    let (message, event) = match event {
        SessionEvent::Json(value) => return Ok(value.clone()),
        SessionEvent::MessageUpdate { message, event } => (message, event),
    };
    let delta = match event {
        E::Start { .. } => json!({"type":"start"}),
        E::TextStart { content_index, .. } => {
            json!({"type":"text_start","contentIndex":content_index})
        }
        E::TextDelta {
            content_index,
            delta,
            ..
        } => json!({"type":"text_delta","contentIndex":content_index,"delta":delta}),
        E::TextEnd {
            content_index,
            content,
            ..
        } => json!({"type":"text_end","contentIndex":content_index,"content":content}),
        E::ThinkingStart { content_index, .. } => {
            json!({"type":"thinking_start","contentIndex":content_index})
        }
        E::ThinkingDelta {
            content_index,
            delta,
            ..
        } => json!({"type":"thinking_delta","contentIndex":content_index,"delta":delta}),
        E::ThinkingEnd {
            content_index,
            content,
            ..
        } => json!({"type":"thinking_end","contentIndex":content_index,"content":content}),
        E::ToolcallStart {
            content_index,
            partial,
        } => {
            let Some(ContentBlock::ToolCall { id, name, .. }) = partial.content.get(*content_index)
            else {
                return Err(Error::new(
                    "invalid_request",
                    "Invalid tool-call start event.",
                ));
            };
            json!({"type":"toolcall_start","contentIndex":content_index,"id":id,"toolName":name})
        }
        E::ToolcallDelta {
            content_index,
            delta,
            ..
        } => json!({"type":"toolcall_delta","contentIndex":content_index,"delta":delta}),
        E::ToolcallEnd {
            content_index,
            tool_call,
            ..
        } => json!({"type":"toolcall_end","contentIndex":content_index,"toolCall":tool_call}),
        E::Done { reason, message } => json!({"type":"done","reason":reason,"message":message}),
        E::Error { reason, error } => json!({"type":"error","reason":reason,"error":error}),
    };
    Ok(json!({"type":"message_update","usage":message.usage,"assistantMessageEvent":delta}))
}

pub(crate) fn frame(id: &str, n: u64, data: &Value) -> Value {
    json!({"v":1,"session":id,"presentationEvent":{"sequence":n,"data":data}})
}
