//! Daemon host library.
#[cfg(test)]
extern crate self as felan_daemon;
pub mod admission;
#[cfg(unix)]
mod agent_logs;
#[cfg(unix)]
pub mod broker;
#[cfg(unix)]
pub mod commands;
#[cfg(unix)]
mod configuration;
#[cfg(unix)]
mod context_ui;
#[cfg(all(test, unix))]
#[path = "../tests/support/mod.rs"]
mod test_support;
pub mod client {
    pub use crate::ipc::connect_local_ipc;
    pub use crate::target::{DaemonTarget, ResolvedDaemonTarget, resolve_daemon_target};
}
#[cfg(unix)]
mod eviction;
#[cfg(unix)]
mod execution_policy;
#[cfg(unix)]
mod executions;
pub mod host_config;
pub mod host_voice;
#[cfg(unix)]
pub mod ipc;
#[cfg(unix)]
mod legacy;
pub mod lifecycle;
#[cfg(unix)]
pub mod lock;
#[cfg(unix)]
pub mod native_ownership;
#[cfg(unix)]
pub mod network;
#[cfg(unix)]
mod operational_log;
#[cfg(unix)]
pub mod ownership;
#[cfg(unix)]
mod process_runtime;
#[cfg(unix)]
pub mod processes;
pub mod projection;
pub mod provider;
#[cfg(unix)]
pub mod registry;
#[cfg(unix)]
mod remote;
#[cfg(unix)]
mod run_hold;
#[cfg(unix)]
mod savings_command;
#[cfg(unix)]
mod savings_dashboard;
pub mod server;
#[cfg(unix)]
mod session_actions;
#[cfg(unix)]
mod session_files;
pub mod session_history;
#[cfg(unix)]
pub mod session_lifecycle;
#[cfg(unix)]
mod session_management;
#[cfg(unix)]
pub mod session_services;
#[cfg(unix)]
mod session_threads;
#[cfg(unix)]
mod session_tree;
#[cfg(unix)]
mod shell;
#[cfg(unix)]
mod shutdown_logs;
pub mod supervisor;
pub mod target;
pub mod ui_vocabulary;
#[cfg(not(unix))]
mod unsupported;
#[cfg(not(unix))]
pub use unsupported::{ipc, ownership};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}
impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::new("unavailable", "A file or response contains invalid JSON.")
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::new(
            match e.kind() {
                std::io::ErrorKind::NotFound => "ENOENT",
                std::io::ErrorKind::PermissionDenied => "EACCES",
                std::io::ErrorKind::AlreadyExists => "EEXIST",
                _ => "native_failure",
            },
            e.to_string(),
        )
    }
}
#[cfg(unix)]
impl From<nix::errno::Errno> for Error {
    fn from(e: nix::errno::Errno) -> Self {
        Self::from(std::io::Error::from(e))
    }
}
impl From<felan_protocol::ProtocolValidationError> for Error {
    fn from(e: felan_protocol::ProtocolValidationError) -> Self {
        Self::new(
            felan_protocol::ERROR_CODES
                .iter()
                .copied()
                .find(|c| e.code.as_ref().and_then(|v| v.as_str()) == Some(c))
                .unwrap_or("invalid_request"),
            e.message,
        )
    }
}
impl From<felan_store::StoreError> for Error {
    fn from(e: felan_store::StoreError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl From<Error> for felan_store::StoreError {
    fn from(e: Error) -> Self {
        Self::new(e.code, e.message)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(unix)]
mod workers;
