use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use felan_runtime::{
    AgentRuntime, CancellationToken, Error, FileKind, FileWriteOptions, ListFilesOptions, Result,
};
use serde_json::json;
use time::{OffsetDateTime, macros::format_description};
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::{
    hydration::{decode_text, remove_if_present},
    lock::{
        LocalFileLock, LocalFileLockOptions, acquire_local_file_lock, files, has_code, inspect,
        now_ms, suffix,
    },
};

#[derive(Debug, Clone, Copy)]
pub struct LocalMemoryLeaseOptions {
    pub stale_ms: u64,
    pub update_ms: u64,
}
impl Default for LocalMemoryLeaseOptions {
    fn default() -> Self {
        Self {
            stale_ms: 30_000,
            update_ms: 10_000,
        }
    }
}

pub struct LocalMemoryLease {
    pub token: String,
    pub acquired_at: String,
    runtime: Arc<dyn AgentRuntime>,
    owner: PathBuf,
    gate: LocalFileLock,
    writer: LocalFileLock,
    stale_ms: u64,
    released: bool,
    compromised: CancellationToken,
    watch: JoinHandle<()>,
}
impl Drop for LocalMemoryLease {
    fn drop(&mut self) {
        self.watch.abort();
    }
}
impl LocalMemoryLease {
    pub fn compromised(&self) -> CancellationToken {
        self.compromised.clone()
    }
    pub async fn verify(&self) -> Result<bool> {
        if self.released
            || self.writer.is_compromised()
            || self.gate.is_compromised()
            || !self.gate.is_current().await?
            || !self.writer.is_current().await?
        {
            return Ok(false);
        }
        Ok(owns_record(self.runtime.as_ref(), &self.owner, &self.token).await)
    }
    pub async fn release(&mut self) -> Result<()> {
        if self.released {
            return Ok(());
        }
        self.released = true;
        if owns_record(self.runtime.as_ref(), &self.owner, &self.token).await {
            let _ = remove_if_present(self.runtime.as_ref(), &self.owner, false).await;
        }
        self.watch.abort();
        let _ = self.writer.release().await;
        let _ = self.gate.release().await;
        let writer = self.writer.retire(self.stale_ms).await;
        self.gate.retire(self.stale_ms).await?;
        writer
    }
}

pub async fn acquire_local_memory_lease(
    runtime: Arc<dyn AgentRuntime>,
    project: &Path,
    options: LocalMemoryLeaseOptions,
) -> Result<Option<LocalMemoryLease>> {
    let writer = project.join("writer");
    let gate = project.join("writer.gate");
    let fs = files(runtime.as_ref())?;
    fs.ensure_private_directory(project, true).await?;
    fs.append(&writer, &[], None).await?;
    fs.append(&gate, &[], None).await?;
    let lock_options = LocalFileLockOptions {
        stale_ms: options.stale_ms,
        update_ms: Some(options.update_ms),
        realpath: false,
        preserve_path_on_release: true,
        ..Default::default()
    };
    let mut gate = match acquire_local_file_lock(runtime.clone(), &gate, lock_options.clone()).await
    {
        Ok(lock) => lock,
        Err(error) if has_code(&error, "ELOCKED") => return Ok(None),
        Err(error) => return Err(error),
    };
    let second = async {
        retire_legacy_lock(runtime.as_ref(), &writer, options.stale_ms).await?;
        acquire_local_file_lock(runtime.clone(), &writer, lock_options).await
    }
    .await;
    let mut writer_lock = match second {
        Ok(lock) => lock,
        Err(error) => {
            let _ = gate.release().await;
            let _ = gate.retire(options.stale_ms).await;
            return if has_code(&error, "ELOCKED") {
                Ok(None)
            } else {
                Err(error)
            };
        }
    };
    let token = Uuid::new_v4().to_string();
    let owner = suffix(&writer, &format!(".owner.{token}.json"));
    let temp = suffix(&owner, &format!(".{token}.tmp"));
    let result = async {
        let acquired_at = timestamp(OffsetDateTime::now_utc())?;
        let data = json!({"token":token,"acquiredAt":acquired_at,"pid":std::process::id()});
        runtime
            .write_file(
                &temp,
                format!("{}\n", felan_json::to_string(&data)).as_bytes(),
                &FileWriteOptions {
                    no_follow: true,
                    exclusive: true,
                    ..Default::default()
                },
            )
            .await?;
        fs.move_file(&temp, &owner).await?;
        if gate.is_compromised()
            || writer_lock.is_compromised()
            || !gate.is_current().await?
            || !writer_lock.is_current().await?
        {
            return Err(Error::message(
                "Memory writer lease was lost during acquisition",
            ));
        }
        garbage_collect_owner_files(runtime.as_ref(), project, &owner).await?;
        Ok(acquired_at)
    }
    .await;
    let acquired_at = match result {
        Ok(acquired_at) => acquired_at,
        Err(error) => {
            let _ = remove_if_present(runtime.as_ref(), &temp, false).await;
            if owns_record(runtime.as_ref(), &owner, &token).await {
                let _ = remove_if_present(runtime.as_ref(), &owner, false).await;
            }
            let _ = writer_lock.release().await;
            let _ = gate.release().await;
            let _ = writer_lock.retire(options.stale_ms).await;
            let _ = gate.retire(options.stale_ms).await;
            return Err(error);
        }
    };
    let compromised = CancellationToken::new();
    let watch = tokio::spawn({
        let gate = gate.compromised();
        let writer = writer_lock.compromised();
        let compromised = compromised.clone();
        async move {
            tokio::select! { _ = gate.cancelled() => {}, _ = writer.cancelled() => {} };
            compromised.cancel();
        }
    });
    Ok(Some(LocalMemoryLease {
        token,
        acquired_at,
        runtime,
        owner,
        gate,
        writer: writer_lock,
        stale_ms: options.stale_ms,
        released: false,
        compromised,
        watch,
    }))
}

async fn garbage_collect_owner_files(
    runtime: &dyn AgentRuntime,
    project: &Path,
    current: &Path,
) -> Result<()> {
    let entries = match runtime
        .list_files(
            project,
            &ListFilesOptions {
                include_directories: true,
                include_other: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(entries) => entries,
        Err(error) if has_code(&error, "ENOENT") => return Ok(()),
        Err(error) => return Err(error),
    };
    for name in entries {
        if name.file_name() == Some(name.as_os_str())
            && name.to_string_lossy().starts_with("writer.owner.")
        {
            let path = project.join(&name);
            if path != current {
                remove_if_present(runtime, &path, false).await?;
            }
        }
    }
    Ok(())
}

async fn retire_legacy_lock(
    runtime: &dyn AgentRuntime,
    writer: &Path,
    stale_ms: u64,
) -> Result<()> {
    let lock = suffix(writer, ".lock");
    let owner = lock.join("owner.json");
    let fs = files(runtime)?;
    let stale = stale_ms.max(2_000) as f64;
    let Some(initial) = inspect(fs, &lock)
        .await?
        .filter(|s| s.kind == FileKind::Directory && s.modified_at < now_ms() - stale)
    else {
        return Ok(());
    };
    if !inspect(fs, &owner)
        .await?
        .is_some_and(|s| s.kind == FileKind::File)
    {
        return Ok(());
    }
    if !inspect(fs, &lock)
        .await?
        .is_some_and(|s| s == initial && s.modified_at < now_ms() - stale)
    {
        return Ok(());
    }
    remove_if_present(runtime, &owner, false).await?;
    let _ = fs.touch(&lock, now_ms() - stale - 1_000.0).await;
    Ok(())
}

async fn owns_record(runtime: &dyn AgentRuntime, owner: &Path, token: &str) -> bool {
    let Ok(fs) = files(runtime) else { return false };
    fs.snapshot(owner, 4_096)
        .await
        .ok()
        .filter(|s| !s.truncated)
        .and_then(|s| felan_json::parse(&decode_text(&s.content)).ok())
        .is_some_and(|value| value["token"] == token)
}

pub(crate) fn timestamp(now: OffsetDateTime) -> Result<String> {
    now.format(format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
    ))
    .map_err(|error| Error::message(error.to_string()))
}
