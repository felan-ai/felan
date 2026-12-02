use std::path::Path;

use felan_runtime::{AgentRuntime, Error, FileKind, FileWriteOptions, ListFilesOptions, Result};
use uuid::Uuid;

use super::lock::{files, has_code, inspect};
use crate::{
    contracts::{DEFAULT_MEMORY_ARTIFACT_LIMITS, MemoryArtifact, MemoryFile, MemorySnapshot},
    validation::{MemoryValidationOptions, ValidationMode, assert_valid_memory_artifact},
};

pub async fn read_memory_directory(
    runtime: &dyn AgentRuntime,
    root: &Path,
    options: &MemoryValidationOptions<'_>,
) -> Result<MemoryArtifact> {
    let fs = files(runtime)?;
    if fs.inspect(root).await?.kind != FileKind::Directory {
        return Err(Error::message("Memory root must be a regular directory"));
    }
    let mut list = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let limits = options.limits.unwrap_or(DEFAULT_MEMORY_ARTIFACT_LIMITS);
    let mut total = 0usize;
    let total_error = || {
        Error::message(format!(
            "Memory directory exceeds the {}-byte limit",
            limits.max_total_bytes
        ))
    };
    while let Some(dir) = stack.pop() {
        for name in runtime
            .list_files(
                &dir,
                &ListFilesOptions {
                    include_directories: true,
                    include_other: true,
                    ..Default::default()
                },
            )
            .await?
        {
            if name.components().count() != 1 || name.file_name().is_none() {
                return Err(Error::message("Invalid memory directory entry"));
            }
            let path = dir.join(&name);
            let relative = path
                .strip_prefix(root)
                .map_err(|error| Error::message(error.to_string()))?;
            let relative = relative
                .components()
                .map(|p| p.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            match fs.inspect(&path).await?.kind {
                FileKind::Directory => stack.push(path),
                FileKind::File
                    if options.mode == ValidationMode::Read && name == Path::new(".DS_Store") => {}
                FileKind::File => {
                    let bytes = fs.snapshot(&path, limits.max_total_bytes).await?;
                    if bytes.truncated {
                        return Err(total_error());
                    }
                    let content = decode_text(&bytes.content);
                    total = total.saturating_add(content.len());
                    if total > limits.max_total_bytes {
                        return Err(total_error());
                    }
                    list.push(MemoryFile {
                        path: relative,
                        content,
                    });
                }
                _ => {
                    return Err(Error::message(format!(
                        "Unsafe memory entry type: {relative}"
                    )));
                }
            }
        }
    }
    assert_valid_memory_artifact(
        MemoryArtifact {
            version: 1,
            files: list,
        },
        options,
    )
    .map_err(Error::message)
}

pub async fn hydrate_memory_directory(
    runtime: &dyn AgentRuntime,
    artifact: MemoryArtifact,
    target: &Path,
    options: &MemoryValidationOptions<'_>,
    replace: bool,
) -> Result<()> {
    let normalized = assert_valid_memory_artifact(artifact, options).map_err(Error::message)?;
    let fs = files(runtime)?;
    let parent = target
        .parent()
        .ok_or_else(|| Error::message("Invalid memory target"))?;
    fs.ensure_private_directory(parent, true).await?;
    let existing = inspect(fs, target).await?;
    if existing
        .as_ref()
        .is_some_and(|stat| stat.kind == FileKind::Symlink)
    {
        return Err(Error::message("Refusing to hydrate through a symlink"));
    }
    if existing.is_some() && !replace {
        return Err(Error::message(format!(
            "Memory target already exists: {}",
            target.display()
        )));
    }
    let stage = parent.join(format!(".memory-hydration-{}", Uuid::new_v4()));
    fs.ensure_private_directory(&stage, false).await?;
    let outcome = async {
        for file in normalized.files {
            let path = stage.join(file.path);
            let folder = path
                .parent()
                .ok_or_else(|| Error::message("Invalid memory file path"))?;
            fs.ensure_private_directory(folder, true).await?;
            runtime
                .write_file(
                    &path,
                    file.content.as_bytes(),
                    &FileWriteOptions {
                        no_follow: true,
                        exclusive: true,
                        ..Default::default()
                    },
                )
                .await?;
        }
        if existing.is_some() {
            remove_if_present(runtime, target, true).await?;
        }
        fs.move_file(&stage, target).await
    }
    .await;
    if outcome.is_err() {
        remove_if_present(runtime, &stage, true).await?;
    }
    outcome
}

pub async fn hydrate_memory_snapshot(
    runtime: &dyn AgentRuntime,
    snapshot: &MemorySnapshot,
    target: &Path,
    options: &MemoryValidationOptions<'_>,
    replace: bool,
) -> Result<()> {
    hydrate_memory_directory(
        runtime,
        MemoryArtifact {
            version: snapshot.version,
            files: snapshot.files.clone(),
        },
        target,
        options,
        replace,
    )
    .await
}

pub(crate) async fn remove_if_present(
    runtime: &dyn AgentRuntime,
    path: &Path,
    recursive: bool,
) -> Result<()> {
    runtime.remove(path, recursive).await.or_else(|error| {
        if has_code(&error, "ENOENT") {
            Ok(())
        } else {
            Err(error)
        }
    })
}

pub(crate) fn decode_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).into_owned()
}
