//! Daemon control state in SQLite.
mod database;
mod indexed;
mod mutations;
mod ordered;
mod paths;
mod recovery;
mod rows;
mod schema;
mod store;

pub use database::{
    ControlChanges, ControlDatabase, ControlMeta, ControlRow, Fault, OutboxRow,
    PersistenceBoundary, StoredControl, Table,
};
pub use mutations::BeforeAdmission;
pub use paths::{Ownership, guard_owned_paths, prepare_control_directory, sync_owned_directory};
pub use recovery::RecoveryPlan;
use serde_json::Value;
use std::{fmt, io};
pub use store::{ControlCommit, ControlState, ControlStore, StoreOptions};

pub type Result<T> = std::result::Result<T, StoreError>;
pub const MAX_SAFE: i64 = 9_007_199_254_740_991;
pub const RETENTION_MS: i64 = 604_800_000;

/// The daemon supplies its protocol parsers. Each returns the normalized protocol value or the original validation error.
pub trait Protocol: Send + Sync {
    fn client_envelope(&self, value: &Value) -> Result<Value>;
    fn response(&self, operation: &str, value: &Value) -> Result<Value>;
    fn interaction(&self, value: &Value) -> Result<Value>;
    fn interaction_answer(&self, interaction: &Value, value: &Value) -> Result<Value>;
}

#[derive(Debug)]
enum Cause {
    Control,
    Integrity,
    Io(io::ErrorKind, Option<i32>),
    Sql(i32),
}
#[derive(Debug)]
pub struct StoreError {
    pub code: &'static str,
    pub message: String,
    cause: Cause,
}
impl StoreError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            cause: Cause::Control,
        }
    }
    fn integrity() -> Self {
        Self {
            code: "storage_failure",
            message: "Invalid control database.".into(),
            cause: Cause::Integrity,
        }
    }
}
impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for StoreError {}
impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        Self {
            code: "storage_failure",
            message: e.to_string(),
            cause: Cause::Io(e.kind(), e.raw_os_error()),
        }
    }
}
impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self {
            code: "ERR_SQLITE_ERROR",
            cause: Cause::Sql(e.sqlite_error().map_or(1, |e| e.extended_code)),
            message: e.to_string(),
        }
    }
}
fn invalid(message: &str) -> StoreError {
    StoreError::new("invalid_request", message)
}
fn failure(message: &str) -> StoreError {
    StoreError::new("storage_failure", message)
}
fn conflict(message: &str) -> StoreError {
    StoreError::new("request_conflict", message)
}
fn resolved(message: &str) -> StoreError {
    StoreError::new("already_resolved", message)
}
fn missing(message: &str) -> StoreError {
    StoreError::new("not_found", message)
}
fn digest(s: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(s.as_bytes()))
}
fn timestamp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(-1, |d| d.as_millis() as i64)
}
fn string(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn num(v: &Value) -> i64 {
    v.as_i64()
        .unwrap_or_else(|| v.as_f64().unwrap_or_default() as i64)
}
#[cfg(test)]
#[path = "../tests/control/mod.rs"]
mod tests;
