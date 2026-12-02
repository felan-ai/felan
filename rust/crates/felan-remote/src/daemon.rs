use crate::Result;
use async_trait::async_trait;
use serde_json::{Value, json};

pub struct Admission {
    pub response: Value,
    /// Set only when the daemon closed admission *before* admitting this request.
    pub deferred: bool,
}

#[async_trait(?Send)]
pub trait Daemon {
    fn sessions(&self) -> Result<Vec<Value>>;
    fn metadata(&self, session: &str) -> Result<Option<Value>> {
        Ok(self
            .sessions()?
            .into_iter()
            .find(|row| row["id"] == session))
    }
    fn snapshot(&self, session: &str) -> Result<Option<Value>>;
    fn history(&self, session: &str, cursor: &str, revision: u64) -> Result<Value>;
    fn resources(&self, session: &str, root: &str) -> Result<Value>;
    fn retained(&self, request_id: &str) -> Result<bool>;
    async fn submit(&self, envelope: &Value, remote: &Value) -> Result<Admission>;
}

pub fn capabilities() -> Value {
    json!({"operations":["sessions.create","prompt","steer","follow_up","cancel","interaction.answer","set_model","set_thinking","command.invoke","compact"],"interactionKinds":felan_protocol::INTERACTION_KINDS,"features":["sessions.create.instructions","sessions.create.session-id"]})
}

pub enum Event {
    Projection(Value),
    Resident(String),
    Drain(bool),
    Share {
        session: String,
        enabled: bool,
    },
    ConfigureSharing {
        params: Value,
        reply: tokio::sync::oneshot::Sender<Result<()>>,
    },
}

pub trait Events {
    fn subscribe(&self) -> Result<tokio::sync::mpsc::Receiver<Event>>;
}
