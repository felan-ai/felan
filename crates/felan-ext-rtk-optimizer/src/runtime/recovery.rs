use super::{file_name, now_ms, path::join_runtime_path};
use felan_runtime::{AgentRuntime, AgentRuntimeStorage, ListFilesOptions, StorageScope};
use regex::Regex;
use std::{collections::VecDeque, path::Path, sync::LazyLock};
use uuid::Uuid;

const DIRECTORY: &str = "rtk-optimizer/recovery";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_FILES: usize = 64;
const MAX_TOTAL_BYTES: usize = 16 * 1024 * 1024;

pub(crate) async fn persist_recovery(runtime: &dyn AgentRuntime, text: &str) -> Option<String> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let storage = runtime.storage(StorageScope::Session);
    let directory = join_runtime_path(&storage.root().to_string_lossy(), DIRECTORY);
    let relative_path =
        join_runtime_path(DIRECTORY, &format!("{}-{}.txt", now_ms(), Uuid::new_v4()));
    let path = Path::new(&relative_path);
    let write = async {
        storage.mkdir(Path::new(DIRECTORY), true).await?;
        prune(storage, Path::new(&directory)).await?;
        storage.write_file(path, text.as_bytes()).await
    };
    if write.await.is_err() {
        let _ = storage.remove(path, false).await;
        return None;
    }
    Some(join_runtime_path(
        &storage.root().to_string_lossy(),
        &relative_path,
    ))
}

async fn prune(storage: &dyn AgentRuntimeStorage, directory: &Path) -> felan_runtime::Result<()> {
    static RECOVERY_NAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[0-9]{13}-[0-9a-f-]{36}\.txt$").expect("valid recovery filename pattern")
    });
    let mut entries = storage
        .list_files(
            directory,
            &ListFilesOptions {
                limit: Some(MAX_FILES + 1),
                ..Default::default()
            },
        )
        .await?;
    entries.sort();
    let mut files = VecDeque::new();
    let mut total = 0;
    for entry in entries {
        let name = file_name(&entry);
        if !RECOVERY_NAME.is_match(&name) {
            continue;
        }
        let path = join_runtime_path(DIRECTORY, &name);
        match storage
            .read_file(Path::new(&path), &Default::default())
            .await
        {
            Ok(bytes) => {
                total += bytes.len();
                files.push_back((path, bytes.len()));
            }
            Err(_) => {
                let _ = storage.remove(Path::new(&path), false).await;
            }
        }
    }
    while files.len() >= MAX_FILES || total > MAX_TOTAL_BYTES {
        let Some((path, size)) = files.pop_front() else {
            break;
        };
        total -= size;
        let _ = storage.remove(Path::new(&path), false).await;
    }
    Ok(())
}
