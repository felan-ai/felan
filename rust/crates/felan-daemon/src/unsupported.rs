use crate::{
    Error, Result,
    target::{DaemonTarget, ResolvedDaemonTarget},
};
use std::path::Path;
fn unsupported() -> Error {
    Error::new(
        "platform_blocked",
        "Unix socket operations are unavailable on Windows.",
    )
}
pub mod ownership {
    use super::*;
    pub enum DaemonOwnership {}
    impl DaemonOwnership {
        pub fn acquire(_: &DaemonTarget, _: &Path) -> Result<Self> {
            Err(unsupported())
        }
    }
}
pub mod ipc {
    use super::*;
    pub enum LocalConnection {}
    pub enum LocalIpcListener {}
    pub async fn connect_local_ipc(_: &ResolvedDaemonTarget) -> Result<LocalConnection> {
        Err(unsupported())
    }
    pub async fn listen_local_ipc<F, Fut>(
        _: ownership::DaemonOwnership,
        _: F,
    ) -> Result<LocalIpcListener>
    where
        F: Fn(LocalConnection) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        Err(unsupported())
    }
}
