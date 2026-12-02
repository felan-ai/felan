use std::collections::{HashMap, HashSet};

use felan_agent::CancellationToken;
use felan_extension::services::{HistoryPage, PageOptions, Revision, SessionsHistory};
use futures::{StreamExt, stream};
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use crate::{
    checkpoint::create_session_checkpoint,
    contracts::SessionCheckpoint,
    input_materializer::{
        MaterializeMemoryInputDeltaOptions, MemoryInputMaterializationResult,
        materialize_memory_input_delta,
    },
};

const PAGE_ENTRIES: u32 = 256;

pub async fn read_memory_session_checkpoint(
    sessions: &dyn SessionsHistory,
    session_id: &str,
    signal: Option<&CancellationToken>,
) -> Result<SessionCheckpoint, String> {
    let first = history(sessions, session_id, None, None, signal).await?;
    let at = first.at;
    let mut entries = first.entries;
    let mut cursors = HashSet::new();
    let mut cursor = first.next_cursor;
    while let Some(next) = cursor.take() {
        check_cancelled(signal)?;
        check_cursor(&mut cursors, &next)?;
        let page = history(sessions, session_id, Some(&at), Some(next), signal).await?;
        entries.extend(page.entries);
        cursor = page.next_cursor;
    }
    let by_id: HashMap<_, _> = entries
        .iter()
        .filter_map(|entry| Some((entry["id"].as_str()?, entry)))
        .collect();
    let mut branch = Vec::new();
    let mut visited = HashSet::new();
    let mut id = at.branch.as_deref();
    while let Some(current) = id {
        if !visited.insert(current) {
            return Err("Memory history branch is incomplete".into());
        }
        let entry = *by_id
            .get(current)
            .ok_or("Memory history branch is incomplete")?;
        branch.push(entry);
        id = entry["parentId"].as_str();
    }
    create_session_checkpoint(
        session_id,
        Some(session_id),
        at.branch.as_deref(),
        branch.into_iter().rev(),
    )
    .ok_or_else(|| "Memory history checkpoint is unavailable".into())
}

pub struct MaterializeMemorySessionCheckpointOptions<'a> {
    pub sessions: &'a dyn SessionsHistory,
    pub checkpoint: &'a SessionCheckpoint,
    pub previous_checkpoint: Option<&'a SessionCheckpoint>,
    pub max_output_bytes: Option<usize>,
    pub signal: Option<&'a CancellationToken>,
}

pub async fn materialize_memory_session_checkpoint(
    options: MaterializeMemorySessionCheckpointOptions<'_>,
) -> MemoryInputMaterializationResult {
    let pin = OnceCell::new();
    let sessions = options.sessions;
    let id = options.checkpoint.session_id.as_str();
    let signal = options.signal;
    let lines = || {
        stream::try_unfold(
            HistoryLines {
                sessions,
                id,
                signal,
                pin: &pin,
                at: None,
                cursor: None,
                cursors: HashSet::new(),
                entries: Vec::new().into_iter(),
                found_current_leaf: false,
                last_page: false,
            },
            HistoryLines::next,
        )
        .boxed()
    };
    materialize_memory_input_delta(MaterializeMemoryInputDeltaOptions {
        checkpoint: options.checkpoint,
        previous_checkpoint: options.previous_checkpoint,
        max_output_bytes: options.max_output_bytes,
        lines: &lines,
        signal,
    })
    .await
}

struct HistoryLines<'a> {
    sessions: &'a dyn SessionsHistory,
    id: &'a str,
    signal: Option<&'a CancellationToken>,
    pin: &'a OnceCell<Result<Revision, String>>,
    at: Option<&'a Revision>,
    cursor: Option<String>,
    cursors: HashSet<String>,
    entries: std::vec::IntoIter<Value>,
    found_current_leaf: bool,
    last_page: bool,
}

impl HistoryLines<'_> {
    async fn next(mut self) -> Result<Option<(String, Self)>, String> {
        let Some(at) = self.at else {
            let at = self
                .pin
                .get_or_init(|| async {
                    let at = self
                        .sessions
                        .checkpoint(self.id, self.signal)
                        .await
                        .map_err(|error| error.message)?
                        .at;
                    if at.session_id != self.id
                        || at.revision.is_empty()
                        || at.branch.as_deref() == Some("")
                    {
                        return Err("Memory history checkpoint is unavailable".into());
                    }
                    Ok(at)
                })
                .await
                .as_ref()
                .map_err(Clone::clone)?;
            self.at = Some(at);
            self.found_current_leaf = at.branch.is_none();
            return Ok(Some((
                felan_json::to_string(&json!({"type":"session", "id":at.session_id})),
                self,
            )));
        };
        loop {
            if let Some(entry) = self.entries.next() {
                if at.branch.is_some() && entry["id"].as_str() == at.branch.as_deref() {
                    self.found_current_leaf = true;
                }
                return Ok(Some((felan_json::to_string(&entry), self)));
            }
            if let Some(next) = &self.cursor {
                check_cursor(&mut self.cursors, next)?;
            }
            if self.last_page {
                return if self.found_current_leaf {
                    Ok(None)
                } else {
                    Err("Memory history is incomplete".into())
                };
            }
            check_cancelled(self.signal)?;
            let page = history(
                self.sessions,
                self.id,
                Some(at),
                self.cursor.take(),
                self.signal,
            )
            .await?;
            self.entries = page.entries.into_iter();
            self.cursor = page.next_cursor;
            self.last_page = self.cursor.is_none();
        }
    }
}

async fn history(
    sessions: &dyn SessionsHistory,
    id: &str,
    at: Option<&Revision>,
    cursor: Option<String>,
    signal: Option<&CancellationToken>,
) -> Result<HistoryPage, String> {
    let page = sessions
        .history(
            id,
            at,
            PageOptions {
                cursor,
                limit: Some(PAGE_ENTRIES),
                signal: signal.cloned(),
            },
        )
        .await
        .map_err(|error| error.message)?;
    if let Some(at) = at
        && (page.at.session_id != at.session_id
            || page.at.revision != at.revision
            || page.at.branch != at.branch)
    {
        return Err("Memory history revision changed".into());
    }
    Ok(page)
}

fn check_cancelled(signal: Option<&CancellationToken>) -> Result<(), String> {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        return Err("This operation was aborted".into());
    }
    Ok(())
}

fn check_cursor(seen: &mut HashSet<String>, next: &str) -> Result<(), String> {
    if next.is_empty() || !seen.insert(next.into()) {
        return Err("Memory history cursor is invalid".into());
    }
    Ok(())
}
