use crate::fuzzy::{FuzzyQuery, js_whitespace};
use async_trait::async_trait;
use felan_extension::{ExtensionContext, Result};
use felan_session::SessionEntry;
use futures::future::{BoxFuture, join_all};
use serde::Serialize;
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
    sync::{Arc, Weak},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub const MAX_PROMPT_HISTORY_RESULTS: usize = 50;
const BATCH_SIZE: usize = 4;
pub const PROMPT_HISTORY_SCOPES: [PromptHistoryScope; 3] = [
    PromptHistoryScope::Session,
    PromptHistoryScope::Project,
    PromptHistoryScope::All,
];

#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptHistoryScope {
    #[default]
    Session,
    Project,
    All,
}

impl PromptHistoryScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Project => "project",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptHistoryItem {
    pub id: String,
    pub text: String,
    pub cwd: String,
    pub session_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    pub timestamp: i64,
}

#[derive(Clone, Debug, Default)]
pub struct PromptHistorySearchState {
    pub items: Vec<Arc<PromptHistoryItem>>,
    pub loading: bool,
    pub scanned: usize,
    pub total: Option<usize>,
    pub complete: bool,
}

pub type PromptHistorySearch = dyn Fn(
        PromptHistoryScope,
        String,
        Box<dyn FnMut(PromptHistorySearchState) + Send>,
        Box<dyn Fn() -> bool + Send + Sync>,
    ) -> BoxFuture<'static, Result<PromptHistorySearchState>>
    + Send
    + Sync;

#[derive(Debug)]
pub struct PromptHistorySessionReference {
    id: String,
    label: String,
    timestamp: i64,
    origin: Option<(Weak<()>, String, Option<String>)>,
}

impl PromptHistorySessionReference {
    pub fn new(id: String, label: String, timestamp: i64) -> Self {
        Self {
            id,
            label,
            timestamp,
            origin: None,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn timestamp(&self) -> i64 {
        self.timestamp
    }

    pub(crate) fn issued(
        id: String,
        title: String,
        timestamp: i64,
        issuer: Weak<()>,
        cwd: String,
    ) -> Self {
        let title = (!title.is_empty()).then_some(title);
        let label = title.clone().unwrap_or_else(|| id.clone());
        Self {
            id,
            label,
            timestamp,
            origin: Some((issuer, cwd, title)),
        }
    }

    pub(crate) fn origin(&self, issuer: &Arc<()>) -> Option<(&str, Option<&str>)> {
        let (owner, cwd, title) = self.origin.as_ref()?;
        Weak::ptr_eq(owner, &Arc::downgrade(issuer)).then_some((cwd, title.as_deref()))
    }
}

#[derive(Debug, Serialize)]
pub struct PromptHistorySession {
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub entries: Vec<SessionEntry>,
}

#[async_trait]
pub trait PromptHistoryHost: Send + Sync {
    async fn list_sessions(
        &self,
        session_directory: &str,
    ) -> Result<Vec<PromptHistorySessionReference>>;
    async fn read_session(
        &self,
        reference: &PromptHistorySessionReference,
    ) -> Result<Option<PromptHistorySession>>;
}

pub struct PromptHistorySource {
    cwd: String,
    session_directory: String,
    base: PathBuf,
    host: Arc<dyn PromptHistoryHost>,
    get_current_items: Box<dyn Fn() -> Result<Vec<PromptHistoryItem>> + Send + Sync>,
}

impl PromptHistorySource {
    pub fn new(
        cwd: &str,
        session_directory: String,
        base: PathBuf,
        host: Arc<dyn PromptHistoryHost>,
        get_current_items: impl Fn() -> Result<Vec<PromptHistoryItem>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            cwd: normalize_cwd(&base, cwd),
            session_directory,
            base,
            host,
            get_current_items: Box::new(get_current_items),
        }
    }

    pub fn from_context(
        ctx: &ExtensionContext,
        host: Arc<dyn PromptHistoryHost>,
        base: PathBuf,
    ) -> Result<Self> {
        let (identity, dir) = ctx.read_transcript(|t| {
            (
                t.session_file()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| t.session_id().into()),
                t.session_dir().to_string_lossy().into_owned(),
            )
        })?;
        let (identity, label) = if identity.is_empty() {
            ("current".into(), "current session".into())
        } else {
            let label = identity
                .trim_end_matches(std::path::is_separator)
                .rsplit(std::path::is_separator)
                .next()
                .unwrap_or("")
                .to_owned();
            (identity, label)
        };
        let live_ctx = ctx.clone();
        let live_base = base.clone();
        Ok(Self::new(&ctx.cwd, dir, base, host, move || {
            live_ctx.read_transcript(|t| {
                let cwd = t.cwd().to_string_lossy();
                collect_prompts(
                    t.entries(),
                    &live_base,
                    PromptMetadata {
                        identity: &identity,
                        cwd: if cwd.is_empty() { &live_ctx.cwd } else { &cwd },
                        session_label: &label,
                        session_name: t.session_name(),
                        timestamp_fallback: (OffsetDateTime::now_utc().unix_timestamp_nanos()
                            / 1_000_000) as i64,
                    },
                )
            })?
        }))
    }
}

pub struct PromptMetadata<'a> {
    pub identity: &'a str,
    pub cwd: &'a str,
    pub session_label: &'a str,
    pub session_name: Option<&'a str>,
    pub timestamp_fallback: i64,
}

pub fn collect_prompts<'a>(
    entries: impl IntoIterator<Item = &'a SessionEntry>,
    base: &Path,
    metadata: PromptMetadata<'_>,
) -> Result<Vec<PromptHistoryItem>> {
    let cwd = normalize_cwd(base, metadata.cwd);
    let mut items = Vec::new();
    for entry in entries {
        if entry.is_null() {
            return Err("Cannot read properties of null (reading 'type')".into());
        }
        if entry["type"] != "message" {
            continue;
        }
        let message = entry
            .get("message")
            .ok_or("Cannot read properties of undefined (reading 'role')")?;
        if message.is_null() {
            return Err("Cannot read properties of null (reading 'role')".into());
        }
        if message["role"] != "user" {
            continue;
        }
        let parts;
        let text = if let Some(text) = message["content"].as_str() {
            text
        } else if let Some(content) = message["content"].as_array() {
            parts = content
                .iter()
                .filter_map(|part| {
                    (part["type"] == "text")
                        .then(|| part["text"].as_str())
                        .flatten()
                })
                .collect::<String>();
            &parts
        } else {
            continue;
        }
        .trim_matches(js_whitespace);
        if text.is_empty() {
            continue;
        }
        items.push(PromptHistoryItem {
            id: format!(
                "{}:{}",
                metadata.identity,
                entry["id"].as_str().unwrap_or("undefined")
            ),
            text: text.into(),
            cwd: cwd.clone(),
            session_label: metadata.session_label.into(),
            session_name: metadata.session_name.map(str::to_owned),
            timestamp: entry["timestamp"]
                .as_str()
                .and_then(parse_timestamp)
                .unwrap_or(metadata.timestamp_fallback),
        });
    }
    Ok(items)
}

fn parse_timestamp(value: &str) -> Option<i64> {
    let date = OffsetDateTime::parse(value, &Rfc3339).ok().or_else(|| {
        (value.len() == 10)
            .then(|| OffsetDateTime::parse(&format!("{value}T00:00:00Z"), &Rfc3339).ok())
            .flatten()
    })?;
    Some(date.unix_timestamp_nanos().div_euclid(1_000_000) as i64)
}

fn normalize_cwd(base: &Path, cwd: &str) -> String {
    if cwd.is_empty() {
        return String::new();
    }
    let path = base.join(cwd);
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => (),
            Component::ParentDir if resolved.parent().is_some() => {
                resolved.pop();
            }
            Component::ParentDir => (),
            _ => resolved.push(component),
        }
    }
    let normalized = resolved.to_string_lossy();
    if cfg!(windows) {
        normalized.to_lowercase()
    } else {
        normalized.into_owned()
    }
}

pub async fn search_prompt_history(
    source: &PromptHistorySource,
    scope: PromptHistoryScope,
    query: &str,
    mut on_progress: impl FnMut(PromptHistorySearchState),
    should_continue: impl Fn() -> bool,
) -> Result<PromptHistorySearchState> {
    let query = FuzzyQuery::new(query);
    if scope == PromptHistoryScope::Session {
        let state = PromptHistorySearchState {
            items: limited(
                (source.get_current_items)()?
                    .into_iter()
                    .map(Arc::new)
                    .collect(),
                &query,
            ),
            complete: true,
            ..Default::default()
        };
        on_progress(state.clone());
        return Ok(state);
    }

    let Ok(mut sessions) = source.host.list_sessions(&source.session_directory).await else {
        let state = PromptHistorySearchState::default();
        on_progress(state.clone());
        return Ok(state);
    };
    sessions.sort_by_key(|r| std::cmp::Reverse(r.timestamp()));
    let mut state = PromptHistorySearchState {
        total: Some(sessions.len()),
        ..Default::default()
    };
    let mut failed_read = false;
    for batch in sessions.chunks(BATCH_SIZE) {
        if !should_continue() {
            break;
        }
        let results = join_all(batch.iter().map(|reference| async move {
            let session = source.host.read_session(reference).await?;
            session
                .filter(|session| {
                    scope == PromptHistoryScope::All
                        || normalize_cwd(&source.base, &session.cwd) == source.cwd
                })
                .map(|session| {
                    collect_prompts(
                        &session.entries,
                        &source.base,
                        PromptMetadata {
                            identity: reference.id(),
                            cwd: &session.cwd,
                            session_label: reference.label(),
                            session_name: session.name.as_deref(),
                            timestamp_fallback: reference.timestamp(),
                        },
                    )
                })
                .transpose()
        }))
        .await;
        for result in results {
            match result {
                Ok(Some(items)) => state.items.extend(items.into_iter().map(Arc::new)),
                Ok(None) => (),
                Err(_) => failed_read = true,
            }
        }
        state.scanned += batch.len();
        state.items = limited(state.items, &query);
        state.loading = true;
        on_progress(state.clone());
        if state.items.len() >= MAX_PROMPT_HISTORY_RESULTS {
            break;
        }
    }
    state.loading = false;
    state.complete = state.scanned >= sessions.len() && !failed_read;
    Ok(state)
}

pub fn limited_prompts(
    items: Vec<Arc<PromptHistoryItem>>,
    query: &str,
) -> Vec<Arc<PromptHistoryItem>> {
    limited(items, &FuzzyQuery::new(query))
}

fn limited(
    mut items: Vec<Arc<PromptHistoryItem>>,
    query: &FuzzyQuery,
) -> Vec<Arc<PromptHistoryItem>> {
    items.sort_by_key(|item| std::cmp::Reverse(item.timestamp));
    let mut seen = HashSet::new();
    let deduped = items.iter().filter(|item| seen.insert(item.text.as_str()));
    if query.is_empty() {
        return deduped.take(MAX_PROMPT_HISTORY_RESULTS).cloned().collect();
    }
    let mut matches: Vec<_> = deduped
        .filter_map(|item| {
            let text = format!(
                "{} {} {}",
                item.text,
                item.cwd,
                item.session_name.as_deref().unwrap_or("")
            );
            query.score(&text).map(|score| (score, Arc::clone(item)))
        })
        .collect();
    matches.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    matches
        .into_iter()
        .take(MAX_PROMPT_HISTORY_RESULTS)
        .map(|(_, item)| item)
        .collect()
}
