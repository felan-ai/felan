use async_trait::async_trait;
use felan_runtime::CancellationToken;

pub const CHROME_ACCESS_MESSAGE: &str = "Chrome grants browser-wide debugging authority, including authenticated browser data and advanced browser commands. Approve the single Chrome prompt when it appears.";
pub const CHROME_READY_MESSAGE: &str = "Enable remote debugging if it is off. Leave an already-enabled setting unchanged. Continue when ready for one connection attempt.";
pub enum Consent {
    Once,
    Always,
}
#[async_trait]
pub trait BrowserAuthorizationPresentation: Send + Sync {
    async fn consent(
        &self,
        origin: &str,
        reason: Option<&str>,
        signal: &CancellationToken,
    ) -> Result<Option<Consent>, String>;
    async fn open_setup(
        &self,
        application_path: &str,
        signal: &CancellationToken,
    ) -> Result<bool, String>;
    async fn ready(&self, signal: &CancellationToken) -> Result<bool, String>;
}
