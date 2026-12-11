use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use felan_extension::services::HostWorker;
use felan_runtime::{AgentRuntime, Error, FileKind, FileWriteOptions, ListFilesOptions, Result};
use felan_session::{SessionEntry, Sources, SystemSources, Transcript};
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
    transcript: Transcript,
    journal_error: Option<String>,
    appended: usize,
    sources: RunSources,
}

#[derive(Clone, Copy)]
struct RunSources(fn() -> OffsetDateTime);

impl Sources for RunSources {
    fn session_id(&mut self) -> std::io::Result<String> {
        SystemSources.session_id()
    }
    fn entry_uuid(&mut self) -> String {
        SystemSources.entry_uuid()
    }
    fn now_ms(&mut self) -> i64 {
        ((self.0)().unix_timestamp_nanos() / 1_000_000) as i64
    }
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
        let sources = RunSources(now);
        let transcript = Transcript::in_memory_with(
            project_root,
            Default::default(),
            vec![],
            Box::new(sources),
        )?;
        let id = transcript.session_id().to_owned();
        let header = transcript
            .header()
            .ok_or_else(|| Error::message("Missing memory run transcript header"))?;
        let time = header["timestamp"].as_str().unwrap_or_default();
        let filename = format!("{}_{}.jsonl", time.replace([':', '.'], "-"), id);
        let session_path = location.session_directory.join(&filename);
        write_new(
            runtime.as_ref(),
            &session_path,
            &(felan_json::to_string(header) + "\n"),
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
            transcript,
            journal_error: None,
            appended: 0,
            sources,
        };
        let name = format!(
            "Memory: {}",
            project_root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        );
        run.transcript.append_session_info(&name)?;
        run.record(json!({})).await?;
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
        self.record_entry(update, None).await
    }

    pub(super) async fn record_worker(
        &mut self,
        worker: &dyn HostWorker,
        update: Value,
    ) -> Result<()> {
        self.record_entry(update, Some(worker)).await
    }

    async fn record_entry(&mut self, update: Value, worker: Option<&dyn HostWorker>) -> Result<()> {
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
        let entries = if let Some(worker) = worker {
            worker
                .append_custom_entry(MEMORY_RUN_ENTRY, Some(next.clone()))
                .map_err(Error::message)?;
            worker.transcript_entries().map_err(Error::message)?
        } else {
            self.transcript
                .append_custom_entry(MEMORY_RUN_ENTRY, Some(next.clone()))?;
            self.transcript.shared_entries()
        };
        self.flush_entries(&entries).await?;
        write_manifest(self.runtime.as_ref(), &self.directory, &next, false).await?;
        if let Some(checkpoints) = update.get("checkpoints") {
            self.checkpoints = serde_json::from_value(checkpoints.clone())
                .map_err(|error| Error::message(error.to_string()))?;
        }
        self.metadata = next;
        Ok(())
    }

    pub(super) async fn flush_worker(&mut self, worker: &dyn HostWorker) -> Result<()> {
        let entries = worker.transcript_entries().map_err(Error::message)?;
        self.flush_entries(&entries).await
    }

    pub(super) async fn resume_worker_transcript(&mut self, worker: &dyn HostWorker) -> Result<()> {
        let entries = worker.transcript_entries().map_err(Error::message)?;
        // The worker closes before validation and publication record their results.
        let file = self
            .transcript
            .header()
            .into_iter()
            .chain(entries.iter().map(Arc::as_ref))
            .cloned()
            .collect();
        self.transcript = Transcript::in_memory_with(
            self.transcript.cwd(),
            Default::default(),
            file,
            Box::new(self.sources),
        )?;
        self.flush_entries(&entries).await
    }

    async fn flush_entries(&mut self, entries: &[Arc<SessionEntry>]) -> Result<()> {
        if let Some(error) = &self.journal_error {
            return Err(Error::message(error));
        }
        let mut text = String::new();
        for entry in entries.iter().skip(self.appended) {
            let message = &entry["message"];
            if entry["type"] == "message"
                && message["role"] == "assistant"
                && let Some(error) = message["errorMessage"].as_str().filter(|s| !s.is_empty())
            {
                let mut sanitized = entry.as_ref().clone();
                sanitized["message"]["errorMessage"] = sanitize_diagnostic(error).into();
                text.push_str(&felan_json::to_string(&sanitized));
            } else {
                text.push_str(&felan_json::to_string(entry));
            }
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
        self.appended = entries.len();
        Ok(())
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
    transcript_usage(entries.iter())
}

pub(super) fn transcript_usage<'a>(entries: impl Iterator<Item = &'a Value>) -> Option<Value> {
    sum_usage(entries.filter_map(|entry| {
        if entry["type"] == "compaction" {
            Some(&entry["usage"])
        } else if entry["type"] == "message" {
            assistant_usage(&entry["message"])
        } else {
            None
        }
    }))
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
