mod contract;
mod logger;
pub use contract::*;
pub use logger::*;

#[cfg(unix)]
mod files;
#[cfg(unix)]
mod host;
#[cfg(unix)]
mod process;
#[cfg(unix)]
mod shell;
#[cfg(unix)]
mod terminal;
#[cfg(unix)]
pub use host::{HostAgentRuntime, LocalRuntimeStorage, create_local_runtime_storage};
#[cfg(unix)]
pub use shell::get_shell_config;

#[cfg(not(unix))]
pub struct HostAgentRuntime;
#[cfg(not(unix))]
impl HostAgentRuntime {
    pub fn new(_: impl AsRef<std::path::Path>, _: HostAgentRuntimeOptions) -> Result<Self> {
        Err(Error::message(
            "POSIX shell is unavailable. Install Git Bash or configure HostAgentRuntime.posixShell.",
        ))
    }
}
