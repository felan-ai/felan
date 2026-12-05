use crate::history::{PromptHistoryHost, PromptHistorySession, PromptHistorySessionReference};
use async_trait::async_trait;
use felan_extension::{
    Result,
    services::{HistoryScope, PageOptions, SessionsHistory, history_limits},
};
use std::{collections::HashSet, sync::Arc};
use tokio_util::sync::CancellationToken;

pub struct SessionsPromptHistory {
    sessions: Arc<dyn SessionsHistory>,
    signal: CancellationToken,
    issuer: Arc<()>,
}

impl SessionsPromptHistory {
    pub fn new(sessions: Arc<dyn SessionsHistory>, signal: CancellationToken) -> Self {
        Self {
            sessions,
            signal,
            issuer: Arc::new(()),
        }
    }

    fn check(&self) -> Result<()> {
        if self.signal.is_cancelled() {
            Err("Prompt history cancelled.".into())
        } else {
            Ok(())
        }
    }

    fn protect<T>(&self, result: std::result::Result<T, impl std::fmt::Display>) -> Result<T> {
        self.check()?;
        result.map_err(|_| unavailable())
    }

    fn options(&self, cursor: Option<String>) -> PageOptions {
        PageOptions {
            cursor,
            limit: Some(history_limits::PAGE_ENTRIES as u32),
            signal: Some(self.signal.clone()),
        }
    }
}

fn unavailable() -> String {
    "Prompt history is unavailable.".into()
}

fn next_cursor(value: Option<String>, seen: &mut HashSet<String>) -> Result<Option<String>> {
    if let Some(cursor) = &value
        && (cursor.is_empty()
            || cursor.encode_utf16().count() > 4096
            || !seen.insert(cursor.clone()))
    {
        return Err(unavailable());
    }
    Ok(value)
}

#[async_trait]
impl PromptHistoryHost for SessionsPromptHistory {
    async fn list_sessions(&self, _: &str) -> Result<Vec<PromptHistorySessionReference>> {
        let mut references = Vec::new();
        let mut ids = HashSet::new();
        let mut cursors = HashSet::new();
        let mut cursor = None;
        loop {
            self.check()?;
            let page = self.protect(
                self.sessions
                    .list(HistoryScope::Visible, self.options(cursor))
                    .await,
            )?;
            if page.items.len() > history_limits::PAGE_ENTRIES {
                return Err(unavailable());
            }
            for info in page.items {
                let id = info.session.id;
                if id.is_empty() || info.diagnostic.is_some() || !ids.insert(id.clone()) {
                    return Err(unavailable());
                }
                references.push(PromptHistorySessionReference::issued(
                    id,
                    info.title,
                    info.updated_at,
                    Arc::downgrade(&self.issuer),
                    info.cwd,
                ));
            }
            cursor = next_cursor(page.next_cursor, &mut cursors)?;
            if cursor.is_none() {
                return Ok(references);
            }
        }
    }

    async fn read_session(
        &self,
        reference: &PromptHistorySessionReference,
    ) -> Result<Option<PromptHistorySession>> {
        self.check()?;
        let (cwd, name) = reference.origin(&self.issuer).ok_or_else(unavailable)?;
        let id = reference.id();
        let checkpoint = self.protect(self.sessions.checkpoint(id, Some(&self.signal)).await)?;
        let at = checkpoint.at;
        if at.session_id != id
            || at.revision.is_empty()
            || at.branch.as_deref() == Some("")
            || checkpoint.byte_length > history_limits::FILE_BYTES as u64
        {
            return Err(unavailable());
        }
        let mut entries = Vec::new();
        let mut ids = HashSet::new();
        let mut cursors = HashSet::new();
        let mut bytes = 0;
        let mut cursor = None;
        loop {
            self.check()?;
            let page = self.protect(
                self.sessions
                    .history(id, Some(&at), self.options(cursor))
                    .await,
            )?;
            if page.at.session_id != at.session_id
                || page.at.revision != at.revision
                || page.at.branch != at.branch
                || page.entries.len() > history_limits::PAGE_ENTRIES
            {
                return Err(unavailable());
            }
            for entry in page.entries {
                let entry_id = entry["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(unavailable)?;
                if !ids.insert(entry_id.to_owned()) {
                    return Err(unavailable());
                }
                bytes += felan_json::to_string(&entry).len() + 1;
                if bytes > history_limits::FILE_BYTES {
                    return Err(unavailable());
                }
                entries.push(entry);
            }
            cursor = next_cursor(page.next_cursor, &mut cursors)?;
            if cursor.is_none() {
                return Ok(Some(PromptHistorySession {
                    cwd: cwd.into(),
                    name: name.map(str::to_owned),
                    entries,
                }));
            }
        }
    }
}
