mod size;

use std::borrow::Borrow;

use felan_protocol::{limits, wire};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Error, Result};

pub(crate) const MAX_RECOVERIES: u8 = 3;
const MAX_BUFFERED_EVENTS: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    AwaitingSnapshot,
    Live,
    Recovering,
    Blocked,
    Disconnected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryCause {
    RevisionGap,
    StreamMismatch,
    StreamGap,
    StreamLimit,
    PresentationConflict,
    StateSizeLimit,
    BufferOverflow,
    StaleSnapshot,
    DaemonResync,
    InvalidUpdate,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    pub session: String,
    pub snapshot_bytes: usize,
    pub status: SessionStatus,
    pub buffered: Vec<Value>,
    pub buffered_bytes: usize,
    pub buffer_generation: u64,
    pub discarded_revision: u64,
    pub recovery_attempts: u8,
    pub recovered_streams: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_cause: Option<RecoveryCause>,
}

pub enum SessionAction {
    Snapshot {
        snapshot: Value,
        buffer_generation: u64,
    },
    Update(Value),
    RecoveryStarted,
    Resync {
        cause: RecoveryCause,
        discarded_revision: Option<u64>,
    },
    Disconnected,
}

impl SessionState {
    pub fn new(session: impl Into<String>) -> Self {
        Self {
            session: session.into(),
            snapshot: None,
            snapshot_bytes: 0,
            status: SessionStatus::AwaitingSnapshot,
            buffered: Vec::new(),
            buffered_bytes: 0,
            buffer_generation: 0,
            discarded_revision: 0,
            recovery_attempts: 0,
            recovery_cause: None,
            recovered_streams: Vec::new(),
        }
    }

    pub fn reduce(&mut self, action: SessionAction) -> Result<()> {
        match action {
            SessionAction::Disconnected => {
                self.status = SessionStatus::Disconnected;
                self.buffered.clear();
                self.buffered_bytes = 0;
            }
            SessionAction::Resync {
                cause,
                discarded_revision,
            } => {
                self.resync(cause);
                if let Some(rev) = discarded_revision {
                    self.buffer_generation += 1;
                    self.discarded_revision = self.discarded_revision.max(rev);
                }
            }
            SessionAction::RecoveryStarted => {
                if self.recovery_attempts >= MAX_RECOVERIES {
                    self.status = SessionStatus::Blocked;
                }
                self.recovery_attempts += 1;
            }
            SessionAction::Snapshot {
                snapshot,
                buffer_generation,
            } => {
                if snapshot["session"] != self.session {
                    return Err(Error::new("invalid_update", "Snapshot session mismatch"));
                }
                if self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| counter(&snapshot["revision"]) < counter(&s["revision"]))
                {
                    self.resync(RecoveryCause::StaleSnapshot);
                    return Ok(());
                }
                let size = byte_len(&snapshot);
                if size > limits::PAGE_BYTES {
                    self.resync(RecoveryCause::StateSizeLimit);
                    return Ok(());
                }
                self.snapshot = Some(snapshot);
                self.snapshot_bytes = size;
                self.status = SessionStatus::Live;
                self.buffered_bytes = 0;
                for update in std::mem::take(&mut self.buffered) {
                    self.apply(update)?;
                }
                if buffer_generation != self.buffer_generation
                    || self
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| counter(&s["revision"]) < self.discarded_revision)
                {
                    self.resync(RecoveryCause::StaleSnapshot);
                }
            }
            SessionAction::Update(update) => self.apply(update)?,
        }
        Ok(())
    }

    fn resync(&mut self, cause: RecoveryCause) {
        self.status = if self.recovery_attempts >= MAX_RECOVERIES {
            SessionStatus::Blocked
        } else {
            SessionStatus::Recovering
        };
        self.recovery_cause = Some(cause);
    }

    fn buffer(&mut self, update: Value, cause: Option<RecoveryCause>) {
        let size = byte_len(&update);
        if self.buffered.len() >= MAX_BUFFERED_EVENTS
            || self.buffered_bytes + size > limits::UNSENT_BYTES
        {
            self.discarded_revision = self
                .buffered
                .iter()
                .chain([&update])
                .map(|v| counter(&v["rev"]))
                .fold(self.discarded_revision, u64::max);
            self.buffered.clear();
            self.buffered_bytes = 0;
            self.buffer_generation += 1;
            self.resync(RecoveryCause::BufferOverflow);
            return;
        }
        if self.status != SessionStatus::AwaitingSnapshot {
            self.status = SessionStatus::Recovering;
        }
        if cause.is_some() {
            self.recovery_cause = cause;
        }
        self.buffered.push(update);
        self.buffered_bytes += size;
    }

    fn apply(&mut self, update: Value) -> Result<()> {
        if update["session"] != self.session
            || matches!(
                self.status,
                SessionStatus::Blocked | SessionStatus::Disconnected
            )
        {
            return Ok(());
        }
        let Some(snapshot) = self
            .snapshot
            .as_mut()
            .filter(|_| self.status == SessionStatus::Live)
        else {
            self.buffer(update, None);
            return Ok(());
        };
        let change = update.get("change");
        let stream_action = if let Some(change) = change {
            match wire::classify_revision(&snapshot["revision"], &update["rev"])? {
                "duplicate" => return Ok(()),
                "gap" => {
                    self.buffer(update, Some(RecoveryCause::RevisionGap));
                    return Ok(());
                }
                _ => {}
            }
            let new = &change["presentation"];
            if change["type"] == "presentation.updated"
                && matches!(
                    new["kind"].as_str(),
                    Some("status" | "progress" | "document" | "view")
                )
                && items(&snapshot["presentation"]).iter().any(|old| {
                    old["id"] == new["id"]
                        && (old["kind"] != new["kind"]
                            || old["revision"]
                                .as_u64()
                                .zip(new["revision"].as_u64())
                                .is_some_and(|(a, b)| b <= a))
                })
            {
                self.buffer(update, Some(RecoveryCause::PresentationConflict));
                return Ok(());
            }
            None
        } else {
            let stream = &update["stream"];
            let active = items(&snapshot["activeStreams"]);
            let complete = items(&snapshot["completionOnlyStreams"]);
            let position = active.iter().position(|v| v["id"] == stream["id"]);
            let prefix = position.map(|i| &active[i]);
            let mode = if items(&snapshot["history"]["entries"])
                .iter()
                .any(|v| v["id"] == stream["message"])
            {
                "completed"
            } else if complete.iter().any(|v| v["id"] == stream["id"]) {
                "completion_only"
            } else {
                "active"
            };
            let action = wire::classify_text_delta(prefix, &update, Some(mode))?;
            if matches!(action, "ignore" | "duplicate") {
                return Ok(());
            }
            if active
                .iter()
                .chain(complete)
                .any(|s| s["message"] != stream["message"])
                || prefix.is_some_and(|p| p["kind"] != stream["kind"])
            {
                self.buffer(update, Some(RecoveryCause::StreamMismatch));
                return Ok(());
            }
            if action == "gap" {
                let id = string(&stream["id"]);
                if !self.recovered_streams.iter().any(|s| s == id) {
                    self.recovered_streams.push(id.into());
                    self.buffer(update, Some(RecoveryCause::StreamGap));
                    return Ok(());
                }
                Some(StreamAction::CompletionOnly)
            } else {
                let append = action == "append";
                let delta_bytes = string(&update["text"]).len();
                let previous_bytes = prefix.map_or(0, |p| string(&p["text"]).len());
                let text_bytes = if append { previous_bytes } else { 0 } + delta_bytes;
                let total_bytes = active
                    .iter()
                    .map(|s| string(&s["text"]).len())
                    .sum::<usize>()
                    - previous_bytes
                    + text_bytes;
                if active.len() + complete.len() + usize::from(position.is_none())
                    > limits::ACTIVE_STREAMS
                    || text_bytes > limits::ACTIVE_STREAM_BYTES
                    || total_bytes > limits::ACTIVE_STREAMS_BYTES
                {
                    self.buffer(update, Some(RecoveryCause::StreamLimit));
                    return Ok(());
                }
                Some(StreamAction::Text { position, append })
            }
        };
        let mut size = self.snapshot_bytes + byte_len(change.unwrap_or(&update));
        if size > limits::PAGE_BYTES {
            size = size::after_update(snapshot, &update, stream_action);
            if size > limits::PAGE_BYTES {
                self.buffer(update, Some(RecoveryCause::StateSizeLimit));
                return Ok(());
            }
        }
        apply_live(snapshot, update, stream_action);
        self.snapshot_bytes = size;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum StreamAction {
    CompletionOnly,
    Text {
        position: Option<usize>,
        append: bool,
    },
}

pub(crate) fn counter(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_f64().map(|n| n as u64))
        .unwrap_or_default()
}
pub(crate) fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(crate) fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
pub(crate) fn byte_len(v: &Value) -> usize {
    felan_json::encoded_len(v)
}

fn list(v: &mut Value) -> &mut Vec<Value> {
    v.as_array_mut()
        .expect("The protocol supplies a snapshot list.")
}

fn upsert<T: Borrow<Value>>(list: &mut Vec<T>, value: T, key: &str) {
    if let Some(index) = list
        .iter()
        .position(|item| item.borrow()[key] == value.borrow()[key])
    {
        list[index] = value;
    } else {
        list.push(value);
    }
}

fn completion_marker(stream: &Value, reason: &str) -> Value {
    json!({
        "message": stream["message"], "id": stream["id"], "kind": stream["kind"], "reason": reason
    })
}

fn completion_only(snapshot: &mut Value, stream: &Value, reason: &str) {
    list(&mut snapshot["activeStreams"]).retain(|item| item["id"] != stream["id"]);
    upsert(
        list(&mut snapshot["completionOnlyStreams"]),
        completion_marker(stream, reason),
        "id",
    );
}

fn trim<T: Borrow<Value>>(rows: &mut Vec<T>, key: &str) {
    let mut excess = rows.len().saturating_sub(limits::PAGE_ENTRIES);
    if excess == 0 {
        return;
    }
    rows.retain(|row| {
        let row = row.borrow();
        let active = if key == "children" {
            matches!(
                row["run"]["state"].as_str(),
                Some("running" | "waiting" | "cancelling")
            )
        } else {
            row["state"] == "running"
        };
        if !active && excess > 0 {
            excess -= 1;
            false
        } else {
            true
        }
    });
    rows.drain(..excess);
}

fn replacement_fields(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "run.updated" => &[("run", "run")],
        "queue.updated" => &[("queue", "queue")],
        "metadata.updated" => &[
            ("title", "title"),
            ("state", "state"),
            ("residency", "residency"),
        ],
        "model.updated" => &[("model", "model"), ("thinking", "thinking")],
        "branch.updated" => &[("branch", "branch")],
        "policy.updated" => &[("policy", "policy")],
        "executions.changed" => &[("executionsGeneration", "generation")],
        "catalog.updated" => &[("catalog", "catalog")],
        _ => &[],
    }
}

fn apply_live(snapshot: &mut Value, mut update: Value, stream_action: Option<StreamAction>) {
    if let Some(action) = stream_action {
        let mut stream = update["stream"].take();
        match action {
            StreamAction::CompletionOnly => completion_only(snapshot, &stream, "lost"),
            StreamAction::Text { position, append } => {
                let rows = list(&mut snapshot["activeStreams"]);
                let delta = match update["text"].take() {
                    Value::String(s) => s,
                    _ => String::new(),
                };
                let added = felan_protocol::code_point_length(&delta);
                let text = if let Some(i) = position.filter(|_| append) {
                    let mut text = match rows[i]["text"].take() {
                        Value::String(s) => s,
                        _ => String::new(),
                    };
                    text.push_str(&delta);
                    text
                } else {
                    delta
                };
                stream["offset"] = json!(counter(&stream["offset"]) + added as u64);
                stream["text"] = Value::String(text);
                if let Some(i) = position {
                    rows[i] = stream;
                } else {
                    rows.push(stream);
                }
            }
        }
        return;
    }
    let revision = update["rev"].take();
    let mut change = update["change"].take();
    snapshot["revision"] = revision.clone();
    snapshot["history"]["revision"] = revision.clone();
    let fields = replacement_fields(string(&change["type"]));
    for &(field, key) in fields {
        snapshot[field] = change[key].take();
    }
    match string(&change["type"]) {
        "message.completed" => {
            let message = change["message"].take();
            for k in ["activeStreams", "completionOnlyStreams"] {
                list(&mut snapshot[k]).retain(|item| item["message"] != message["id"]);
            }
            let entries = list(&mut snapshot["history"]["entries"]);
            upsert(entries, message, "id");
            entries.drain(..entries.len().saturating_sub(limits::PAGE_ENTRIES));
        }
        "tool.updated" => upsert(list(&mut snapshot["tools"]), change["tool"].take(), "id"),
        "interaction.requested" => upsert(
            list(&mut snapshot["interactions"]),
            change["interaction"].take(),
            "id",
        ),
        "interaction.resolved" => {
            list(&mut snapshot["interactions"]).retain(|i| i["id"] != change["interaction"]["id"])
        }
        "branch.updated" => {
            snapshot["history"] = change["history"].take();
            snapshot["history"]["revision"] = revision;
            list(&mut snapshot["activeStreams"]).clear();
            list(&mut snapshot["completionOnlyStreams"]).clear();
        }
        "child.updated" => upsert(
            list(&mut snapshot["children"]),
            change["child"].take(),
            "session",
        ),
        "process.updated" => {
            let process = change["process"].take();
            let processes = list(&mut snapshot["processes"]);
            processes.retain(|p| p["id"] != process["id"]);
            processes.push(process);
        }
        "presentation.updated" => upsert(
            list(&mut snapshot["presentation"]),
            change["presentation"].take(),
            "id",
        ),
        "presentation.removed" => {
            list(&mut snapshot["presentation"]).retain(|p| p["id"] != change["id"])
        }
        "stream.completion_only" => completion_only(
            snapshot,
            &change["stream"],
            string(&change["stream"]["reason"]),
        ),
        _ => {}
    }
    for key in ["tools", "processes", "children"] {
        trim(list(&mut snapshot[key]), key);
    }
}
