//! ACP server and terminal login for Felan.

mod daemon;
mod interactions;
mod login;
mod prompt;
mod registry;
mod rpc;
mod transport;
mod updates;

use std::{path::PathBuf, sync::Arc};

use felan_client::{ExpectedComposition, LaunchCommand};
use tokio_util::sync::CancellationToken;

pub use login::{LoginError, LoginOptions, OpenLoginLink, login};
pub use transport::serve;

pub type WriteDiagnostic = Arc<dyn Fn(&str) + Send + Sync>;

pub struct ServeOptions {
    pub runtime: PathBuf,
    pub client_version: String,
    pub expected_daemon_version: Option<String>,
    pub expected_composition: Option<ExpectedComposition>,
    pub launch: Option<LaunchCommand>,
    pub shutdown: CancellationToken,
    pub write_diagnostic: Option<WriteDiagnostic>,
}

impl ServeOptions {
    pub fn new(runtime: impl Into<PathBuf>, client_version: impl Into<String>) -> Self {
        Self {
            runtime: runtime.into(),
            client_version: client_version.into(),
            expected_daemon_version: None,
            expected_composition: None,
            launch: None,
            shutdown: CancellationToken::new(),
            write_diagnostic: None,
        }
    }
}
