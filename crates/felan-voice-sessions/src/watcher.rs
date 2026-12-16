use crate::{
    ToolError, array, cancelled,
    client::{self, Attachments, SessionIo, active, pending_questions},
    string,
    text::{message_text, question_text, session_title},
};
use felan_voice_protocol::{
    Cancellation, VoiceAnnouncement, VoiceAnnouncementKind, VoiceProgress, VoiceSessionSummary,
};
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::sync::Arc;

fn latest_assistant(snapshot: Option<&Value>) -> Option<&Value> {
    for message in snapshot
        .map(|s| array(&s["history"]["entries"]))
        .unwrap_or_default()
        .iter()
        .rev()
    {
        if message["role"] == "assistant" {
            return Some(message);
        }
        if message["role"] == "user" {
            break;
        }
    }
    None
}
fn stop_reason(message: Option<&Value>) -> Option<String> {
    let display = felan_protocol::wire::read_message_display(&message?["details"]).ok()??;
    (display["kind"] == "assistant").then(|| string(&display["stopReason"]).to_owned())
}
fn has_run_error(snapshot: Option<&Value>) -> Option<bool> {
    snapshot.map(|s| {
        array(&s["presentation"])
            .iter()
            .any(|i| i["kind"] == "notification" && i["id"] == "run-error" && i["level"] == "error")
    })
}
#[derive(Clone)]
struct ObservedRun {
    run: Value,
    exclude_assistant: Option<String>,
    error_notice: Option<bool>,
}
#[derive(Default)]
pub struct SessionWatcher {
    previous: IndexMap<String, ObservedRun>,
    announced: IndexSet<String>,
    relayed: IndexSet<String>,
    started_at: f64,
    sampled: bool,
}
#[derive(Debug, Default, serde::Serialize)]
pub struct PollUpdate {
    pub sessions: Vec<VoiceSessionSummary>,
    pub announcements: Vec<VoiceAnnouncement>,
    pub progress: Vec<VoiceProgress>,
}
impl SessionWatcher {
    pub fn reset(&mut self, now_ms: f64) {
        self.previous.clear();
        self.started_at = now_ms;
        self.sampled = false;
    }
    pub fn delivered(&mut self, id: &str) {
        self.announced.insert(id.into());
    }
    pub fn run_started(&mut self, snapshot: &Value, id: &str) {
        self.previous.insert(
            string(&snapshot["session"]).into(),
            ObservedRun {
                run: json!({"id":id,"state":"running"}),
                exclude_assistant: latest_assistant(Some(snapshot))
                    .map(|m| string(&m["entryId"]).into()),
                error_notice: has_run_error(Some(snapshot)),
            },
        );
    }
    pub fn keep(&self, io: &dyn SessionIo, session: &str) -> bool {
        Attachments::read(io, session)
            .is_some_and(|s| active(&s["run"]) || !pending_questions(&s).is_empty())
            || self.previous.get(session).is_some_and(|r| active(&r.run))
    }
    pub async fn poll(
        &mut self,
        io: &dyn SessionIo,
        attachments: &mut Attachments,
        focus: Option<&str>,
        cancel: &Cancellation,
    ) -> Result<PollUpdate, ToolError> {
        let mut rows: IndexMap<String, Value> = client::list_recent(io, 2, cancel)
            .await?
            .into_iter()
            .map(|r| (string(&r["session"]).into(), r))
            .collect();
        let mut snapshots: IndexMap<String, Arc<Value>> = IndexMap::new();
        for id in attachments.ids() {
            if let Some(live) = Attachments::read(io, &id) {
                snapshots.insert(id.clone(), live.clone());
                rows.entry(id).or_insert_with(|| {
                    let mut r = (*live).clone();
                    r["lastActivity"] = json!(0);
                    r
                });
            }
        }
        fn live_at_least<'a>(
            snapshots: &'a IndexMap<String, Arc<Value>>,
            row: &Value,
        ) -> Option<&'a Value> {
            snapshots
                .get(string(&row["session"]))
                .filter(|s| {
                    s["revision"].as_f64().unwrap_or(0.) >= row["revision"].as_f64().unwrap_or(0.)
                })
                .map(AsRef::as_ref)
        }
        for id in attachments.ids() {
            let row = rows.get(&id);
            let live = row.and_then(|r| live_at_least(&snapshots, r));
            if row.is_none_or(|r| !active(&r["run"]))
                && !live.is_some_and(|s| active(&s["run"]) || !pending_questions(s).is_empty())
            {
                attachments.detach(io, &id).await;
            }
        }
        let mut candidates: Vec<_> = rows
            .values()
            .filter(|r| active(&r["run"]) && !snapshots.contains_key(string(&r["session"])))
            .collect();
        candidates.sort_by_key(|r| Some(string(&r["session"])) != focus);
        let slots = client::MAX_ATTACHMENTS.saturating_sub(attachments.ids().len());
        for row in candidates.into_iter().take(slots) {
            cancelled(cancel)?;
            let id = string(&row["session"]);
            if let Ok(snapshot) = attachments.attach(io, id).await {
                snapshots.insert(id.into(), snapshot);
            }
        }
        cancelled(cancel)?;
        let mut update = PollUpdate::default();
        let mut next = IndexMap::new();
        for row in rows.values() {
            let live = live_at_least(&snapshots, row);
            let run = live.map(|s| &s["run"]).unwrap_or(&row["run"]);
            let session = string(&row["session"]);
            let title = session_title(string(live.map(|s| &s["title"]).unwrap_or(&row["title"])));
            update.sessions.push(client::summarize(row, live));
            for question in live.map(pending_questions).unwrap_or_default() {
                if question["createdAt"].as_f64().unwrap_or(0.) <= self.started_at {
                    continue;
                }
                let id = format!("{session}:question:{}", string(&question["id"]));
                if self.announced.insert(id.clone()) {
                    update.announcements.push(VoiceAnnouncement {
                        id,
                        session: session.into(),
                        title: title.clone(),
                        kind: VoiceAnnouncementKind::Question,
                        text: question_text(question),
                    });
                }
            }
            let previous = self.previous.get(session);
            if let Some(live) = live.filter(|s| active(&s["run"])) {
                for message in array(&live["history"]["entries"]).iter().rev() {
                    if message["role"] == "user" {
                        break;
                    }
                    if message["role"] != "assistant"
                        || previous.and_then(|p| p.exclude_assistant.as_deref())
                            == message["entryId"].as_str()
                        || stop_reason(Some(message)).as_deref() != Some("toolUse")
                    {
                        continue;
                    }
                    let id = format!("{session}:progress:{}", string(&message["entryId"]));
                    if self.relayed.contains(&id) {
                        break;
                    }
                    let text = message_text(message, 400);
                    if text.is_empty() {
                        continue;
                    }
                    self.relayed.insert(id.clone());
                    if self.relayed.len() > 512 {
                        self.relayed.shift_remove_index(0);
                    }
                    update.progress.push(VoiceProgress {
                        id,
                        session: session.into(),
                        text,
                    });
                    break;
                }
            }
            let fallback = ObservedRun {
                run: row["run"].clone(),
                exclude_assistant: None,
                error_notice: None,
            };
            let prior = previous
                .filter(|p| active(&p.run))
                .or_else(|| (self.sampled && active(&row["run"])).then_some(&fallback));
            if let Some(prior) = prior.filter(|p| {
                !active(run)
                    && (p.run["id"].is_null() || run["id"].is_null() || run["id"] == p.run["id"])
            }) {
                let current = latest_assistant(live)
                    .filter(|a| Some(string(&a["entryId"])) != prior.exclude_assistant.as_deref());
                let reason = stop_reason(current);
                let stopped = run["state"] == "interrupted"
                    || prior.run["state"] == "cancelling"
                    || reason.as_deref() == Some("aborted");
                let failed = stopped
                    || matches!(reason.as_deref(), Some("error" | "length"))
                    || has_run_error(live) == Some(true) && prior.error_notice == Some(false);
                let outcome = if stopped {
                    "Run interrupted."
                } else if reason.as_deref() == Some("length") {
                    "Model response was cut short."
                } else if failed {
                    "Run failed."
                } else {
                    "Run finished."
                };
                let result = current.map(|m| message_text(m, 600)).unwrap_or_default();
                let run_id = run
                    .get("id")
                    .or_else(|| prior.run.get("id"))
                    .or_else(|| live.and_then(|s| s.get("revision")))
                    .unwrap_or(&row["revision"]);
                let run_id = run_id
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| run_id.to_string());
                let id = format!("{session}:run:{run_id}");
                if self.announced.insert(id.clone()) {
                    update.announcements.push(VoiceAnnouncement {
                        id,
                        session: session.into(),
                        title,
                        kind: if failed {
                            VoiceAnnouncementKind::Failed
                        } else {
                            VoiceAnnouncementKind::Finished
                        },
                        text: if result.is_empty() {
                            outcome.into()
                        } else {
                            format!("{outcome} {result}")
                        },
                    });
                }
            }
            if active(run) {
                let same = previous.is_some_and(|p| p.run["id"] == run["id"]);
                next.insert(
                    session.into(),
                    ObservedRun {
                        run: run.clone(),
                        exclude_assistant: previous
                            .filter(|_| same)
                            .and_then(|p| p.exclude_assistant.clone()),
                        error_notice: previous
                            .filter(|_| same)
                            .and_then(|p| p.error_notice)
                            .or_else(|| has_run_error(live)),
                    },
                );
            }
        }
        self.previous = next;
        self.sampled = true;
        for id in attachments.ids() {
            if !self.keep(io, &id) {
                attachments.detach(io, &id).await;
            }
        }
        Ok(update)
    }
}
