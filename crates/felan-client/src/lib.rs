//! Session client and local daemon launcher.

mod error;
pub mod reducer;
mod target;

pub use error::{Error, Result};
pub use target::{DaemonTarget, ResolvedDaemonTarget};

mod launch;
pub mod transport;
pub use launch::{LaunchCommand, LaunchReceipt, ProcessExit, launch_daemon};

mod client;
mod control;
pub mod diagnostics;
pub use client::{
    AttachOptions, AttachmentState, ConnectionStatus, DaemonBuildMismatch, ExpectedComposition,
    InstalledClientBuild, Reconnection, RequestOptions, RequestState, SessionClient,
    SessionClientOptions, daemon_matches_installed_build, format_daemon_build_mismatch,
    new_request_id, watch_daemon_build_mismatch,
};
pub use control::{
    ControlOperation, DaemonRecovery, describe_host_blocked, format_host_blocked,
    host_blocked_rejection, wait_for_daemon_stop,
};
pub mod message_display;
pub mod ui;

pub mod agent_host;
pub mod application;

mod setup;
pub use setup::{setup_status_operation, validate_setup_status};
