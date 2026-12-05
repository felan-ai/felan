//! Felan session protocol version 1.
mod constants;
pub mod release;
mod typed;
mod types;
pub mod wire;
pub use constants::*;
pub use typed::*;
pub use types::*;
pub use wire::{
    JsonLineDecoder, Schema, assert_json, canonical_request_payload, classify_revision,
    classify_text_delta, compare_request_payload, encode_frame, enum_of, is_published_change_type,
    parse_named, parse_schema, request_retain_until, request_timestamp, schema_by_name, text,
    trim_snapshot_lists, unbounded_text, validate_base64, validate_prompt,
    validate_snapshot_invariants, validate_ui_markdown,
};
#[path = "json.rs"]
mod json_writer;
pub use json_writer::{order_keys, serialize, to_string};
use serde::Serialize;
pub use serde_json::Value as JsonValue;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProtocolValidationError {
    pub name: &'static str,
    pub code: Option<Value>,
    pub message: String,
}
impl ProtocolValidationError {
    pub fn new(code: Value, message: impl Into<String>) -> Self {
        Self {
            name: "ProtocolValidationError",
            code: Some(code),
            message: message.into(),
        }
    }
}
impl std::fmt::Display for ProtocolValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ProtocolValidationError {}
pub type Result<T> = std::result::Result<T, ProtocolValidationError>;
fn invalid(message: impl Into<String>) -> ProtocolValidationError {
    ProtocolValidationError::new(json!("invalid_request"), message)
}
fn type_error(message: &str) -> ProtocolValidationError {
    ProtocolValidationError {
        name: "TypeError",
        code: None,
        message: message.into(),
    }
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn n(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}
fn unique<'a>(items: impl IntoIterator<Item = &'a Value>) -> bool {
    let mut set = std::collections::HashSet::new();
    items
        .into_iter()
        .all(|v| set.insert(felan_json::to_string(v)))
}
pub fn code_point_length(text: &str) -> usize {
    text.chars().count()
}
pub fn utf8_bytes(text: &str) -> usize {
    text.len()
}
pub fn utf8_bytes_value(v: &Value) -> Result<usize> {
    v.as_str()
        .map(utf8_bytes)
        .ok_or_else(|| type_error("Cannot read properties of null (reading 'length')"))
}
pub fn code_point_length_value(v: &Value) -> Result<usize> {
    v.as_str()
        .map(code_point_length)
        .ok_or_else(|| type_error("Cannot read properties of null (reading 'length')"))
}
