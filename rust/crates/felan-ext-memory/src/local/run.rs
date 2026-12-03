use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use felan_runtime::{AgentRuntime, Error, FileKind, FileWriteOptions, ListFilesOptions, Result};
use felan_session::{Sources, SystemSources};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    history::sanitize_diagnostic,
    hydration::{decode_text, remove_if_present},
    lease::timestamp,
    lock::{files, inspect},
    run_retention::prune_memory_runs,
};
use crate::contracts::SessionCheckpoint;

pub const MEMORY_RUN_ENTRY: &str = "felan-memory-run";
pub(super) const METADATA_BYTES: usize = 64 * 1024;
const SESSION_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct RunLocation {
    pub project_directory: PathBuf,
    pub session_directory: PathBuf,
    pub project_key: String,
    pub protected_run_ids: Vec<String>,
}

pub struct LocalMemoryRun {
    pub directory: PathBuf,
    pub workspace: PathBuf,
    pub session_path: PathBuf,
    session_id: String,
    runtime: Arc<dyn AgentRuntime>,
    location: RunLocation,
    metadata: Value,
    checkpoints: Vec<SessionCheckpoint>,
    parent: Option<String>,
    entry_ids: HashSet<String>,
    journal_error: Option<String>,
    worker_messages: usize,
    now: fn() -> OffsetDateTime,
}

impl LocalMemoryRun {
    pub async fn create(
        runtime: Arc<dyn AgentRuntime>,
        location: RunLocation,
        project_root: &Path,
        checkpoints: Vec<SessionCheckpoint>,
        fingerprint: &str,
        now: fn() -> OffsetDateTime,
    ) -> Result<Self> {
        let fs = files(runtime.as_ref())?;
        let runs = location.project_directory.join("runs");
        for path in [
            &location.project_directory,
            &runs,
            &location.session_directory,
        ] {
            fs.ensure_private_directory(path, true).await?;
        }
        prune_memory_runs(runtime.as_ref(), &location, 50).await?;
        let id = SystemSources
            .session_id()
            .map_err(|error| Error::message(error.to_string()))?;
        let time = timestamp(now())?;
        let filename = format!("{}_{}.jsonl", time.replace([':', '.'], "-"), id);
        let session_path = location.session_directory.join(&filename);
        let header =
            json!({"type":"session","version":3,"id":id,"timestamp":time,"cwd":project_root});
        write_new(
            runtime.as_ref(),
            &session_path,
            &(felan_json::to_string(&header) + "\n"),
        )
        .await?;
        let directory = runs.join(&id);
        let workspace = directory.join("workspace");
        fs.ensure_private_directory(&workspace, true).await?;
        let metadata = json!({"version":1,"kind":"memory","sessionId":id,"sessionFile":filename,"projectKey":location.project_key,"projectRoot":project_root,
            "startedAt":timestamp(now())?,"status":"started","phase":"materialize","checkpoints":checkpoints,"baseFingerprint":fingerprint});
        let mut run = Self {
            directory,
            workspace,
            session_path,
            session_id: id,
            runtime,
            location,
            metadata,
            checkpoints,
            parent: None,
            entry_ids: HashSet::new(),
            journal_error: None,
            worker_messages: 0,
            now,
        };
        let name = format!(
            "Memory: {}",
            project_root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        );
        let title = run.entry(json!({"type":"session_info"}), json!({"name":name}))?;
        run.record_with_prefix(json!({}), Some(title)).await?;
        Ok(run)
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    pub fn checkpoints(&self) -> &[SessionCheckpoint] {
        &self.checkpoints
    }
    pub fn metadata(&self) -> &Value {
        &self.metadata
    }

    pub async fn record(&mut self, update: Value) -> Result<()> {
        self.record_with_prefix(update, None).await
    }

    pub(super) async fn record_worker_model(
        &mut self,
        provider: &str,
        model_id: &str,
        thinking: &str,
    ) -> Result<()> {
        let model_change = self.entry(
            json!({"type":"model_change"}),
            json!({"provider":provider,"modelId":model_id}),
        )?;
        let thinking_change = self.entry(
            json!({"type":"thinking_level_change"}),
            json!({"thinkingLevel":thinking}),
        )?;
        let mut model = json!({"provider":provider,"id":model_id});
        if !thinking.is_empty() {
            model["thinking"] = thinking.into();
        }
        self.record_with_prefix(
            json!({"phase":"model","model":model}),
            [model_change, thinking_change],
        )
        .await
    }

    async fn record_with_prefix(
        &mut self,
        update: Value,
        prefix: impl IntoIterator<Item = Value>,
    ) -> Result<()> {
        if let Some(error) = &self.journal_error {
            return Err(Error::message(error));
        }
        let mut next = self.metadata.clone();
        for (key, value) in update.as_object().into_iter().flatten() {
            if !matches!(
                key.as_str(),
                "version" | "kind" | "sessionId" | "sessionFile" | "projectKey"
            ) {
                next[key] = value.clone();
            }
        }
        let marker = self.entry(
            json!({"type":"custom","customType":MEMORY_RUN_ENTRY,"data":next}),
            Value::Null,
        )?;
        let journal = prefix
            .into_iter()
            .chain([marker])
            .map(|entry| felan_json::to_string(&entry) + "\n")
            .collect::<String>();
        if let Err(error) = files(self.runtime.as_ref())?
            .append(&self.session_path, journal.as_bytes(), None)
            .await
        {
            self.journal_error = Some(error.to_string());
            return Err(error);
        }
        write_manifest(self.runtime.as_ref(), &self.directory, &next, false).await?;
        if let Some(checkpoints) = update.get("checkpoints") {
            self.checkpoints = serde_json::from_value(checkpoints.clone())
                .map_err(|error| Error::message(error.to_string()))?;
        }
        self.metadata = next;
        Ok(())
    }

    pub(super) async fn flush_worker_messages(&mut self, messages: Vec<Value>) -> Result<()> {
        if let Some(error) = &self.journal_error {
            return Err(Error::message(error));
        }
        let mut text = String::new();
        let end = messages.len();
        for mut message in messages.into_iter().skip(self.worker_messages) {
            if !matches!(
                message["role"].as_str(),
                Some("system" | "user" | "assistant" | "toolResult")
            ) {
                continue;
            }
            if message["role"] == "assistant"
                && let Some(error) = message["errorMessage"].as_str().filter(|s| !s.is_empty())
            {
                message["errorMessage"] = sanitize_diagnostic(error).into();
            }
            let mut fields = serde_json::Map::new();
            fields.insert("message".into(), message);
            let entry = self.entry(json!({"type":"message"}), Value::Object(fields))?;
            text.push_str(&felan_json::to_string(&entry));
            text.push('\n');
        }
        if !text.is_empty()
            && let Err(error) = files(self.runtime.as_ref())?
                .append(&self.session_path, text.as_bytes(), None)
                .await
        {
            self.journal_error = Some(error.to_string());
            return Err(error);
        }
        self.worker_messages = self.worker_messages.max(end);
        Ok(())
    }

    fn entry(&mut self, mut prefix: Value, fields: Value) -> Result<Value> {
        let id = loop {
            let id = Uuid::new_v4().simple().to_string()[..8].to_owned();
            if self.entry_ids.insert(id.clone()) {
                break id;
            }
        };
        prefix["id"] = json!(id);
        prefix["parentId"] = json!(self.parent);
        prefix["timestamp"] = json!(timestamp((self.now)())?);
        if let Value::Object(fields) = fields {
            for (key, value) in fields {
                prefix[key] = value;
            }
        }
        self.parent = Some(id);
        Ok(prefix)
    }

    pub async fn finish(
        &mut self,
        status: &str,
        error: Option<&str>,
        now: OffsetDateTime,
    ) -> Result<()> {
        let mut update = json!({"status":status,"finishedAt":timestamp(now)?});
        if let Some(error) = error {
            update["error"] = sanitize_diagnostic(error).into();
        }
        self.record(update).await?;
        remove_if_present(self.runtime.as_ref(), &self.workspace, true).await?;
        self.enforce_retention().await
    }

    pub async fn enforce_retention(&self) -> Result<()> {
        let mut location = self.location.clone();
        location.protected_run_ids.push(self.session_id.clone());
        prune_memory_runs(self.runtime.as_ref(), &location, 50)
            .await
            .map(|_| ())
    }

    pub async fn reconcile(
        runtime: &dyn AgentRuntime,
        location: &RunLocation,
        outcome: &Value,
        now: OffsetDateTime,
    ) -> Result<()> {
        let id = outcome["runId"]
            .as_str()
            .filter(|id| valid_run_id(id))
            .ok_or_else(|| Error::message("Invalid memory run identity"))?;
        let Some(mut metadata) = read_retained_metadata(runtime, location, id).await? else {
            return Ok(());
        };
        if metadata["projectKey"] != location.project_key {
            return Err(Error::message(
                "Retained memory identity does not match the project",
            ));
        }
        if !is_active(&metadata) {
            return Ok(());
        }
        let status = match outcome["status"].as_str() {
            Some("success") => "completed",
            Some("cancelled") => "cancelled",
            _ => "failed",
        };
        metadata["status"] = status.into();
        metadata["finishedAt"] = outcome["at"].clone();
        if status == "failed" {
            metadata["error"] =
                "The memory attempt failed before diagnostics were finalized".into();
        }
        reconcile_metadata(runtime, location, id, &metadata, now).await?;
        prune_memory_runs(runtime, location, 50).await.map(|_| ())
    }

    pub async fn reconcile_abandoned(
        runtime: &dyn AgentRuntime,
        location: &RunLocation,
        active: &[&str],
        now: OffsetDateTime,
    ) -> Result<()> {
        let runs = location.project_directory.join("runs");
        let fs = files(runtime)?;
        let Some(info) = inspect(fs, &runs).await? else {
            return Ok(());
        };
        if info.kind != FileKind::Directory {
            return Err(Error::message("Invalid retained memory directory"));
        }
        for name in list(runtime, &runs).await? {
            let id = name
                .to_str()
                .filter(|id| valid_run_id(id))
                .ok_or_else(|| Error::message("Invalid retained memory run entry"))?;
            if fs.inspect(&runs.join(id)).await?.kind != FileKind::Directory {
                return Err(Error::message("Invalid retained memory run directory"));
            }
            let mut metadata = read_retained_metadata(runtime, location, id)
                .await?
                .ok_or_else(|| Error::message("Retained memory metadata is missing"))?;
            if metadata["projectKey"] != location.project_key
                || active.contains(&id)
                || !is_active(&metadata)
            {
                continue;
            }
            metadata["status"] = "cancelled".into();
            metadata["finishedAt"] = timestamp(now)?.into();
            metadata["error"] = "The previous memory worker ended before completion was confirmed; evidence remains pending".into();
            reconcile_metadata(runtime, location, id, &metadata, now).await?;
        }
        prune_memory_runs(runtime, location, 50).await.map(|_| ())
    }
}

pub(super) fn valid_run_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

pub(super) fn is_active(metadata: &Value) -> bool {
    matches!(
        metadata["status"].as_str(),
        Some("started" | "worker_completed")
    )
}
pub(super) fn valid_status(metadata: &Value) -> bool {
    is_active(metadata)
        || matches!(
            metadata["status"].as_str(),
            Some("completed" | "failed" | "cancelled" | "blocked" | "interrupted")
        )
}

pub(super) fn has_identity(metadata: &Value, id: &str, key: &str) -> bool {
    metadata["version"].as_f64() == Some(1.0)
        && metadata["kind"] == "memory"
        && metadata["sessionId"] == id
        && metadata["projectKey"] == key
}

fn basename(value: &Value) -> Option<&str> {
    let name = value.as_str()?;
    (Path::new(name).file_name()?.to_str()? == name && !name.contains(['\\', '\0'])).then_some(name)
}

fn valid_metadata(metadata: &Value, id: &str) -> bool {
    let Some(key) = metadata["projectKey"].as_str() else {
        return false;
    };
    has_identity(metadata, id, key)
        && valid_run_id(id)
        && basename(&metadata["sessionFile"]).is_some()
        && metadata["projectRoot"].is_string()
        && super::coordinator::parse_date(&metadata["startedAt"]).is_some()
        && valid_status(metadata)
        && matches!(
            metadata["phase"].as_str(),
            Some("materialize" | "model" | "validate" | "publish")
        )
        && metadata["baseFingerprint"].is_string()
        && metadata["checkpoints"]
            .as_array()
            .is_some_and(|checkpoints| {
                checkpoints.iter().all(|checkpoint| {
                    checkpoint["sessionId"].is_string()
                        && checkpoint["sessionFile"].is_string()
                        && checkpoint["transcriptDigest"].is_string()
                        && checkpoint
                            .get("leafId")
                            .is_some_and(|leaf| leaf.is_null() || leaf.is_string())
                })
            })
        && metadata
            .get("finishedAt")
            .is_none_or(|value| super::coordinator::parse_date(value).is_some())
        && metadata.get("error").is_none_or(Value::is_string)
}

pub(super) async fn list(runtime: &dyn AgentRuntime, path: &Path) -> Result<Vec<PathBuf>> {
    let entries = runtime
        .list_files(
            path,
            &ListFilesOptions {
                include_directories: true,
                include_other: true,
                ..Default::default()
            },
        )
        .await?;
    if entries.iter().any(|entry| {
        entry
            .file_name()
            .is_none_or(|name| entry.as_os_str() != name)
    }) {
        return Err(Error::message("Invalid retained memory directory entry"));
    }
    Ok(entries)
}

async fn read_retained_metadata(
    runtime: &dyn AgentRuntime,
    location: &RunLocation,
    id: &str,
) -> Result<Option<Value>> {
    let fs = files(runtime)?;
    let runs = location.project_directory.join("runs");
    let directory = runs.join(id);
    for path in [&runs, &directory] {
        let Some(stat) = inspect(fs, path).await? else {
            return Ok(None);
        };
        if stat.kind != FileKind::Directory {
            return Err(Error::message("Invalid retained memory directory"));
        }
    }
    let snapshot = match fs
        .snapshot(&directory.join("manifest.json"), METADATA_BYTES)
        .await
    {
        Ok(snapshot) => snapshot,
        Err(error) if super::lock::has_code(&error, "ENOENT") => return Ok(None),
        Err(error) => return Err(error),
    };
    if snapshot.truncated {
        return Err(Error::message("Invalid retained memory metadata"));
    }
    let parsed = felan_json::parse(&decode_text(&snapshot.content))
        .map_err(|error| Error::message(error.to_string()))?;
    if !valid_metadata(&parsed, id) {
        return Err(Error::message("Invalid retained memory metadata"));
    }
    Ok(Some(parsed))
}

async fn write_new(runtime: &dyn AgentRuntime, path: &Path, text: &str) -> Result<()> {
    runtime
        .write_file(
            path,
            text.as_bytes(),
            &FileWriteOptions {
                no_follow: true,
                exclusive: true,
                ..Default::default()
            },
        )
        .await
}

async fn write_manifest(
    runtime: &dyn AgentRuntime,
    directory: &Path,
    metadata: &Value,
    bounded: bool,
) -> Result<()> {
    let path = directory.join("manifest.json");
    let temporary = directory.join(format!("manifest.json.{}.tmp", Uuid::new_v4()));
    let result = async {
        let text = felan_json::to_string_pretty(metadata) + "\n";
        if bounded && text.len() > METADATA_BYTES {
            return Err(Error::message("Invalid retained memory metadata"));
        }
        write_new(runtime, &temporary, &text).await?;
        files(runtime)?.move_file(&temporary, &path).await
    }
    .await;
    remove_if_present(runtime, &temporary, false).await?;
    result
}

async fn reconcile_metadata(
    runtime: &dyn AgentRuntime,
    location: &RunLocation,
    id: &str,
    metadata: &Value,
    now: OffsetDateTime,
) -> Result<()> {
    if !valid_metadata(metadata, id) {
        return Err(Error::message("Invalid retained memory metadata"));
    }
    let fs = files(runtime)?;
    let directory = location.project_directory.join("runs").join(id);
    if fs.inspect(&directory).await?.kind != FileKind::Directory {
        return Err(Error::message("Invalid retained memory run directory"));
    }
    if fs.inspect(&location.session_directory).await?.kind != FileKind::Directory {
        return Err(Error::message("Invalid retained memory session directory"));
    }
    let session = location.session_directory.join(
        basename(&metadata["sessionFile"])
            .ok_or_else(|| Error::message("Invalid retained memory metadata"))?,
    );
    let snapshot = fs.snapshot(&session, SESSION_BYTES).await?;
    if snapshot.truncated {
        return Err(Error::message(
            "Invalid or oversized retained memory session file",
        ));
    }
    let text = decode_text(&snapshot.content);
    let (parent, latest) = inspect_transcript(&text, id, metadata)?;
    if latest["status"] != metadata["status"] || latest["finishedAt"] != metadata["finishedAt"] {
        let marker = json!({"type":"custom","customType":MEMORY_RUN_ENTRY,"data":metadata,"id":Uuid::new_v4().to_string(),"parentId":parent,"timestamp":timestamp(now)?});
        fs.append(
            &session,
            (felan_json::to_string(&marker) + "\n").as_bytes(),
            Some(&snapshot.info),
        )
        .await?;
    }
    write_manifest(runtime, &directory, metadata, true).await?;
    let workspace = directory.join("workspace");
    if let Some(info) = inspect(fs, &workspace).await? {
        if !matches!(info.kind, FileKind::Directory | FileKind::Symlink) {
            return Err(Error::message("Invalid retained memory workspace"));
        }
        remove_if_present(runtime, &workspace, info.kind == FileKind::Directory).await?;
    }
    Ok(())
}

fn inspect_transcript(text: &str, id: &str, metadata: &Value) -> Result<(Option<String>, Value)> {
    let incomplete = text
        .strip_suffix('\n')
        .ok_or_else(|| Error::message("Retained memory session is incomplete"))?;
    let mut lines = incomplete.split('\n');
    let header = lines
        .next()
        .and_then(|line| felan_json::parse(line).ok())
        .unwrap_or_default();
    if header["type"] != "session" || header["id"] != id || header["cwd"] != metadata["projectRoot"]
    {
        return Err(Error::message(
            "Retained memory session identity does not match its metadata",
        ));
    }
    let mut ids = HashSet::new();
    let mut parent = None;
    let mut latest = Value::Null;
    for line in lines {
        let invalid = || Error::message("Invalid retained memory session entries");
        let entry = felan_json::parse(line).map_err(|_| invalid())?;
        let entry_id = entry["id"].as_str().ok_or_else(invalid)?;
        if !entry["type"].is_string()
            || ids.contains(entry_id)
            || entry.get("parentId").is_none_or(|value| {
                !value.is_null() && value.as_str().is_none_or(|parent| !ids.contains(parent))
            })
        {
            return Err(invalid());
        }
        ids.insert(entry_id.to_owned());
        parent = Some(entry_id.to_owned());
        let is_marker = entry["type"] == "custom" && entry["customType"] == MEMORY_RUN_ENTRY;
        let data = &entry["data"];
        if is_marker
            && valid_metadata(data, id)
            && ["sessionFile", "projectKey", "projectRoot"]
                .iter()
                .all(|key| data[key] == metadata[key])
        {
            latest = data.clone();
        } else if latest.is_null()
            && !matches!(
                entry["type"].as_str(),
                Some("session_info" | "model_change" | "thinking_level_change")
            )
        {
            return Err(Error::message(
                "Retained memory session ownership is unverified",
            ));
        }
    }
    if latest.is_null() {
        return Err(Error::message(
            "Retained memory session ownership is unverified",
        ));
    }
    Ok((parent, latest))
}

pub fn memory_run_usage(entries: &[Value]) -> Option<Value> {
    sum_usage(entries.iter().filter_map(|entry| {
        if entry["type"] == "compaction" {
            Some(&entry["usage"])
        } else if entry["type"] == "message" {
            assistant_usage(&entry["message"])
        } else {
            None
        }
    }))
}

pub(super) fn worker_usage(messages: &[Value]) -> Option<Value> {
    sum_usage(messages.iter().filter_map(assistant_usage))
}

fn assistant_usage(message: &Value) -> Option<&Value> {
    (message["role"] == "assistant").then(|| &message["usage"])
}

fn sum_usage<'a>(usages: impl Iterator<Item = &'a Value>) -> Option<Value> {
    let mut result = json!({});
    for usage in usages {
        for (key, value) in ["input", "output", "cacheRead", "cacheWrite", "totalTokens"]
            .map(|key| (key, &usage[key]))
            .into_iter()
            .chain([("costUsd", &usage["cost"]["total"])])
        {
            if let Some(value) = value
                .as_f64()
                .filter(|value| value.is_finite() && *value >= 0.0)
            {
                result[key] = json!(result[key].as_f64().unwrap_or(0.0) + value);
            }
        }
    }
    (!result.as_object().is_some_and(serde_json::Map::is_empty)).then_some(result)
}
