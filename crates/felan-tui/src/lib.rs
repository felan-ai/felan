pub mod browser;
mod clipboard;
pub mod commands;
pub mod controller;
pub mod herdr;
pub mod interactions;
pub mod preferences;
pub mod remote;
#[cfg(unix)]
mod run;
pub mod screen;
mod settings;
pub mod setup;
#[cfg(unix)]
pub use run::{
    InstalledBuildProbe, TerminalExit, TerminalOptions, TerminalRelaunch, VoiceOptions,
    run_daemon_terminal,
};
#[cfg(unix)]
mod agents;
mod mermaid;
mod panels;
mod terminal_capabilities;

#[cfg(unix)]
pub mod voice_terminal;
pub mod voice_view;

#[cfg(unix)]
pub mod voice;
