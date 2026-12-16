pub use felan_voice_protocol::{VoiceError, VoiceResult};
fn error(error: impl std::fmt::Display) -> VoiceError {
    VoiceError(error.to_string())
}
#[cfg(unix)]
pub mod control;
#[cfg(unix)]
pub mod endpoint;
#[cfg(unix)]
pub mod ownership;
pub mod terminal_focus;
#[cfg(unix)]
pub use control::{connect_control, ensure_engine, serve_control};

pub mod broker;
pub mod keys;
#[cfg(unix)]
pub mod run;
pub mod settings;
#[cfg(unix)]
pub use run::{RunVoiceOptions, run_voice};
