use crate::{Result, automation::Release};
use async_trait::async_trait;
use felan_agent::CancellationToken;
pub use felan_protocol::{
    InteractionCancellationReason as CancelReason, UiActionRequest, UiActionSource, UiFormAnswer,
    UiStatus, UiStatusSeverity,
};
use futures::future::BoxFuture;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::sync::Arc;

/// A validated form that keeps the key order its author wrote.
///
/// Frames and stored interactions carry the form in that order, and the typed model serializes in
/// declaration order, so the typed model alone cannot reproduce them.
#[derive(Clone, Debug, PartialEq)]
pub struct UiForm {
    wire: Value,
    typed: felan_protocol::UiForm,
}
impl UiForm {
    pub fn from_wire(wire: Value) -> serde_json::Result<Self> {
        let typed = serde_json::from_value(wire.clone())?;
        Ok(Self { wire, typed })
    }
    pub fn wire(&self) -> &Value {
        &self.wire
    }
}
impl std::ops::Deref for UiForm {
    type Target = felan_protocol::UiForm;
    fn deref(&self) -> &Self::Target {
        &self.typed
    }
}
impl Serialize for UiForm {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.wire.serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for UiForm {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        Self::from_wire(Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}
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
pub type UiRequestAnswer = BoxFuture<'static, Result<UiRequestResult>>;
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
    async fn update_wire(&self, element: Value) -> Result<()> {
        self.update(serde_json::from_value(element).map_err(|e| e.to_string())?)
            .await
    }
    async fn close(&self) -> Result<()>;
}
#[async_trait]
pub trait ExtensionUi: Send + Sync {
    fn can_request(&self, form: &UiForm, audience: Option<Audience>) -> bool;
    async fn notify(&self, level: UiStatusSeverity, text: &str) -> Result<()>;
    async fn status(&self, item: UiStatus) -> Result<()>;
    async fn remove_status(&self, id: &str) -> Result<()>;
    async fn request(&self, form: UiForm, options: RequestOptions) -> Result<UiRequestResult>;
    /// Returns after publication, with the answer available separately. Implementations that
    /// only support `request` wait for the answer before returning a completed future.
    async fn start_request(
        &self,
        form: UiForm,
        options: RequestOptions,
    ) -> Result<UiRequestAnswer> {
        let answer = self.request(form, options).await?;
        Ok(Box::pin(async move { Ok(answer) }))
    }
    async fn present(
        &self,
        element: UiActionSource,
        options: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>>;
    async fn present_wire(
        &self,
        element: Value,
        options: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        self.present(
            serde_json::from_value(element).map_err(|e| e.to_string())?,
            options,
        )
        .await
    }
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

pub enum Dialog {
    Select {
        title: String,
        choices: Vec<String>,
    },
    Confirm {
        title: String,
        message: String,
    },
    Input {
        title: String,
        placeholder: Option<String>,
    },
    Editor {
        title: String,
        initial_value: String,
    },
}
pub enum DialogAnswer {
    Choice(String),
    Confirmed(bool),
    Text(String),
}
pub enum WidgetPlacement {
    AboveEditor,
    BelowEditor,
}
pub enum PresentationChange<'a> {
    Notify(UiStatusSeverity, &'a str),
    Status(&'a str, Option<&'a str>),
    Widget(&'a str, Option<&'a [String]>, WidgetPlacement),
    Title(&'a str),
    WorkingMessage(Option<&'a str>),
    WorkingVisible(bool),
    ToolsExpanded(bool),
    WorkingIndicator,
    HiddenThinkingLabel,
}
#[async_trait]
pub trait ContextUi: Send + Sync {
    fn present(&self, change: PresentationChange<'_>) -> Result<()>;
    fn tools_expanded(&self) -> Result<bool>;
    /// Whether a connected client may answer this form for the audience.
    fn can_request_form(&self, _form: &UiForm, _audience: Audience) -> bool {
        false
    }
    /// Calls the listener whenever the set of connected clients changes. A requester that cancels
    /// its own signal there, because `can_request_form` turned false, ends its request at once.
    fn subscribe_clients(&self, _listener: Arc<dyn Fn() + Send + Sync>) -> Release {
        Box::new(|| {})
    }
    async fn request_form(&self, form: UiForm, options: RequestOptions) -> Result<UiRequestResult> {
        UnavailableUi.request(form, options).await
    }
    async fn dialog(&self, dialog: Dialog, options: RequestOptions)
    -> Result<Option<DialogAnswer>>;
    fn unsupported(&self, surface: &str) -> Result<()> {
        let message = format!("Extension UI {surface} is unsupported in daemon sessions.");
        self.present(PresentationChange::Notify(
            UiStatusSeverity::Warning,
            &message,
        ))?;
        Err(message)
    }
}
