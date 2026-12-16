//! Session tools and observation for Felan Voice.
pub mod client;
pub mod questions;
pub mod sessions;
pub mod text;
pub mod tools;
pub mod voice_request;
pub mod watcher;
pub use client::{Attachment, ClientIo, SessionIo};
use felan_voice_protocol::Cancellation;
use serde_json::{Value, json};
pub use sessions::{Sessions, SessionsOptions, TokioClock, VOICE_INTERACTION_KINDS};
#[derive(Debug, Clone)]
pub struct ToolError {
    pub message: String,
    pub data: Value,
    pub(crate) generic: bool,
}
impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            data: json!({}),
            generic: false,
        }
    }
    pub fn with_data(message: impl Into<String>, data: Value) -> Self {
        Self {
            message: message.into(),
            data,
            generic: false,
        }
    }
    pub fn transport() -> Self {
        Self {
            message: "Voice tool call could not be completed.".into(),
            data: json!({}),
            generic: true,
        }
    }
    pub(crate) fn output(&self, cancel: &Cancellation) -> Value {
        let mut result = json!({"error":if self.generic {if cancel.is_cancelled(){"Voice tool call cancelled."}else{"Voice tool call could not be completed."}}else{&self.message}});
        if !self.generic {
            for (k, v) in self.data.as_object().into_iter().flatten() {
                result[k] = v.clone();
            }
        }
        result
    }
}
impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ToolError {}
pub(crate) fn cancelled(cancel: &Cancellation) -> Result<(), ToolError> {
    if cancel.is_cancelled() {
        Err(ToolError::transport())
    } else {
        Ok(())
    }
}
pub(crate) fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(crate) fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
#[cfg(test)]
#[path = "../tests/lifecycle.rs"]
mod lifecycle;
#[cfg(test)]
#[path = "../tests/replay.rs"]
mod replay;
