use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

use felan_runtime::{AgentRuntime, Error, FileKind, Result, RuntimeFileInfo};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;

use super::{
    hydration::decode_text,
    lock::{files, has_code, resolve},
    run::{
        MEMORY_RUN_ENTRY, METADATA_BYTES, RunLocation, has_identity, is_active, list, valid_status,
    },
};
use crate::checkpoint::locale_compare;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetentionResult {
    pub terminal_runs: usize,
    pub over_limit: bool,
}

struct Entry {
    path: PathBuf,
    stat: RuntimeFileInfo,
}

struct OwnedRun {
    id: String,
    active: bool,
    at: OffsetDateTime,
    manifest: String,
    session: Entry,
    files: Vec<Entry>,
    directories: Vec<Entry>,
    safe: bool,
}

pub async fn prune_memory_runs(
    runtime: &dyn AgentRuntime,
    location: &RunLocation,
    limit: usize,
) -> Result<RetentionResult> {
    if limit as u64 > 9_007_199_254_740_991 {
        return Err(Error::message(
            "Memory retention maxCompletedRuns must be a nonnegative safe integer",
        ));
    }
    if location.project_key.is_empty()
        || location.project_directory.as_os_str().is_empty()
        || location.session_directory.as_os_str().is_empty()
    {
        return Err(Error::message(
            "Memory retention requires project and session directories and a project key",
        ));
    }
    let project = root(
        runtime,
        &resolve(runtime.cwd(), &location.project_directory),
    )
    .await?;
    let sessions = root(
        runtime,
        &resolve(runtime.cwd(), &location.session_directory),
    )
    .await?;
    let runs = match &project {
        Some(project) => root(runtime, &project.path.join("runs")).await?,
        None => None,
    };
    let roots = [&project, &sessions, &runs]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let (Some(runs), Some(sessions)) = (&runs, &sessions) else {
        return Ok(RetentionResult {
            terminal_runs: 0,
            over_limit: false,
        });
    };
    let mut retained = inventory(runtime, runs, sessions, &location.project_key).await?;
    let mut count = retained.iter().filter(|run| !run.active).count();
    retained.sort_by(|left, right| {
        left.at
            .cmp(&right.at)
            .then_with(|| locale_compare(&left.id, &right.id))
    });
    for run in retained {
        if count <= limit {
            break;
        }
        if run.active || !run.safe || location.protected_run_ids.contains(&run.id) {
            continue;
        }
        if !matches_directories(runtime, &roots).await? {
            return Err(Error::message("Memory retention directories changed"));
        }
        let Some(current) =
            owned_run(runtime, runs, sessions, &run.id, &location.project_key).await?
        else {
            continue;
        };
        if current.active || !current.safe || !same_run(&run, &current) {
            continue;
        }
        remove_run(runtime, &current, &roots).await?;
        count -= 1;
    }
    if !matches_directories(runtime, &roots).await? {
        return Err(Error::message("Memory retention directories changed"));
    }
    let count = inventory(runtime, runs, sessions, &location.project_key)
        .await?
        .iter()
        .filter(|run| !run.active)
        .count();
    Ok(RetentionResult {
        terminal_runs: count,
        over_limit: count > limit,
    })
}

async fn inventory(
    runtime: &dyn AgentRuntime,
    runs: &Entry,
    sessions: &Entry,
    project_key: &str,
) -> Result<Vec<OwnedRun>> {
    let mut retained = Vec::new();
    for name in list(runtime, &runs.path).await? {
        if let Some(id) = name.to_str().filter(|id| valid_uuid(id))
            && let Some(run) = owned_run(runtime, runs, sessions, id, project_key).await?
        {
            retained.push(run);
        }
    }
    Ok(retained)
}

async fn root(runtime: &dyn AgentRuntime, path: &Path) -> Result<Option<Entry>> {
    let Some(entry) = entry_at(runtime, path).await? else {
        return Ok(None);
    };
    if entry.stat.kind != FileKind::Directory {
        return Err(Error::message(
            "Memory retention requires real directories, not symlinks or files",
        ));
    }
    let canonical = files(runtime)?.canonical_path(path).await?;
    let matching = entry_at(runtime, &canonical)
        .await?
        .filter(|canonical| same_node(&entry, canonical));
    matching
        .map(Some)
        .ok_or_else(|| Error::message("Memory retention directory changed"))
}

async fn owned_run(
    runtime: &dyn AgentRuntime,
    runs: &Entry,
    sessions: &Entry,
    id: &str,
    key: &str,
) -> Result<Option<OwnedRun>> {
    let Some(directory) = entry_at(runtime, &runs.path.join(id))
        .await?
        .filter(|entry| entry.stat.kind == FileKind::Directory)
    else {
        return Ok(None);
    };
    let Some((manifest, manifest_text)) =
        prefix(runtime, &directory.path.join("manifest.json"), true).await?
    else {
        return Ok(None);
    };
    let Ok(data) = felan_json::parse(&manifest_text) else {
        return Ok(None);
    };
    if !has_identity(&data, id, key) || !valid_status(&data) {
        return Ok(None);
    }
    let Some(started) = iso_timestamp(&data["startedAt"]) else {
        return Ok(None);
    };
    let at = match data.get("finishedAt") {
        Some(value) => match iso_timestamp(value) {
            Some(at) if at >= started => at,
            _ => return Ok(None),
        },
        None => started,
    };
    let Some(name) = data["sessionFile"]
        .as_str()
        .filter(|name| session_file(name))
    else {
        return Ok(None);
    };
    let path = sessions.path.join(name);
    if path.starts_with(&directory.path) {
        return Ok(None);
    }
    let Some((session, session_text)) = prefix(runtime, &path, false).await? else {
        return Ok(None);
    };
    if !initial_identity(&session_text, id, key) {
        return Ok(None);
    }
    let mut directories = vec![directory];
    let mut files = Vec::new();
    let mut index = 0;
    let mut safe = true;
    while index < directories.len() {
        if !matches_directories(runtime, &directories.iter().collect::<Vec<_>>()).await? {
            return Ok(None);
        }
        let path = directories[index].path.clone();
        for name in list(runtime, &path).await? {
            let Some(entry) = entry_at(runtime, &path.join(name)).await? else {
                return Ok(None);
            };
            match entry.stat.kind {
                FileKind::Directory => directories.push(entry),
                FileKind::File => files.push(entry),
                _ => safe = false,
            }
        }
        index += 1;
    }
    if !matches_directories(runtime, &directories.iter().collect::<Vec<_>>()).await?
        || !files
            .iter()
            .any(|entry| manifest.path == entry.path && unchanged(&manifest, entry))
    {
        return Ok(None);
    }
    Ok(Some(OwnedRun {
        id: id.into(),
        active: is_active(&data),
        at,
        manifest: manifest_text,
        session,
        files,
        directories,
        safe,
    }))
}

fn initial_identity(text: &str, id: &str, key: &str) -> bool {
    let Some((complete, _)) = text.rsplit_once('\n') else {
        return false;
    };
    let mut lines = complete.split('\n');
    let Some(header) = lines.next().and_then(|line| felan_json::parse(line).ok()) else {
        return false;
    };
    if header["type"] != "session" || header["id"] != id {
        return false;
    }
    for line in lines {
        let Ok(entry) = felan_json::parse(line) else {
            return false;
        };
        if entry["type"] == "custom" && entry["customType"] == MEMORY_RUN_ENTRY {
            return has_identity(&entry["data"], id, key);
        }
        if !matches!(
            entry["type"].as_str(),
            Some("session_info" | "model_change" | "thinking_level_change")
        ) {
            return false;
        }
    }
    false
}

fn valid_uuid(id: &str) -> bool {
    static UUID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i-u)^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$",
        )
        .unwrap()
    });
    UUID.is_match(id)
}

fn session_file(name: &str) -> bool {
    name.ends_with(".jsonl")
        && !name
            .bytes()
            .any(|byte| matches!(byte, b'/' | b'\\' | b':' | 0..=31 | 127))
}

fn iso_timestamp(value: &Value) -> Option<OffsetDateTime> {
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u)^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,3})?(?:Z|[+-]\d{2}:\d{2})$")
            .unwrap()
    });
    ISO.is_match(value.as_str()?)
        .then(|| super::coordinator::parse_date(value))
        .flatten()
}

async fn prefix(
    runtime: &dyn AgentRuntime,
    path: &Path,
    whole: bool,
) -> Result<Option<(Entry, String)>> {
    match files(runtime)?.snapshot(path, METADATA_BYTES).await {
        Ok(snapshot) if !(whole && snapshot.truncated) => Ok(Some((
            Entry {
                path: path.into(),
                stat: snapshot.info,
            },
            decode_text(&snapshot.content),
        ))),
        Ok(_) => Ok(None),
        Err(error) if unavailable(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

async fn entry_at(runtime: &dyn AgentRuntime, path: &Path) -> Result<Option<Entry>> {
    match files(runtime)?.inspect(path).await {
        Ok(stat) => Ok(Some(Entry {
            path: path.into(),
            stat,
        })),
        Err(error) if unavailable(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn unavailable(error: &Error) -> bool {
    ["ENOENT", "ENOTDIR", "ELOOP"]
        .iter()
        .any(|code| has_code(error, code))
}
fn same_node(left: &Entry, right: &Entry) -> bool {
    left.stat.kind == right.stat.kind && left.stat.identity == right.stat.identity
}
fn unchanged(left: &Entry, right: &Entry) -> bool {
    same_node(left, right)
        && left.stat.size == right.stat.size
        && left.stat.modified_at == right.stat.modified_at
}

fn same_run(left: &OwnedRun, right: &OwnedRun) -> bool {
    left.manifest == right.manifest
        && unchanged(&left.session, &right.session)
        && left.files.len() == right.files.len()
        && left.directories.len() == right.directories.len()
        && left.files.iter().all(|entry| {
            right
                .files
                .iter()
                .any(|other| other.path == entry.path && unchanged(entry, other))
        })
        && left.directories.iter().all(|entry| {
            right
                .directories
                .iter()
                .any(|other| other.path == entry.path && same_node(entry, other))
        })
}

async fn matches_directories(runtime: &dyn AgentRuntime, entries: &[&Entry]) -> Result<bool> {
    for entry in entries {
        if !entry_at(runtime, &entry.path)
            .await?
            .is_some_and(|current| same_node(entry, &current))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn unchanged_session(runtime: &dyn AgentRuntime, run: &OwnedRun) -> Result<bool> {
    Ok(entry_at(runtime, &run.session.path)
        .await?
        .is_some_and(|current| unchanged(&run.session, &current)))
}

async fn remove_run(runtime: &dyn AgentRuntime, run: &OwnedRun, roots: &[&Entry]) -> Result<()> {
    let fs = files(runtime)?;
    let manifest = run
        .directories
        .first()
        .ok_or_else(|| Error::message("Missing retained memory run directory"))?
        .path
        .join("manifest.json");
    let files = run
        .files
        .iter()
        .filter(|entry| entry.path != manifest)
        .chain(run.files.iter().filter(|entry| entry.path == manifest));
    let directories = || roots.iter().copied().chain(&run.directories);
    for file in files {
        if !entry_at(runtime, &file.path)
            .await?
            .is_some_and(|current| unchanged(file, &current))
            || !matches_directories(
                runtime,
                &directories()
                    .filter(|entry| file.path.starts_with(&entry.path))
                    .collect::<Vec<_>>(),
            )
            .await?
            || !matches_directories(runtime, roots).await?
            || !unchanged_session(runtime, run).await?
        {
            return Err(Error::message("Memory run changed during retention"));
        }
        runtime.remove(&file.path, false).await?;
    }
    for directory in run.directories.iter().rev() {
        if !matches_directories(
            runtime,
            &directories()
                .filter(|entry| directory.path.starts_with(&entry.path))
                .collect::<Vec<_>>(),
        )
        .await?
        {
            return Err(Error::message(
                "Memory run directory changed during retention",
            ));
        }
        fs.remove_empty_directory(&directory.path).await?;
    }
    if !matches_directories(runtime, roots).await? || !unchanged_session(runtime, run).await? {
        return Err(Error::message("Memory session changed during retention"));
    }
    runtime.remove(&run.session.path, false).await
}
