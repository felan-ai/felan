use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::{Arc, LazyLock},
};

use felan_extension::{
    Result,
    services::{HistoryScope, PageOptions, SessionsHistory},
};
use felan_runtime::{AgentRuntime, Error, FileKind, ListFilesOptions, RuntimeFiles};
use regex::Regex;
use serde::{Serialize, Serializer};
use serde_json::{Value, json};
use time::{
    Date, OffsetDateTime, Time, format_description::well_known::Rfc3339, macros::format_description,
};

use super::{
    hydration::decode_text,
    lock::resolve,
    project::{LocalMemoryProject, local_memory_project_directory, resolve_local_memory_project},
};
use crate::schema::js_trim;

const MAX_TRANSCRIPT_BYTES: usize = 16 * 1024 * 1024;
const MAX_CATALOG_BYTES: usize = 256 * 1024;
const MAX_CATALOG_TEXT: usize = 32 * 1024;
const MAX_MANIFEST_BYTES: usize = 64 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub path: PathBuf,
    pub id: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_path: Option<String>,
    pub created: String,
    pub modified: String,
    pub message_count: usize,
    pub first_message: String,
    pub all_messages_text: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHistorySession {
    #[serde(flatten, serialize_with = "serialize_arc")]
    pub session: Arc<SessionInfo>,
    pub memory: MemoryHistoryRun,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHistoryRun {
    pub project: LocalMemoryProject,
    pub manifest_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

#[derive(Default)]
pub struct LocalSessionHistory {
    pub current_sessions: Vec<Arc<SessionInfo>>,
    pub all_sessions: Vec<Arc<SessionInfo>>,
    pub memory_sessions: Vec<Arc<MemoryHistorySession>>,
    pub memory_sessions_truncated: bool,
}

#[derive(Serialize)]
pub struct MemoryHistorySnapshot {
    #[serde(serialize_with = "serialize_arc")]
    pub session: Arc<MemoryHistorySession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    pub messages: Vec<Value>,
    pub diagnostics: Vec<String>,
}

fn serialize_arc<T: Serialize, S: Serializer>(
    value: &Arc<T>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    value.as_ref().serialize(serializer)
}

pub struct MemoryHistoryOptions<'a> {
    pub cwd: &'a Path,
    pub agent_dir: &'a Path,
    pub session_dir: &'a Path,
    pub memory_only: bool,
    pub memory_limit: Option<usize>,
}

pub async fn list_local_session_history(
    runtime: &dyn AgentRuntime,
    sessions: &dyn SessionsHistory,
    options: MemoryHistoryOptions<'_>,
) -> Result<LocalSessionHistory> {
    let fs = files(runtime)?;
    let memory_dir = resolve(runtime.cwd(), &options.session_dir.join("memory"));
    let (project, current, all) = tokio::join!(
        resolve_local_memory_project(runtime, options.cwd),
        list_sessions(sessions, HistoryScope::Project, options.memory_only),
        list_sessions(sessions, HistoryScope::Visible, options.memory_only)
    );
    let mut history = LocalSessionHistory {
        current_sessions: current?,
        all_sessions: all?,
        ..Default::default()
    };
    let paths = list_memory_files(runtime, fs, &memory_dir)
        .await
        .unwrap_or_default();
    let mut projects = HashMap::from([(options.cwd.to_path_buf(), project.clone())]);
    for path in paths {
        if options
            .memory_limit
            .is_some_and(|n| history.memory_sessions.len() >= n)
        {
            history.memory_sessions_truncated = true;
            break;
        }
        let Ok(Some(mut session)) = read_memory_catalog_entry(fs, &path).await else {
            continue;
        };
        let cwd = Path::new(&session.cwd);
        let session_project = match projects.get(cwd) {
            Some(found) => found.clone(),
            None => {
                let found = resolve_local_memory_project(runtime, cwd).await;
                projects.insert(cwd.to_path_buf(), found.clone());
                found
            }
        };
        let manifest_path = local_memory_project_directory(options.agent_dir, &session_project)
            .join("runs")
            .join(&session.id)
            .join("manifest.json");
        let metadata =
            read_memory_manifest_metadata(fs, &session, &session_project, &manifest_path)
                .await
                .ok()
                .flatten();
        let project_name =
            safe_memory_text(cwd.file_name().and_then(|v| v.to_str()).unwrap_or_default());
        let status = metadata
            .as_ref()
            .and_then(|m| m["status"].as_str())
            .unwrap_or("unknown");
        let name = format!(
            "Memory: {} · {status}",
            if project_name.is_empty() {
                &session.id
            } else {
                &project_name
            }
        );
        session.all_messages_text = format!("{name} {}", session.all_messages_text);
        session.name = Some(name);
        let session = Arc::new(session);
        history.all_sessions.push(session.clone());
        if session_project.key == project.key {
            history.current_sessions.push(session.clone());
        }
        history.memory_sessions.push(Arc::new(MemoryHistorySession {
            session,
            memory: MemoryHistoryRun {
                project: session_project,
                manifest_path,
                metadata,
            },
        }));
    }
    for sessions in [&mut history.current_sessions, &mut history.all_sessions] {
        sessions.sort_by(|left, right| right.modified.cmp(&left.modified));
    }
    Ok(history)
}

pub async fn read_memory_history_snapshot(
    runtime: &dyn AgentRuntime,
    session: Arc<MemoryHistorySession>,
) -> Result<MemoryHistorySnapshot> {
    if !valid_memory_run_id(&session.session.id) {
        return Err("Invalid memory run ID.".into());
    }
    let fs = files(runtime)?;
    let mut diagnostics = Vec::new();
    let mut metadata = session.memory.metadata.clone();
    let messages = match read_transcript(fs, &session, &mut metadata, &mut diagnostics).await {
        Ok(messages) => messages,
        Err(error) => {
            diagnostics.push(format!(
                "Transcript unavailable: {}",
                safe_file_error(&error)
            ));
            Vec::new()
        }
    };
    match read_memory_manifest_metadata(
        fs,
        &session.session,
        &session.memory.project,
        &session.memory.manifest_path,
    )
    .await
    {
        Ok(Some(value)) => metadata = Some(value),
        Ok(None) => diagnostics.push("Invalid diagnostic manifest was ignored.".into()),
        Err(error) => diagnostics.push(format!(
            "Diagnostic manifest unavailable: {}",
            safe_file_error(&error)
        )),
    }
    if metadata.is_none() {
        diagnostics.push("No memory run metadata was retained.".into());
    }
    Ok(MemoryHistorySnapshot {
        session,
        metadata,
        messages,
        diagnostics,
    })
}

async fn read_transcript(
    fs: &dyn RuntimeFiles,
    retained: &MemoryHistorySession,
    metadata: &mut Option<Value>,
    diagnostics: &mut Vec<String>,
) -> felan_runtime::Result<Vec<Value>> {
    let session = &retained.session;
    require_directory(fs, parent(&session.path)).await?;
    let snapshot = fs.snapshot(&session.path, MAX_TRANSCRIPT_BYTES).await?;
    if snapshot.truncated {
        diagnostics
            .push("Transcript preview truncated at 16 MiB. The retained file is unchanged.".into());
    }
    let text = decode_text(&snapshot.content);
    let parsed: Vec<_> = js_trim(&text)
        .split('\n')
        .filter_map(|line| felan_json::parse(line).ok())
        .collect();
    if parsed.len()
        < text
            .split('\n')
            .filter(|line| !js_trim(line).is_empty())
            .count()
    {
        diagnostics.push("Incomplete or malformed JSONL lines were skipped.".into());
    }
    let mut parsed = parsed.into_iter();
    if !parsed
        .next()
        .is_some_and(|h| h["type"] == "session" && h["id"] == session.id && h["cwd"] == session.cwd)
    {
        return Err(Error::message(
            "Transcript identity does not match the selected session.",
        ));
    }
    let mut entries = Vec::new();
    let mut effective_parents: HashMap<String, Option<usize>> = HashMap::new();
    for entry in parsed {
        let effective = (|| {
            let id = entry["id"].as_str()?;
            if entry["type"] == "session"
                || !entry["timestamp"].is_string()
                || effective_parents.contains_key(id)
            {
                return None;
            }
            let parent = match entry.get("parentId")? {
                Value::Null => None,
                parent => *effective_parents.get(parent.as_str()?)?,
            };
            Some((id.to_owned(), parent))
        })();
        let Some((id, parent)) = effective else {
            push_invalid_entries(diagnostics);
            continue;
        };
        if (entry["type"] == "message" && !safe_stored_message(&entry["message"]))
            || (entry["type"] == "custom_message" && !safe_message_content(&entry["content"]))
        {
            effective_parents.insert(id, parent);
            push_invalid_entries(diagnostics);
            continue;
        }
        if entry["type"] == "custom" && entry["customType"] == "felan-memory-run" {
            if let Some(value) =
                memory_metadata(entry["data"].clone(), session, &retained.memory.project)
            {
                *metadata = Some(value);
            } else if !diagnostics
                .iter()
                .any(|d| d == "Invalid memory metadata was ignored.")
            {
                diagnostics.push("Invalid memory metadata was ignored.".into());
            }
        }
        effective_parents.insert(id, Some(entries.len()));
        entries.push((entry, parent));
    }
    let projected = preview_messages(&entries);
    let (messages, malformed) = match projected {
        Ok(messages) if !messages.is_empty() => return Ok(messages),
        Ok(messages) => (messages, false),
        Err(()) => (Vec::new(), true),
    };
    let directly_recoverable: Vec<_> = entries
        .into_iter()
        .filter(|(entry, _)| entry["type"] == "message")
        .filter_map(|(mut entry, _)| entry.as_object_mut()?.shift_remove("message"))
        .collect();
    if malformed || !directly_recoverable.is_empty() {
        diagnostics.push("Malformed transcript context was partially recovered.".into());
        Ok(directly_recoverable)
    } else {
        Ok(messages)
    }
}

fn preview_messages(entries: &[(Value, Option<usize>)]) -> std::result::Result<Vec<Value>, ()> {
    let mut path = Vec::new();
    let mut current = entries.last();
    while let Some((entry, parent)) = current {
        path.push(entry);
        current = parent
            .and_then(|index| entries.get(index))
            .filter(|(e, _)| e["id"] != "");
    }
    path.reverse();
    if let Some(index) = path.iter().rposition(|e| e["type"] == "compaction") {
        let compact = path[index];
        path = std::iter::once(compact)
            .chain(
                path[..index]
                    .iter()
                    .copied()
                    .skip_while(|e| e["id"] != compact["firstKeptEntryId"])
                    .filter(|e| e["type"] != "message" || e["message"]["role"] != "system"),
            )
            .chain(path[index + 1..].iter().copied())
            .collect();
    }
    let edits: HashMap<_, _> = path
        .iter()
        .filter(|e| e["type"] == "context_edit")
        .filter_map(|e| Some((e["targetId"].as_str()?, *e)))
        .collect();
    let mut messages = Vec::new();
    for (index, entry) in path.into_iter().enumerate() {
        let timestamp = entry["timestamp"].as_str().and_then(parse_date);
        let projected = match entry["type"].as_str() {
            Some("message") => vec![entry["message"].clone()],
            Some("custom_message") => vec![preview_message(
                "custom",
                entry,
                &["customType", "content", "display", "details"],
                timestamp,
            )],
            Some("branch_summary") if entry["summary"].as_str().is_some_and(|s| !s.is_empty()) => {
                vec![preview_message(
                    "branchSummary",
                    entry,
                    &["summary", "fromId"],
                    timestamp,
                )]
            }
            Some("compaction") if index == 0 => {
                let mut values = Vec::new();
                if entry["systemMessage"].is_object() {
                    values.push(entry["systemMessage"].clone());
                }
                values.push(preview_message(
                    "compactionSummary",
                    entry,
                    &["summary", "tokensBefore"],
                    timestamp,
                ));
                values
            }
            _ => continue,
        };
        let replacement = entry["id"]
            .as_str()
            .and_then(|id| edits.get(id))
            .map(|edit| edit.get("replacement"));
        for mut message in projected {
            if let Some(replacement) = replacement {
                if replacement == Some(&Value::Null) {
                    continue;
                }
                let role = message["role"].as_str().unwrap_or_default();
                if matches!(role, "user" | "assistant" | "toolResult" | "custom") {
                    let replacement = replacement.ok_or(())?;
                    if let Some(content) = replacement.get("content") {
                        message["content"] =
                            if matches!(role, "assistant" | "toolResult") && content.is_string() {
                                json!([{"type":"text","text":content}])
                            } else {
                                content.clone()
                            };
                    } else if let Some(fields) = message.as_object_mut() {
                        fields.shift_remove("content");
                    }
                }
            }
            messages.push(message);
        }
    }
    Ok(messages)
}

fn preview_message(role: &str, entry: &Value, fields: &[&str], timestamp: Option<i64>) -> Value {
    let mut message = json!({"role":role});
    for key in fields {
        if let Some(value) = entry.get(*key) {
            message[*key] = value.clone();
        }
    }
    message["timestamp"] = json!(timestamp);
    message
}

fn push_invalid_entries(diagnostics: &mut Vec<String>) {
    if !diagnostics
        .iter()
        .any(|d| d == "Invalid transcript entries were skipped.")
    {
        diagnostics.push("Invalid transcript entries were skipped.".into());
    }
}

async fn list_memory_files(
    runtime: &dyn AgentRuntime,
    fs: &dyn RuntimeFiles,
    dir: &Path,
) -> felan_runtime::Result<Vec<PathBuf>> {
    require_directory(fs, dir).await?;
    let mut paths = Vec::new();
    for name in runtime
        .list_files(
            dir,
            &ListFilesOptions {
                include_directories: true,
                include_other: true,
                ..Default::default()
            },
        )
        .await?
    {
        if !matches!(name.components().next(), Some(Component::Normal(_)))
            || name.components().count() != 1
            || !name.to_str().is_some_and(|s| s.ends_with(".jsonl"))
        {
            continue;
        }
        let path = dir.join(name);
        if let Ok(info) = fs.inspect(&path).await
            && info.kind == FileKind::File
        {
            paths.push((path, info.modified_at));
        }
    }
    paths.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(paths.into_iter().map(|(path, _)| path).collect())
}

async fn read_memory_catalog_entry(
    fs: &dyn RuntimeFiles,
    path: &Path,
) -> felan_runtime::Result<Option<SessionInfo>> {
    let snapshot = fs.snapshot(path, MAX_CATALOG_BYTES).await?;
    let text = decode_text(&snapshot.content);
    let (header, body) = text.split_once('\n').unwrap_or((&text, ""));
    let Some(header) = parse_record_string(header) else {
        return Ok(None);
    };
    let Some(id) = header["id"].as_str().filter(|id| valid_memory_run_id(id)) else {
        return Ok(None);
    };
    let Some(cwd) = header["cwd"]
        .as_str()
        .filter(|s| !s.is_empty() && utf16_len(s) <= 4096 && !s.contains('\0'))
    else {
        return Ok(None);
    };
    if header["type"] != "session" {
        return Ok(None);
    }
    let info = fs.inspect(path).await?;
    if info.kind != FileKind::File {
        return Ok(None);
    }
    let modified = iso_date(info.modified_at as i64)?;
    let created = header["timestamp"]
        .as_str()
        .and_then(parse_date)
        .and_then(|ms| iso_date(ms).ok())
        .unwrap_or_else(|| modified.clone());
    let body = if snapshot.truncated {
        body.rsplit_once('\n').map_or("", |(complete, _)| complete)
    } else {
        body
    };
    let mut name = None;
    let mut message_count = 0;
    let mut first_message = String::new();
    let mut all_messages_text = String::new();
    let mut catalog_len = 0;
    for line in body.split('\n') {
        let Some(entry) = parse_record_string(line) else {
            continue;
        };
        if entry["type"] == "session_info" {
            name = entry["name"]
                .as_str()
                .map(|s| safe_catalog_text(s, 512))
                .filter(|s| !s.is_empty());
        }
        if entry["type"] != "message" {
            continue;
        }
        message_count += 1;
        if !first_message.is_empty() && catalog_len >= MAX_CATALOG_TEXT {
            continue;
        }
        let Some(message) = record(&entry["message"]) else {
            continue;
        };
        let role = message["role"].as_str();
        if !matches!(role, Some("user" | "assistant")) {
            continue;
        }
        let content = message_text(&message["content"]);
        if content.is_empty() {
            continue;
        }
        if first_message.is_empty() && role == Some("user") {
            first_message = clip_utf16(&content, 2000).into();
        }
        if catalog_len < MAX_CATALOG_TEXT {
            if !all_messages_text.is_empty() {
                all_messages_text.push(' ');
                catalog_len += 1;
            }
            let available = clip_utf16(&content, MAX_CATALOG_TEXT - catalog_len);
            all_messages_text.push_str(available);
            catalog_len += utf16_len(available);
        }
    }
    if first_message.is_empty() {
        first_message = "(no messages)".into();
    }
    Ok(Some(SessionInfo {
        path: path.to_owned(),
        id: id.into(),
        cwd: cwd.into(),
        name,
        parent_session_path: header["parentSession"].as_str().map(str::to_owned),
        created,
        modified,
        message_count,
        first_message,
        all_messages_text,
    }))
}

fn parse_record_string(text: &str) -> Option<Value> {
    let mut value = felan_json::parse(js_trim(text)).ok()?;
    while let Some(text) = value.as_str() {
        value = felan_json::parse(js_trim(text)).ok()?;
    }
    value.is_object().then_some(value)
}

fn record(value: &Value) -> Option<Cow<'_, Value>> {
    if value.is_object() {
        Some(Cow::Borrowed(value))
    } else {
        parse_record_string(value.as_str()?).map(Cow::Owned)
    }
}

fn message_text(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return safe_catalog_text(text, MAX_CATALOG_TEXT);
    }
    let Some(blocks) = content.as_array() else {
        return String::new();
    };
    let mut text = String::new();
    for block in blocks {
        let Some(block) = record(block) else { continue };
        if block["type"] == "text"
            && let Some(s) = block["text"].as_str()
        {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(s);
        }
    }
    safe_catalog_text(&text, MAX_CATALOG_TEXT)
}

fn safe_catalog_text(text: &str, limit: usize) -> String {
    let clean = collapse_whitespace(
        text,
        |c| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}'),
    );
    clip_utf16(&clean, limit).into()
}

fn safe_stored_message(message: &Value) -> bool {
    message["role"].is_string() && safe_message_content(&message["content"])
}

fn safe_message_content(content: &Value) -> bool {
    content.is_string()
        || content
            .as_array()
            .is_some_and(|blocks| blocks.iter().all(|block| block["type"].is_string()))
}

async fn read_memory_manifest_metadata(
    fs: &dyn RuntimeFiles,
    session: &SessionInfo,
    project: &LocalMemoryProject,
    path: &Path,
) -> felan_runtime::Result<Option<Value>> {
    let mut directory = parent(path);
    for _ in 0..6 {
        require_directory(fs, directory).await?;
        directory = parent(directory);
    }
    let snapshot = fs.snapshot(path, MAX_MANIFEST_BYTES).await?;
    if snapshot.truncated {
        return Ok(None);
    }
    let manifest = felan_json::parse(&decode_text(&snapshot.content))
        .map_err(|_| Error::message("invalid JSON."))?;
    Ok(memory_metadata(manifest, session, project))
}

fn memory_metadata(
    mut data: Value,
    session: &SessionInfo,
    project: &LocalMemoryProject,
) -> Option<Value> {
    if data["version"].as_f64() != Some(1.0)
        || data["kind"] != "memory"
        || data["sessionId"] != session.id
        || data["sessionFile"].as_str() != session.path.file_name().and_then(|s| s.to_str())
        || data["projectKey"] != project.key
        || data["projectRoot"] != session.cwd
        || !data["startedAt"].is_string()
        || !data["checkpoints"].is_array()
        || !data["baseFingerprint"].is_string()
        || !matches!(
            data["status"].as_str(),
            Some(
                "started"
                    | "worker_completed"
                    | "completed"
                    | "failed"
                    | "cancelled"
                    | "blocked"
                    | "interrupted"
            )
        )
        || !matches!(
            data["phase"].as_str(),
            Some("materialize" | "model" | "validate" | "publish")
        )
        || data.get("finishedAt").is_some_and(|t| !t.is_string())
        || data.get("error").is_some_and(|t| !t.is_string())
        || data
            .get("model")
            .is_some_and(|m| !m["provider"].is_string() || !m["id"].is_string())
    {
        return None;
    }
    if let Some(error) = data["error"].as_str() {
        data["error"] = json!(sanitize_diagnostic(error));
    }
    Some(data)
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

fn files(runtime: &dyn AgentRuntime) -> Result<&dyn RuntimeFiles> {
    runtime.files().ok_or_else(|| {
        "Memory is unavailable because this host does not provide runtime files.".into()
    })
}

async fn require_directory(fs: &dyn RuntimeFiles, path: &Path) -> felan_runtime::Result<()> {
    if fs.inspect(path).await?.kind != FileKind::Directory {
        return Err(Error::message("Expected a regular diagnostic directory."));
    }
    Ok(())
}

fn safe_file_error(error: &Error) -> String {
    match error.code().as_deref() {
        Some("ENOENT") => "file is missing or has been pruned.".into(),
        Some("EACCES" | "EPERM") => "permission denied.".into(),
        _ => safe_memory_text(&error.to_string()),
    }
}

pub fn valid_memory_run_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

pub(super) fn sanitize_diagnostic(text: &str) -> String {
    static RULES: LazyLock<[(Regex, &str); 4]> = LazyLock::new(|| {
        [
        (Regex::new(r"(?s:-----BEGIN [^-]*PRIVATE KEY-----.*?-----END [^-]*PRIVATE KEY-----)").unwrap(), "[REDACTED_PRIVATE_KEY]"),
        (Regex::new(r"(?-u:\b)(?:sk-[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{12,})(?-u:\b)").unwrap(), "[REDACTED_TOKEN]"),
        (Regex::new(r"(?i:(Bearer[\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+))[A-Za-z0-9._~+/=\-]+").unwrap(), "$1[REDACTED_TOKEN]"),
        (Regex::new(concat!(r#"(?i:(['"]?(?:api[_-]?key|access[_-]?token|refresh[_-]?token|password|secret|authorization)['"]?"#,
            r"[\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*[:=]",
            r#"[\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*['"]?))[^"'\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff},}]+"#)).unwrap(), "$1[REDACTED_SECRET]"),
    ]
    });
    let mut text = Cow::Borrowed(text);
    for (pattern, replacement) in &*RULES {
        if let Cow::Owned(next) = pattern.replace_all(&text, *replacement) {
            text = Cow::Owned(next);
        }
    }
    let clean: String = text
        .chars()
        .filter(|c| !matches!(c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'))
        .collect();
    clip_utf16(&clean, 4000).into()
}

pub fn safe_memory_text(text: &str) -> String {
    clip_utf16(
        &collapse_whitespace(&sanitize_diagnostic(text), |_| false),
        500,
    )
    .into()
}

fn collapse_whitespace(text: &str, with: impl Fn(char) -> bool) -> String {
    let mut result = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if with(c)
            || matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
        {
            space = !result.is_empty();
        } else {
            if space {
                result.push(' ');
                space = false;
            }
            result.push(c);
        }
    }
    result
}

pub(super) fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

pub(super) fn clip_utf16(s: &str, limit: usize) -> &str {
    if s.len() <= limit {
        return s;
    }
    let mut used = 0;
    for (i, c) in s.char_indices() {
        used += c.len_utf16();
        if used > limit {
            return &s[..i];
        }
    }
    s
}

fn parse_date(timestamp: &str) -> Option<i64> {
    let t = OffsetDateTime::parse(timestamp, &Rfc3339)
        .ok()
        .or_else(|| {
            Date::parse(timestamp, format_description!("[year]-[month]-[day]"))
                .ok()
                .map(|d| d.with_time(Time::MIDNIGHT).assume_utc())
        })?;
    Some((t.unix_timestamp_nanos() / 1_000_000) as i64)
}

fn iso_date(ms: i64) -> felan_runtime::Result<String> {
    let t = OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .map_err(|e| Error::message(e.to_string()))?;
    t.format(format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
    ))
    .map_err(|e| Error::message(e.to_string()))
}

async fn list_sessions(
    sessions: &dyn SessionsHistory,
    scope: HistoryScope,
    memory_only: bool,
) -> Result<Vec<Arc<SessionInfo>>> {
    if memory_only {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    let mut cursor = None;
    let scope = || match scope {
        HistoryScope::Root => HistoryScope::Root,
        HistoryScope::Project => HistoryScope::Project,
        HistoryScope::Visible => HistoryScope::Visible,
    };
    let mut seen = HashSet::new();
    loop {
        let found = sessions
            .list(
                scope(),
                PageOptions {
                    cursor,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.message)?;
        for item in found.items {
            let modified = iso_date(item.updated_at).map_err(|e| e.to_string())?;
            result.push(Arc::new(SessionInfo {
                path: PathBuf::from(&item.session.id),
                id: item.session.id,
                cwd: item.cwd,
                name: Some(item.title),
                parent_session_path: None,
                created: modified.clone(),
                modified,
                message_count: 0,
                first_message: String::new(),
                all_messages_text: String::new(),
            }));
        }
        cursor = found.next_cursor.filter(|c| !c.is_empty());
        let Some(ref cursor) = cursor else {
            return Ok(result);
        };
        if !seen.insert(cursor.clone()) {
            return Err("Session history cursor did not advance.".into());
        }
    }
}
