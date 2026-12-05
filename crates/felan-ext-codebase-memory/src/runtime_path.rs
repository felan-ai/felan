use std::path::Path;

use felan_runtime::{AgentRuntime, RuntimeKind, StorageScope};
use sha2::{Digest, Sha256};

pub(crate) const CACHE_PATH: &str = "codebase-memory/cache";
pub(crate) const BIN_PATH: &str = "codebase-memory/bin";
const WINDOWS_RUNTIME_PATH: &str = "codebase-memory/runtime";

pub(crate) fn cache_scope(runtime: &dyn AgentRuntime) -> StorageScope {
    if runtime.kind() == RuntimeKind::Host {
        StorageScope::Agent
    } else {
        StorageScope::Session
    }
}

pub(crate) fn is_windows_path(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [b'A'..=b'Z' | b'a'..=b'z', b':', b'/' | b'\\', ..]
    ) || path.starts_with("\\\\")
        || (path.contains('\\') && !path.contains('/'))
}

pub(crate) fn join_runtime_path(root: &str, relative: &str) -> String {
    let separator = if is_windows_path(root) { '\\' } else { '/' };
    let separator_string = separator.to_string();
    let normalized_root = root.replace(['/', '\\'], &separator_string);
    let trimmed_root = normalized_root.trim_end_matches(separator);
    let prefix = if trimmed_root.is_empty() && normalized_root.starts_with(separator) {
        &separator_string
    } else {
        trimmed_root
    };
    let parts = relative
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if parts.is_empty() {
        return prefix.to_owned();
    }
    let mut path = prefix.to_owned();
    if !path.is_empty() && !path.ends_with(separator) {
        path.push(separator);
    }
    path.push_str(&parts.join(&separator_string));
    path
}

pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub(crate) fn truncate_utf16(value: &str, mut limit: usize) -> &str {
    for (offset, ch) in value.char_indices() {
        let Some(remaining) = limit.checked_sub(ch.len_utf16()) else {
            return &value[..offset];
        };
        limit = remaining;
    }
    value
}

pub(crate) async fn ensure_runtime_path(runtime: &dyn AgentRuntime) -> Result<String, String> {
    let agent = runtime.storage(StorageScope::Agent);
    let root = agent.root().to_string_lossy();
    if is_windows_path(&root) {
        agent
            .mkdir(Path::new(WINDOWS_RUNTIME_PATH), true)
            .await
            .map_err(|error| error.to_string())?;
        Ok(join_runtime_path(&root, WINDOWS_RUNTIME_PATH))
    } else {
        runtime
            .private_runtime()
            .ok_or("Codebase Memory requires a private runtime directory capability")?
            .ensure_directory(&runtime_namespace(&root))
            .await
            .map(|path| path.to_string_lossy().into_owned())
            .map_err(|error| error.to_string())
    }
}

fn runtime_namespace(root: &str) -> String {
    format!("felan-cbm-{}", hex::encode(&Sha256::digest(root)[..12]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_paths_in_the_runtime_flavor() {
        assert_eq!(
            join_runtime_path("/", r"\codebase-memory\bin"),
            "/codebase-memory/bin"
        );
        assert_eq!(
            join_runtime_path(r"C:/agent/", "codebase-memory/bin"),
            r"C:\agent\codebase-memory\bin"
        );
        assert_eq!(
            join_runtime_path(r"\\machine\agent\", "codebase-memory/bin"),
            r"\\machine\agent\codebase-memory\bin"
        );
        assert_eq!(shell_quote("a'b"), "'a'\"'\"'b'");
    }

    #[test]
    fn bounds_private_runtime_namespace_independently_of_agent_path_length() {
        let long = format!("/{}/agent", "long-path".repeat(30));
        let name = runtime_namespace(&long);
        assert_eq!(name.len(), "felan-cbm-".len() + 24);
        assert!(name.starts_with("felan-cbm-"));
        assert_eq!(name, runtime_namespace(&long));
        assert_ne!(name, runtime_namespace("/other/agent"));
    }
}
