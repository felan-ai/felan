use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use felan_runtime::{
    AgentRuntime, Error, ExecOptions, FileKind, FileWriteOptions, ListFilesOptions, Result,
    RuntimeFiles,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::{
    Date, OffsetDateTime, format_description::well_known::Rfc3339, macros::format_description,
};
use uuid::Uuid;

use super::{
    hydration::{decode_text, remove_if_present},
    lease::acquire_local_memory_lease,
    lock::{files, has_code, inspect, resolve, suffix},
};
use crate::{input_materializer::valid_digest, schema::js_trim};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMemoryProject {
    pub canonical_root: PathBuf,
    pub key: String,
}

pub async fn resolve_local_memory_project(
    runtime: &dyn AgentRuntime,
    cwd: &Path,
) -> LocalMemoryProject {
    let cwd = canonical_path(runtime, cwd).await;
    let git_root = runtime
        .exec(
            "git",
            &["rev-parse".into(), "--show-toplevel".into()],
            &ExecOptions {
                cwd: Some(cwd.clone()),
                timeout: Some(5_000),
                ..Default::default()
            },
        )
        .await
        .ok()
        .map(|r| js_trim(&r.stdout).to_owned())
        .filter(|s| !s.is_empty());
    let canonical_root = canonical_path(
        runtime,
        git_root.as_deref().map_or(cwd.as_path(), Path::new),
    )
    .await;
    LocalMemoryProject {
        key: key(&canonical_root),
        canonical_root,
    }
}

pub fn local_memory_project_directory(agent_dir: &Path, project: &LocalMemoryProject) -> PathBuf {
    agent_dir.join("memory/v1/projects").join(&project.key)
}

pub async fn discover_local_memory_projects(
    runtime: Arc<dyn AgentRuntime>,
    agent_dir: &Path,
) -> Result<Vec<LocalMemoryProject>> {
    let root = resolve(runtime.cwd(), agent_dir).join("memory/v1/projects");
    let fs = files(runtime.as_ref())?;
    let mut projects = Vec::new();
    for name in list_directories(runtime.as_ref(), fs, &root).await? {
        if !valid_digest(&name) {
            continue;
        }
        let directory = root.join(&name);
        let project = match read_project(runtime.cwd(), fs, &directory, &name).await {
            Ok(None) => backfill_project(runtime.clone(), &directory, &name).await,
            existing => existing,
        };
        if let Ok(Some(project)) = project {
            projects.push(project);
        }
    }
    Ok(projects)
}

async fn read_project(
    cwd: &Path,
    fs: &dyn RuntimeFiles,
    directory: &Path,
    name: &str,
) -> Result<Option<LocalMemoryProject>> {
    let Some(data) = read_json(fs, &directory.join("project.json"), 64 * 1024).await? else {
        return Ok(None);
    };
    project_from_root(cwd, name, &data["canonicalRoot"])
        .filter(|_| data["version"].as_f64() == Some(1.0))
        .map(Some)
        .ok_or_else(|| Error::message("Invalid local memory project metadata"))
}

async fn backfill_project(
    runtime: Arc<dyn AgentRuntime>,
    directory: &Path,
    name: &str,
) -> Result<Option<LocalMemoryProject>> {
    let fs = files(runtime.as_ref())?;
    let runs = directory.join("runs");
    let mut newest = None;
    for id in list_directories(runtime.as_ref(), fs, &runs).await? {
        if id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            continue;
        }
        let path = runs.join(&id).join("manifest.json");
        let Ok(Some(data)) = read_json(fs, &path, 1024 * 1024).await else {
            continue;
        };
        if data["version"].as_f64() != Some(1.0)
            || data["kind"] != "memory"
            || data["sessionId"] != id
            || data["projectKey"] != name
        {
            continue;
        }
        if let Some(started_at) = data["startedAt"].as_str().and_then(parse_started_at)
            && newest.as_ref().is_none_or(|(date, _)| started_at > *date)
            && let Some(project) = project_from_root(runtime.cwd(), name, &data["projectRoot"])
        {
            newest = Some((started_at, project));
        }
    }
    let Some((_, project)) = newest else {
        return Ok(None);
    };
    let Some(mut lease) =
        acquire_local_memory_lease(runtime.clone(), directory, Default::default()).await?
    else {
        return Ok(Some(project));
    };
    let path = directory.join("project.json");
    let temp = suffix(&path, &format!(".{}.tmp", Uuid::new_v4()));
    let result = async {
        if let Some(existing) = read_project(runtime.cwd(), fs, directory, name).await? {
            return Ok(Some(existing));
        }
        let data = json!({"version": 1, "canonicalRoot": project.canonical_root});
        runtime
            .write_file(
                &temp,
                format!("{}\n", felan_json::to_string_pretty(&data)).as_bytes(),
                &FileWriteOptions {
                    no_follow: true,
                    exclusive: true,
                    ..Default::default()
                },
            )
            .await?;
        if !lease.verify().await? {
            return Err(Error::message("Memory writer lease was lost"));
        }
        fs.move_file(&temp, &path).await?;
        Ok(Some(project))
    }
    .await;
    let cleanup = remove_if_present(runtime.as_ref(), &temp, false).await;
    lease.release().await?;
    cleanup?;
    result
}

fn project_from_root(cwd: &Path, name: &str, value: &Value) -> Option<LocalMemoryProject> {
    let root = Path::new(value.as_str().filter(|r| !r.contains('\0'))?);
    (root.is_absolute() && resolve(cwd, root).as_os_str() == root.as_os_str() && key(root) == name)
        .then(|| LocalMemoryProject {
            canonical_root: root.to_path_buf(),
            key: name.to_owned(),
        })
}

async fn read_json(fs: &dyn RuntimeFiles, path: &Path, max_bytes: usize) -> Result<Option<Value>> {
    let snapshot = match fs.snapshot(path, max_bytes).await {
        Ok(snapshot) => snapshot,
        Err(error) if has_code(&error, "ENOENT") => return Ok(None),
        Err(error) => return Err(error),
    };
    if snapshot.truncated {
        return Err(Error::message("Local memory metadata is too large"));
    }
    let value = felan_json::parse(&decode_text(&snapshot.content))
        .map_err(|error| Error::message(error.to_string()))?;
    if !value.is_object() {
        return Err(Error::message("Invalid local memory metadata"));
    }
    Ok(Some(value))
}

async fn list_directories(
    runtime: &dyn AgentRuntime,
    fs: &dyn RuntimeFiles,
    parent: &Path,
) -> Result<Vec<String>> {
    if inspect(fs, parent)
        .await?
        .is_none_or(|stat| stat.kind != FileKind::Directory)
    {
        return Ok(Vec::new());
    }
    let mut entries = match runtime
        .list_files(
            parent,
            &ListFilesOptions {
                include_directories: true,
                include_other: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(entries) => entries,
        Err(error) if has_code(&error, "ENOENT") => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    entries.sort_unstable();
    let mut directories = Vec::new();
    for entry in entries {
        let Some(name) = entry
            .to_str()
            .filter(|name| !matches!(*name, "" | "." | "..") && !name.contains(['/', '\\']))
        else {
            continue;
        };
        if inspect(fs, &parent.join(name))
            .await
            .is_ok_and(|s| s.is_some_and(|s| s.kind == FileKind::Directory))
        {
            directories.push(name.to_owned());
        }
    }
    Ok(directories)
}

fn parse_started_at(date: &str) -> Option<i128> {
    let instant = OffsetDateTime::parse(date, &Rfc3339).ok().or_else(|| {
        Date::parse(date, format_description!("[year]-[month]-[day]"))
            .ok()
            .map(|date| date.midnight().assume_utc())
    })?;
    Some(instant.unix_timestamp_nanos().div_euclid(1_000_000))
}

fn key(root: &Path) -> String {
    hex::encode(Sha256::digest(root.to_string_lossy().as_bytes()))
}
async fn canonical_path(runtime: &dyn AgentRuntime, path: &Path) -> PathBuf {
    let path = resolve(runtime.cwd(), path);
    if let Some(fs) = runtime.files()
        && let Ok(canonical) = fs.canonical_path(&path).await
    {
        return canonical;
    }
    path
}
