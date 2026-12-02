use std::path::{Path, PathBuf};

use felan_runtime::{AgentRuntime, ExecOptions, FileKind, ListFilesOptions, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    hydration::decode_text,
    lock::{files, inspect, resolve},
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
    runtime: &dyn AgentRuntime,
    agent_dir: &Path,
) -> Result<Vec<LocalMemoryProject>> {
    let root = agent_dir.join("memory/v1/projects");
    let fs = files(runtime)?;
    if inspect(fs, &root)
        .await?
        .is_none_or(|stat| stat.kind != FileKind::Directory)
    {
        return Ok(Vec::new());
    }
    let mut projects = Vec::new();
    for name in runtime
        .list_files(
            &root,
            &ListFilesOptions {
                include_directories: true,
                ..Default::default()
            },
        )
        .await?
    {
        let Some(name) = name.to_str().filter(|v| valid_digest(v)) else {
            continue;
        };
        let dir = root.join(name);
        if !inspect(fs, &dir)
            .await
            .is_ok_and(|s| s.is_some_and(|s| s.kind == FileKind::Directory))
        {
            continue;
        }
        let Ok(snapshot) = fs.snapshot(&dir.join("project.json"), 64 * 1024).await else {
            continue;
        };
        if snapshot.truncated {
            continue;
        }
        let Ok(data) = felan_json::parse(&decode_text(&snapshot.content)) else {
            continue;
        };
        let Some(canonical_root) = data["canonicalRoot"]
            .as_str()
            .filter(|r| !r.contains('\0'))
            .map(Path::new)
        else {
            continue;
        };
        if data["version"].as_f64() == Some(1.0)
            && canonical_root.is_absolute()
            && resolve(runtime.cwd(), canonical_root).as_os_str() == canonical_root.as_os_str()
            && key(canonical_root) == name
        {
            projects.push(LocalMemoryProject {
                canonical_root: canonical_root.to_path_buf(),
                key: name.to_owned(),
            });
        }
    }
    Ok(projects)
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
