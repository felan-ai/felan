use felan_extension::services::{
    HistoryDiagnostic, HistoryInfo, HistoryScope, PageOptions, Revision, SessionError,
    SessionErrorCode, SessionsHistory, history_limits,
};
use serde_json::{Value, json};
use std::{collections::HashSet, fmt};
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
pub(crate) enum ReadError {
    Service(SessionErrorCode),
    Unreadable,
    Cancelled,
}

impl From<SessionError> for ReadError {
    fn from(error: SessionError) -> Self {
        Self::Service(error.code)
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Service(code) => write!(out, "{}", code_name(*code)),
            Self::Unreadable => write!(out, "Insights session operation failed."),
            Self::Cancelled => write!(out, "Insights request cancelled."),
        }
    }
}

pub(crate) fn code_name(code: SessionErrorCode) -> &'static str {
    match code {
        SessionErrorCode::Invalid => "invalid",
        SessionErrorCode::Inaccessible => "inaccessible",
        SessionErrorCode::Unavailable => "unavailable",
        SessionErrorCode::Stale => "stale",
        SessionErrorCode::Oversize => "oversize",
        SessionErrorCode::Unsupported => "unsupported",
    }
}

pub(crate) fn diagnostic_name(value: &HistoryDiagnostic) -> &'static str {
    match value {
        HistoryDiagnostic::Inaccessible => "inaccessible",
        HistoryDiagnostic::Oversize => "oversize",
        HistoryDiagnostic::Unsupported => "unsupported",
    }
}

fn ensure(signal: &CancellationToken) -> Result<(), ReadError> {
    if signal.is_cancelled() {
        Err(ReadError::Cancelled)
    } else {
        Ok(())
    }
}

async fn retry<T, F: Future<Output = Result<T, ReadError>>>(
    signal: &CancellationToken,
    work: impl Fn() -> F,
) -> Result<T, ReadError> {
    for _ in 0..2 {
        match work().await {
            Err(ReadError::Service(SessionErrorCode::Stale)) => ensure(signal)?,
            result => return result,
        }
    }
    work().await
}

fn options(cursor: Option<String>, signal: &CancellationToken) -> PageOptions {
    PageOptions {
        cursor,
        limit: Some(history_limits::PAGE_ENTRIES as u32),
        signal: Some(signal.clone()),
    }
}

fn next_cursor(
    cursor: Option<String>,
    seen: &mut HashSet<String>,
) -> Result<Option<String>, ReadError> {
    if let Some(value) = cursor.as_ref()
        && (value.is_empty() || value.encode_utf16().count() > 4096 || !seen.insert(value.clone()))
    {
        return Err(ReadError::Unreadable);
    }
    Ok(cursor)
}

pub(crate) async fn list_visible(
    sessions: &dyn SessionsHistory,
    signal: &CancellationToken,
) -> Result<Vec<HistoryInfo>, ReadError> {
    retry(signal, || async {
        let mut items = Vec::new();
        let mut cursors = HashSet::new();
        let mut ids = HashSet::new();
        let mut cursor = None;
        loop {
            ensure(signal)?;
            let result = sessions
                .list(HistoryScope::Visible, options(cursor, signal))
                .await;
            ensure(signal)?;
            let page = result?;
            if page.items.len() > history_limits::PAGE_ENTRIES {
                return Err(ReadError::Unreadable);
            }
            for info in page.items {
                if info.session.id.is_empty() || !ids.insert(info.session.id.clone()) {
                    return Err(ReadError::Unreadable);
                }
                items.push(info);
            }
            cursor = next_cursor(page.next_cursor, &mut cursors)?;
            if cursor.is_none() {
                return Ok(items);
            }
        }
    })
    .await
}

pub(crate) async fn read_entries(
    sessions: &dyn SessionsHistory,
    info: &HistoryInfo,
    signal: &CancellationToken,
) -> Result<Vec<Value>, ReadError> {
    retry(signal, || async {
        let id = &info.session.id;
        let mut events = Vec::new();
        let mut cursors = HashSet::new();
        let mut ids = HashSet::new();
        let mut cursor = None;
        let mut at: Option<Revision> = None;
        loop {
            ensure(signal)?;
            let result = sessions
                .history(id, at.as_ref(), options(cursor, signal))
                .await;
            ensure(signal)?;
            let page = result?;
            if page.at.session_id != *id
                || page.at.revision.is_empty()
                || page.at.branch.as_deref() == Some("")
                || at.as_ref().is_some_and(|pin| {
                    pin.revision != page.at.revision || pin.branch != page.at.branch
                })
                || page.entries.len() > history_limits::PAGE_ENTRIES
            {
                return Err(ReadError::Unreadable);
            }
            if at.is_none() {
                at = Some(page.at);
                let mut header = json!({"type":"session", "id":id, "cwd":info.cwd});
                if let Some(timestamp) = page.started_at {
                    header["timestamp"] = Value::String(timestamp);
                }
                events.push(header);
            }
            for entry in page.entries {
                ensure(signal)?;
                let id = entry["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or(ReadError::Unreadable)?;
                if !ids.insert(id.to_owned()) {
                    return Err(ReadError::Unreadable);
                }
                events.push(entry);
            }
            cursor = next_cursor(page.next_cursor, &mut cursors)?;
            if cursor.is_none() {
                return Ok(events);
            }
        }
    })
    .await
}
