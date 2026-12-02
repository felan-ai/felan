use regex::Captures;
use sha2::{Digest, Sha256};

use crate::{
    checkpoint::locale_compare,
    contracts::{MemoryArtifact, MemoryFile, MemorySnapshot},
    schema::{create_default_memory_index, create_memory_navigation_guide},
    validation::{
        MARKDOWN_LINK, MemoryValidationOptions, ValidationMode, WIKI_LINK,
        assert_valid_memory_artifact, resolve_memory_link,
    },
};

pub fn memory_artifact_fingerprint(files: &[MemoryFile]) -> String {
    let mut files: Vec<_> = files.iter().collect();
    files.sort_by(|left, right| locale_compare(&left.path, &right.path));
    let mut hash = Sha256::new();
    for file in files {
        hash.update(file.path.as_bytes());
        hash.update(b"\0");
        hash.update(file.content.as_bytes());
        hash.update(b"\0");
    }
    hex::encode(hash.finalize())
}

pub fn create_empty_memory_artifact(memory_path: &str) -> MemoryArtifact {
    MemoryArtifact {
        version: 1,
        files: vec![
            MemoryFile {
                path: "summary.md".into(),
                content: String::new(),
            },
            MemoryFile {
                path: "index.md".into(),
                content: create_default_memory_index(memory_path),
            },
        ],
    }
}

pub fn create_memory_snapshot(
    artifact: MemoryArtifact,
    memory_path: &str,
    options: &MemoryValidationOptions<'_>,
) -> Result<MemorySnapshot, String> {
    let artifact = assert_valid_memory_artifact(
        artifact,
        &MemoryValidationOptions {
            memory_path: options.memory_path.or(Some(memory_path)),
            ..options.clone()
        },
    )?;
    Ok(MemorySnapshot {
        version: artifact.version,
        fingerprint: memory_artifact_fingerprint(&artifact.files),
        files: artifact.files,
        memory_path: memory_path.into(),
    })
}

pub fn create_memory_projection_snapshot(
    mut snapshot: MemorySnapshot,
    memory_path: &str,
) -> Result<MemorySnapshot, String> {
    if snapshot.memory_path == memory_path {
        return Ok(snapshot);
    }
    for file in &mut snapshot.files {
        if file.path == "index.md" {
            file.content = file.content.replacen(
                &create_memory_navigation_guide(&snapshot.memory_path),
                &create_memory_navigation_guide(memory_path),
                1,
            );
        }
        if matches!(file.path.as_str(), "index.md" | "summary.md") {
            file.content = rebase_memory_links(
                &file.content,
                &file.path,
                &snapshot.memory_path,
                memory_path,
            );
        }
    }
    let projected = assert_valid_memory_artifact(
        MemoryArtifact {
            version: snapshot.version,
            files: snapshot.files,
        },
        &MemoryValidationOptions {
            memory_path: Some(memory_path),
            mode: ValidationMode::Read,
            ..Default::default()
        },
    )?;
    Ok(MemorySnapshot {
        memory_path: memory_path.into(),
        files: projected.files,
        ..snapshot
    })
}

fn rebase_memory_links(content: &str, source: &str, previous: &str, current: &str) -> String {
    let resolve = |target: &str| {
        let resolved =
            resolve_memory_link(source, target, previous).filter(|path| !path.is_empty())?;
        let suffix = target.find(['?', '#']).map_or("", |i| &target[i..]);
        Some(format!(
            "{}/{resolved}{suffix}",
            current.strip_suffix('/').unwrap_or(current)
        ))
    };
    let markdown = MARKDOWN_LINK.replace_all(content, |m: &Captures<'_>| {
        resolve(&m[2]).map_or_else(
            || m[0].into(),
            |rebased| format!("{}{rebased}{}", &m[1], &m[3]),
        )
    });
    WIKI_LINK
        .replace_all(&markdown, |m: &Captures<'_>| {
            resolve(&m[2]).map_or_else(
                || m[0].into(),
                |rebased| format!("{}{rebased}{}]]", &m[1], &m[3]),
            )
        })
        .into_owned()
}
