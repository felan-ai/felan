use crate::{Error, Result, provider::ServicePort};
use async_trait::async_trait;
use felan_models::CancellationToken;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) struct SessionServices {
    pub session: String,
}
#[async_trait]
impl ServicePort for SessionServices {
    async fn call(&self, op: &str, _: Value, _: CancellationToken) -> Result<Value> {
        match op {
            "current" => Ok(json!({"id":self.session,"root":self.session})),
            _ => Err(Error::new(
                "unsupported",
                "Session operation or format is unsupported.",
            )),
        }
    }
}
pub(crate) struct Unavailable;
#[async_trait]
impl ServicePort for Unavailable {
    async fn call(&self, _: &str, _: Value, _: CancellationToken) -> Result<Value> {
        Err(Error::new(
            "unavailable",
            "Operation unavailable or rejected.",
        ))
    }
}
pub(crate) fn ports(id: &str) -> indexmap::IndexMap<String, Arc<dyn ServicePort>> {
    [
        (
            "felan.sessions@1".into(),
            Arc::new(SessionServices { session: id.into() }) as Arc<dyn ServicePort>,
        ),
        (
            "felan.browser.authorization@1".into(),
            Arc::new(Unavailable),
        ),
    ]
    .into()
}

pub(crate) struct OpeningActions {
    pub handle: felan_engine::SessionHandle,
    pub registering: std::sync::atomic::AtomicBool,
}
#[async_trait]
impl felan_extension::HostActions for OpeningActions {
    fn context(&self) -> felan_extension::ExtensionContext {
        self.handle.context()
    }
    fn send_message(
        &self,
        m: felan_extension::hooks::CustomMessage,
        o: felan_extension::MessageOptions,
    ) -> felan_extension::Result<()> {
        self.handle.send_message(m, o)
    }
    fn get_active_tools(&self) -> felan_extension::Result<Vec<String>> {
        self.handle.get_active_tools()
    }
    fn set_active_tools(&self, n: Vec<String>) -> felan_extension::Result<()> {
        self.handle.set_active_tools(n)
    }
    fn refresh_tools(&self) -> felan_extension::Result<()> {
        if self.registering.load(std::sync::atomic::Ordering::Acquire) {
            Ok(())
        } else {
            self.handle.refresh_tools()
        }
    }
    async fn set_model(&self, m: felan_models::Model, u: bool) -> felan_extension::Result<bool> {
        self.handle.set_model(m, u).await
    }
    fn set_thinking_level(&self, v: &str, u: bool) -> felan_extension::Result<()> {
        self.handle.set_thinking_level(v, u)
    }
}
