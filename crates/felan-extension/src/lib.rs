//! Compiled extension registration, scoped bindings and sequential hook dispatch.
pub mod automation;
pub mod config;
pub mod hooks;
pub mod named_events;
mod pending_namespaces;
pub mod providers;
mod registration;
mod runner;
pub mod services;
pub mod session;
pub mod tool_context;
pub mod ui;
pub use felan_runtime::{
    Logger, LoggerDestination, LoggerFields, LoggerLevel, LoggerOptions, create_logger,
    create_silent_logger,
};
pub use pending_namespaces::{PendingNamespace, PendingNamespaceCompletion};
pub use registration::*;
pub use runner::{Handler, HookError, Runner, Subscription};
pub type Result<T> = std::result::Result<T, String>;
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c|matches!(c,'\u{9}'..='\u{d}'|' '|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}'))
}
