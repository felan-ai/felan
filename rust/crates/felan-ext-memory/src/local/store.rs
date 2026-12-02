use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use felan_runtime::{AgentRuntime, Error, FileKind, FileWriteOptions, ListFilesOptions, Result};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    hydration::{
        decode_text, hydrate_memory_directory, hydrate_memory_snapshot, read_memory_directory,
        remove_if_present,
    },
    lease::{acquire_local_memory_lease, timestamp},
    lock::{LocalFileLockOptions, files, has_code, inspect, suffix, with_local_file_lock},
    project::{LocalMemoryProject, local_memory_project_directory},
};
use crate::{
    contracts::{MemorySnapshot, SessionCheckpoint},
    hydration::{
        create_empty_memory_artifact, create_memory_projection_snapshot, create_memory_snapshot,
        memory_artifact_fingerprint,
    },
    input_materializer::valid_digest,
    validation::{MemoryValidationOptions, ValidationMode},
};

pub struct LocalMemoryStore {
    runtime: Arc<dyn AgentRuntime>,
    project: LocalMemoryProject,
    pub project_directory: PathBuf,
    pub current_directory: PathBuf,
    pub staging_directory: PathBuf,
    pub state_path: PathBuf,
    pub control_path: PathBuf,
    memory_path: String,
}

impl LocalMemoryStore {
    pub fn new(
        runtime: Arc<dyn AgentRuntime>,
        agent_dir: &Path,
        project: LocalMemoryProject,
        memory_path: Option<&str>,
    ) -> Result<Self> {
        if !valid_digest(&project.key) {
            return Err(Error::message("Invalid local memory project metadata"));
        }
        let project_directory = local_memory_project_directory(agent_dir, &project);
        Ok(Self {
            runtime,
            project,
            current_directory: project_directory.join("current"),
            staging_directory: project_directory.join("staging"),
            state_path: project_directory.join("state.json"),
            control_path: project_directory.join("control.json"),
            project_directory,
            memory_path: memory_path.unwrap_or(".memory").into(),
        })
    }

    pub fn memory_path(&self) -> &str {
        &self.memory_path
    }

    pub async fn initialize(&self, now: OffsetDateTime) -> Result<()> {
        let runtime = self.runtime.as_ref();
        let fs = files(runtime)?;
        fs.ensure_private_directory(&self.staging_directory, true)
            .await?;
        let mut lease = acquire_local_memory_lease(
            self.runtime.clone(),
            &self.project_directory,
            Default::default(),
        )
        .await?;
        let initialize = self.state_lock(async {
            if !runtime.list_files(&self.staging_directory, &ListFilesOptions { include_directories: true, include_other: true, limit: Some(1), ..Default::default() }).await?.is_empty() {
                return Err(Error::message("Memory staging requires transaction recovery; processing is blocked"));
            }
            let metadata_path = self.project_directory.join("project.json");
            if !read_json(runtime, &metadata_path, 64 * 1024).await.is_ok_and(|value| value.is_some_and(|data| data["version"].as_f64() == Some(1.0) && data["canonicalRoot"].as_str() == self.project.canonical_root.to_str())) {
                let _ = write_json(runtime, &metadata_path, &json!({"version":1,"canonicalRoot":self.project.canonical_root})).await;
            }
            if self.read_control().await?.is_none() {
                write_json(runtime, &self.control_path, &json!({"version":1,"generation":0,"consecutiveFailures":0,"updatedAt":timestamp(now)?})).await?;
            }
            let current = inspect(fs, &self.current_directory).await?;
            if current.as_ref().is_some_and(|stat| stat.kind == FileKind::Symlink) {
                return Err(Error::message("Canonical memory current directory cannot be a symlink"));
            }
            let verify_lease = async || {
                if let Some(lease) = &lease && lease.verify().await? { Ok(()) }
                else { Err(Error::message("Memory writer lease was lost")) }
            };
            if current.is_none() {
                verify_lease().await?;
                hydrate_memory_directory(runtime, create_empty_memory_artifact(&self.memory_path), &self.current_directory, &self.read_options(), false).await?;
            }
            let fingerprint = memory_artifact_fingerprint(&read_memory_directory(runtime, &self.current_directory, &self.read_options()).await?.files);
            let existing = self.read_state().await?;
            if existing.as_ref().is_none_or(|s| s["memoryFingerprint"] != fingerprint) {
                verify_lease().await?;
                let mut state = existing.unwrap_or_else(|| json!({"version":1,"memoryFingerprint":"","pending":{},"processed":{},"updatedAt":""}));
                state["memoryFingerprint"] = fingerprint.into();
                state["updatedAt"] = timestamp(now)?.into();
                write_json(runtime, &self.state_path, &state).await?;
            }
            Ok(())
        }).await;
        if let Some(lease) = &mut lease {
            lease.release().await?;
        }
        initialize
    }

    pub async fn read_current(&self) -> Result<MemorySnapshot> {
        self.state_lock(async {
            let artifact = read_memory_directory(
                self.runtime.as_ref(),
                &self.current_directory,
                &self.read_options(),
            )
            .await?;
            create_memory_snapshot(artifact, &self.memory_path, &self.read_options())
                .map_err(Error::message)
        })
        .await
    }

    pub async fn project_to(
        &self,
        session_storage: &Path,
        snapshot: Option<MemorySnapshot>,
    ) -> Result<MemorySnapshot> {
        let target = session_storage.join(".memory");
        let path = target
            .to_str()
            .ok_or_else(|| Error::message("Invalid memory projection path"))?;
        let snapshot = match snapshot {
            Some(snapshot) => snapshot,
            None => self.read_current().await?,
        };
        let projected =
            create_memory_projection_snapshot(snapshot, path).map_err(Error::message)?;
        hydrate_memory_snapshot(
            self.runtime.as_ref(),
            &projected,
            &target,
            &MemoryValidationOptions {
                mode: ValidationMode::Read,
                memory_path: Some(path),
                ..Default::default()
            },
            true,
        )
        .await?;
        Ok(projected)
    }

    pub async fn record_checkpoint(&self, checkpoint: SessionCheckpoint) -> Result<bool> {
        self.record_checkpoint_at(checkpoint, OffsetDateTime::now_utc())
            .await
    }

    pub async fn record_checkpoint_at(
        &self,
        checkpoint: SessionCheckpoint,
        now: OffsetDateTime,
    ) -> Result<bool> {
        self.state_lock(async {
            let mut state = self
                .read_state()
                .await?
                .ok_or_else(|| Error::message("Local memory is not initialized"))?;
            let id = checkpoint.session_id.as_str();
            for table in ["pending", "processed", "dropped"] {
                let saved = &state[table][id]["checkpoint"];
                if saved["transcriptDigest"] == checkpoint.transcript_digest
                    && saved["leafId"].as_str() == checkpoint.leaf_id.as_deref()
                {
                    return Ok(false);
                }
            }
            let previous = &state["pending"][id];
            let accepted = if previous.is_null() {
                1
            } else {
                previous["acceptedUpdates"]
                    .as_u64()
                    .unwrap_or(1)
                    .saturating_add(1)
            };
            let at = timestamp(now)?;
            let checkpoint_wire = serde_json::to_value(&checkpoint)
                .map_err(|error| Error::message(error.to_string()))?;
            state["pending"][id] =
                json!({"checkpoint":checkpoint_wire,"recordedAt":at,"acceptedUpdates":accepted});
            if let Some(dropped) = state.get_mut("dropped").and_then(Value::as_object_mut) {
                dropped.shift_remove(id);
            }
            state["updatedAt"] = at.into();
            write_json(self.runtime.as_ref(), &self.state_path, &state).await?;
            Ok(true)
        })
        .await
    }

    pub async fn read_state(&self) -> Result<Option<Value>> {
        let Some(data) =
            read_json(self.runtime.as_ref(), &self.state_path, 64 * 1024 * 1024).await?
        else {
            return Ok(None);
        };
        if data["version"].as_f64() != Some(1.0)
            || !data["memoryFingerprint"].is_string()
            || !data["pending"].is_object()
            || !data["processed"].is_object()
            || !data["updatedAt"].is_string()
            || data.get("dropped").is_some_and(|value| !value.is_object())
        {
            return Err(Error::message(
                "Local memory state is malformed or unsupported; processing is blocked",
            ));
        }
        let mut ordered = json!({"version":1,"memoryFingerprint":data["memoryFingerprint"],"pending":data["pending"],"processed":data["processed"]});
        if let Some(dropped) = data.get("dropped") {
            ordered["dropped"] = dropped.clone();
        }
        ordered["updatedAt"] = data["updatedAt"].clone();
        Ok(Some(ordered))
    }

    pub async fn read_control(&self) -> Result<Option<Value>> {
        let invalid = || {
            Error::message(format!(
                "Local memory control is malformed or unsupported; processing is blocked: {}",
                self.control_path.display()
            ))
        };
        let control = read_json(self.runtime.as_ref(), &self.control_path, 64 * 1024)
            .await
            .map_err(|_| invalid())?;
        if let Some(control) = &control
            && (control["version"].as_f64() != Some(1.0)
                || control["generation"].as_u64().is_none()
                || control["consecutiveFailures"].as_u64().is_none()
                || !control["updatedAt"].is_string())
        {
            return Err(invalid());
        }
        Ok(control)
    }

    pub async fn state_lock<T>(&self, operation: impl Future<Output = Result<T>>) -> Result<T> {
        files(self.runtime.as_ref())?
            .ensure_private_directory(&self.project_directory, true)
            .await?;
        with_local_file_lock(
            self.runtime.clone(),
            &self.state_path,
            LocalFileLockOptions {
                realpath: false,
                retry_delays: (0..20)
                    .map(|i| Duration::from_millis((10 << i).min(100)))
                    .collect(),
                ..Default::default()
            },
            operation,
        )
        .await
    }

    fn read_options(&self) -> MemoryValidationOptions<'_> {
        MemoryValidationOptions {
            mode: ValidationMode::Read,
            memory_path: Some(&self.memory_path),
            ..Default::default()
        }
    }
}

async fn read_json(runtime: &dyn AgentRuntime, path: &Path, limit: usize) -> Result<Option<Value>> {
    match files(runtime)?.snapshot(path, limit).await {
        Ok(snapshot) if !snapshot.truncated => felan_json::parse(&decode_text(&snapshot.content))
            .map(Some)
            .map_err(|error| Error::message(error.to_string())),
        Ok(_) => Err(Error::message("Local memory metadata is too large")),
        Err(error) if has_code(&error, "ENOENT") => Ok(None),
        Err(error) => Err(error),
    }
}

async fn write_json(runtime: &dyn AgentRuntime, path: &Path, data: &Value) -> Result<()> {
    let temp = suffix(path, &format!(".{}.tmp", Uuid::new_v4()));
    let fs = files(runtime)?;
    let result = async {
        runtime
            .write_file(
                &temp,
                format!("{}\n", felan_json::to_string_pretty(data)).as_bytes(),
                &FileWriteOptions {
                    no_follow: true,
                    exclusive: true,
                    ..Default::default()
                },
            )
            .await?;
        fs.move_file(&temp, path).await
    }
    .await;
    remove_if_present(runtime, &temp, false).await?;
    result
}
