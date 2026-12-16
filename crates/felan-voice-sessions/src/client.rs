use crate::{
    ToolError, cancelled,
    text::{excerpt, question_text, session_title},
};
use async_trait::async_trait;
use felan_client::{AttachOptions, RequestOptions, SessionClient, reducer::SessionStatus};
use felan_protocol::{JsonValue as Value, Operation};
use felan_voice_protocol::{Cancellation, VoiceSessionState, VoiceSessionSummary};
use indexmap::IndexSet;
use serde_json::json;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Attachment {
    pub live: bool,
    pub snapshot: Option<Arc<Value>>,
}
#[async_trait]
pub trait SessionIo: Send + Sync {
    async fn request(
        &self,
        op: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Arc<Value>, ToolError>;
    async fn attach(&self, session: &str) -> Result<Arc<Value>, ToolError>;
    async fn detach(&self, session: &str) -> Result<Arc<Value>, ToolError>;
    fn snapshot(&self, session: &str) -> Option<Attachment>;
}
pub struct ClientIo(pub SessionClient);
#[async_trait]
impl SessionIo for ClientIo {
    async fn request(
        &self,
        op: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Arc<Value>, ToolError> {
        let op: Operation =
            serde_json::from_value(json!(op)).map_err(|_| ToolError::transport())?;
        self.0
            .request(
                op,
                params,
                RequestOptions {
                    session: session.map(str::to_owned),
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| ToolError::transport())
    }
    async fn attach(&self, session: &str) -> Result<Arc<Value>, ToolError> {
        self.0
            .attach(session, AttachOptions::default())
            .await
            .map_err(|_| ToolError::transport())
    }
    async fn detach(&self, session: &str) -> Result<Arc<Value>, ToolError> {
        self.0
            .detach(session)
            .await
            .map_err(|_| ToolError::transport())
    }
    fn snapshot(&self, session: &str) -> Option<Attachment> {
        self.0.with_attachment(session, |a| {
            a.map(|a| Attachment {
                live: a.state.status == SessionStatus::Live,
                snapshot: a.state.snapshot.clone().map(Arc::new),
            })
        })
    }
}
pub fn accepted(reply: &Value) -> Result<&Value, ToolError> {
    if reply["outcome"] == "accepted" {
        Ok(&reply["result"])
    } else {
        let message = excerpt(reply["error"]["message"].as_str().unwrap_or_default(), 240);
        Err(ToolError::new(if message.is_empty() {
            "Daemon request failed.".into()
        } else {
            message
        }))
    }
}
pub fn voice_state(run: &Value) -> VoiceSessionState {
    match run["state"].as_str() {
        Some("waiting") => VoiceSessionState::Waiting,
        Some("running" | "cancelling") => VoiceSessionState::Working,
        _ => VoiceSessionState::Idle,
    }
}
pub fn active(run: &Value) -> bool {
    voice_state(run) != VoiceSessionState::Idle
}
pub fn pending_questions(snapshot: &Value) -> Vec<&Value> {
    crate::array(&snapshot["interactions"])
        .iter()
        .filter(|i| {
            i["scope"]["kind"] == "session"
                && i["scope"]["session"] == snapshot["session"]
                && matches!(i["state"].as_str(), Some("waiting" | "deferred"))
        })
        .collect()
}
pub fn summarize(entry: &Value, snapshot: Option<&Value>) -> VoiceSessionSummary {
    let questions = snapshot.map(pending_questions).unwrap_or_default();
    let state = if questions.is_empty() {
        voice_state(snapshot.map(|s| &s["run"]).unwrap_or(&entry["run"]))
    } else {
        VoiceSessionState::Waiting
    };
    let detail = if questions.len() > 1 {
        "Multiple questions are waiting. Open Felan to answer them.".into()
    } else if let Some(q) = questions.first() {
        excerpt(&question_text(q), 180)
    } else if state == VoiceSessionState::Waiting {
        "Waiting for input.".into()
    } else if entry["run"]["state"] == "interrupted" {
        "Run interrupted.".into()
    } else {
        excerpt(crate::string(&entry["preview"]), 160)
    };
    VoiceSessionSummary {
        session: crate::string(&entry["session"]).into(),
        title: session_title(crate::string(
            snapshot.map(|s| &s["title"]).unwrap_or(&entry["title"]),
        )),
        state,
        detail: (!detail.is_empty()).then_some(detail),
    }
}
pub async fn list_recent(
    io: &dyn SessionIo,
    pages: usize,
    cancel: &Cancellation,
) -> Result<Vec<Value>, ToolError> {
    let mut entries = indexmap::IndexMap::new();
    let mut cursors = IndexSet::new();
    let mut cursor = None;
    for _ in 0..pages {
        cancelled(cancel)?;
        let mut params = json!({"limit":50});
        if let Some(c) = &cursor {
            params["cursor"] = json!(c);
        }
        let reply = io.request("sessions.list", params, None).await?;
        let result = accepted(&reply)?;
        cancelled(cancel)?;
        for entry in crate::array(&result["entries"]) {
            if entry["parent"].is_null() {
                entries
                    .entry(crate::string(&entry["session"]).to_owned())
                    .or_insert_with(|| entry.clone());
            }
        }
        cursor = result["cursor"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if cursor.as_ref().is_none_or(|c| !cursors.insert(c.clone())) {
            break;
        }
    }
    let mut entries: Vec<_> = entries.into_values().collect();
    entries.sort_by(|a, b| {
        b["lastActivity"]
            .as_f64()
            .unwrap_or(0.)
            .total_cmp(&a["lastActivity"].as_f64().unwrap_or(0.))
            .then_with(|| {
                crate::text::compare_ids(crate::string(&a["session"]), crate::string(&b["session"]))
            })
    });
    Ok(entries)
}
pub const MAX_ATTACHMENTS: usize = 8;
#[derive(Default)]
pub struct Attachments {
    owned: IndexSet<String>,
}
impl Attachments {
    pub fn ids(&self) -> Vec<String> {
        self.owned.iter().cloned().collect()
    }
    pub fn read(io: &dyn SessionIo, session: &str) -> Option<Arc<Value>> {
        io.snapshot(session)
            .filter(|a| a.live)
            .and_then(|a| a.snapshot)
    }
    pub async fn attach(
        &mut self,
        io: &dyn SessionIo,
        session: &str,
    ) -> Result<Arc<Value>, ToolError> {
        if let Some(existing) = io.snapshot(session) {
            return existing.snapshot.filter(|_| existing.live).ok_or_else(|| {
                ToolError::new("Session connection is recovering. Try again once it reconnects.")
            });
        }
        self.owned.shift_remove(session);
        if self.owned.len() >= MAX_ATTACHMENTS
            && let Some(id) = self.owned.first().cloned()
        {
            self.detach(io, &id).await;
        }
        self.owned.insert(session.into());
        let result = io
            .attach(session)
            .await
            .and_then(|r| accepted(&r).map(|r| Arc::new(r["snapshot"].clone())));
        if result.is_err() {
            self.detach(io, session).await;
        }
        result
    }
    pub async fn detach(&mut self, io: &dyn SessionIo, session: &str) {
        if self.owned.shift_remove(session) && io.snapshot(session).is_some() {
            let _ = io.detach(session).await;
        }
    }
}
