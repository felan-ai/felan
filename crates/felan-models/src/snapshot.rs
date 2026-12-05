use crate::{AssistantMessage, ContentBlock};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    fmt,
    sync::{Arc, RwLock},
};

pub type AssistantMessageSnapshot = AssistantMessage<SnapshotText>;

// A clone keeps its byte length even when the producer appends to the shared buffer.
#[derive(Clone, Default)]
pub struct SnapshotText {
    buffer: Arc<RwLock<String>>,
    end: usize,
}
impl SnapshotText {
    pub fn push_str(&mut self, suffix: &str) {
        let mut buffer = self.buffer.write().unwrap();
        if self.end == buffer.len() {
            buffer.push_str(suffix);
            self.end = buffer.len();
        } else {
            let mut prefix = buffer[..self.end].to_owned();
            drop(buffer);
            prefix.push_str(suffix);
            *self = Self::from(prefix);
        }
    }

    pub(crate) fn with_str<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        f(&self.buffer.read().unwrap()[..self.end])
    }
}
impl From<String> for SnapshotText {
    fn from(value: String) -> Self {
        Self {
            end: value.len(),
            buffer: Arc::new(RwLock::new(value)),
        }
    }
}
impl From<&str> for SnapshotText {
    fn from(value: &str) -> Self {
        value.to_owned().into()
    }
}
impl From<SnapshotText> for String {
    fn from(value: SnapshotText) -> Self {
        match Arc::try_unwrap(value.buffer) {
            Ok(buffer) => {
                let mut text = buffer.into_inner().unwrap();
                text.truncate(value.end);
                text
            }
            Err(buffer) => buffer.read().unwrap()[..value.end].to_owned(),
        }
    }
}
impl fmt::Display for SnapshotText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.with_str(|s| fmt::Display::fmt(s, formatter))
    }
}
impl fmt::Debug for SnapshotText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.with_str(|s| fmt::Debug::fmt(s, formatter))
    }
}
impl PartialEq for SnapshotText {
    fn eq(&self, other: &Self) -> bool {
        self.end == other.end
            && (Arc::ptr_eq(&self.buffer, &other.buffer)
                || self.with_str(|s| s.to_owned()) == other.with_str(|s| s.to_owned()))
    }
}
impl Serialize for SnapshotText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.with_str(|s| serializer.serialize_str(s))
    }
}
impl<'de> Deserialize<'de> for SnapshotText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

impl<T> ContentBlock<T> {
    pub fn convert_text<U: From<T>>(self) -> ContentBlock<U> {
        match self {
            Self::Text {
                text,
                text_signature,
            } => ContentBlock::Text {
                text: text.into(),
                text_signature,
            },
            Self::Thinking {
                thinking,
                thinking_signature,
                redacted,
            } => ContentBlock::Thinking {
                thinking: thinking.into(),
                thinking_signature,
                redacted,
            },
            Self::Image { data, mime_type } => ContentBlock::Image { data, mime_type },
            Self::ToolCall {
                id,
                name,
                arguments,
                thought_signature,
                namespace,
                arguments_error,
            } => ContentBlock::ToolCall {
                id,
                name,
                arguments,
                thought_signature,
                namespace,
                arguments_error,
            },
        }
    }
}

impl<T> AssistantMessage<T> {
    pub fn convert_text<U: From<T>>(self) -> AssistantMessage<U> {
        let Self {
            content,
            role,
            api,
            provider,
            model,
            usage,
            stop_reason,
            timestamp,
            response_id,
            response_model,
            end_turn,
            raw_stop_reason,
            provider_thinking_level,
            thinking_level,
            diagnostics,
            deferred,
            error_message,
            duration_ms,
        } = self;
        AssistantMessage {
            content: content
                .into_iter()
                .map(ContentBlock::convert_text)
                .collect(),
            role,
            api,
            provider,
            model,
            usage,
            stop_reason,
            timestamp,
            response_id,
            response_model,
            end_turn,
            raw_stop_reason,
            provider_thinking_level,
            thinking_level,
            diagnostics,
            deferred,
            error_message,
            duration_ms,
        }
    }
}
