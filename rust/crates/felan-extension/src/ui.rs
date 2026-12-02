use crate::Result;
use async_trait::async_trait;
use felan_agent::CancellationToken;
pub use felan_protocol::{
    InteractionCancellationReason as CancelReason, UiActionRequest, UiActionSource, UiForm,
    UiFormAnswer, UiStatus, UiStatusSeverity,
};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Audience {
    Session,
    Owner,
    Host,
}
#[derive(Clone, Default)]
pub struct RequestOptions {
    pub signal: Option<CancellationToken>,
    pub timeout_ms: Option<u64>,
    pub deferrable: Option<bool>,
    pub transient: Option<bool>,
    pub audience: Option<Audience>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum UiRequestResult {
    Answered { answer: UiFormAnswer },
    Deferred { interaction_id: String },
    Cancelled { reason: CancelReason },
}
pub struct ActionContext {
    pub request_id: String,
    pub signal: CancellationToken,
}
pub type OnAction =
    Arc<dyn Fn(UiActionRequest, ActionContext) -> BoxFuture<'static, Result<()>> + Send + Sync>;
#[derive(Default)]
pub struct PresentOptions {
    pub signal: Option<CancellationToken>,
    pub on_action: Option<OnAction>,
}
#[async_trait]
pub trait ElementHandle: Send + Sync {
    async fn update(&self, element: UiActionSource) -> Result<()>;
    async fn close(&self) -> Result<()>;
}
#[async_trait]
pub trait ExtensionUi: Send + Sync {
    fn can_request(&self, form: &UiForm, audience: Option<Audience>) -> bool;
    async fn notify(&self, level: UiStatusSeverity, text: &str) -> Result<()>;
    async fn status(&self, item: UiStatus) -> Result<()>;
    async fn remove_status(&self, id: &str) -> Result<()>;
    async fn request(&self, form: UiForm, options: RequestOptions) -> Result<UiRequestResult>;
    async fn present(
        &self,
        element: UiActionSource,
        options: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>>;
}
pub struct UnavailableUi;
fn unavailable<T>() -> Result<T> {
    Err("Extension UI is unavailable in this host.".into())
}
#[async_trait]
impl ExtensionUi for UnavailableUi {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, _: UiStatusSeverity, _: &str) -> Result<()> {
        unavailable()
    }
    async fn status(&self, _: UiStatus) -> Result<()> {
        unavailable()
    }
    async fn remove_status(&self, _: &str) -> Result<()> {
        unavailable()
    }
    async fn request(&self, _: UiForm, o: RequestOptions) -> Result<UiRequestResult> {
        Ok(UiRequestResult::Cancelled {
            reason: if o.signal.is_some_and(|s| s.is_cancelled()) {
                CancelReason::Abort
            } else {
                CancelReason::Unsupported
            },
        })
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        unavailable()
    }
}
