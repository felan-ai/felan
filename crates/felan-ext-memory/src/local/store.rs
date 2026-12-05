mod attempt;
mod transaction;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use felan_runtime::{
    AgentRuntime, Error, FILE_CHANGED_WHILE_READING, FileKind, FileWriteOptions, ListFilesOptions,
    Result,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{OffsetDateTime, UtcOffset};
use uuid::Uuid;

use super::{
    hydration::{
        decode_text, hydrate_memory_directory, hydrate_memory_snapshot, read_memory_directory,
        remove_if_present,
    },
    lease::{self, LocalMemoryLease, acquire_local_memory_lease},
    lock::{LocalFileLockOptions, files, has_code, inspect, suffix, with_local_file_lock},
    project::{LocalMemoryProject, local_memory_project_directory},
};
use crate::{
    checkpoint::locale_compare,
    contracts::{MemoryArtifact, MemorySnapshot, SessionCheckpoint},
    hydration::{
        create_empty_memory_artifact, create_memory_projection_snapshot, create_memory_snapshot,
        memory_artifact_fingerprint,
    },
    input_materializer::valid_digest,
    validation::{MemoryValidationOptions, ValidationMode},
};

pub use attempt::{
    BeginLocalMemoryAttempt, LocalMemoryAttempt, LocalMemoryAttemptIdentity,
    LocalMemoryAttemptOutcome, LocalMemoryPublication, MEMORY_ATTEMPT_TIMEOUT_MS,
};

const MAX_CONTROL_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckpoint {
    checkpoint: SessionCheckpoint,
    wire: Arc<Value>,
}

impl StoredCheckpoint {
    pub fn new(
        checkpoint: SessionCheckpoint,
        recorded_at: &str,
        accepted_updates: Option<u64>,
    ) -> Self {
        let mut wire = json!({"checkpoint": checkpoint, "recordedAt": recorded_at});
        if let Some(count) = accepted_updates {
            wire["acceptedUpdates"] = count.into();
        }
        Self {
            checkpoint,
            wire: Arc::new(wire),
        }
    }

    pub fn checkpoint(&self) -> &SessionCheckpoint {
        &self.checkpoint
    }

    pub fn recorded_at(&self) -> &str {
        self.wire["recordedAt"].as_str().unwrap_or_default()
    }

    pub fn accepted_updates(&self) -> Option<u64> {
        integer(&self.wire["acceptedUpdates"])
    }
}

impl Serialize for StoredCheckpoint {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StoredCheckpoint {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let wire = Value::deserialize(deserializer)?;
        let checkpoint = SessionCheckpoint::deserialize(&wire["checkpoint"])
            .map_err(serde::de::Error::custom)?;
        if !wire["recordedAt"].is_string() {
            return Err(serde::de::Error::custom(
                "Invalid memory checkpoint timestamp",
            ));
        }
        Ok(Self {
            checkpoint,
            wire: Arc::new(wire),
        })
    }
}

pub struct CheckpointFailure {
    pub checkpoint: SessionCheckpoint,
    pub reason: String,
}

pub struct LocalMemoryProcessingSnapshot {
    pub artifact: MemoryArtifact,
    pub fingerprint: String,
    pub checkpoints: Vec<StoredCheckpoint>,
    pub state: Value,
}

pub struct LocalMemoryStoreOptions<'a> {
    pub memory_path: Option<&'a str>,
    pub retry_delays: [Duration; 2],
}

impl Default for LocalMemoryStoreOptions<'_> {
    fn default() -> Self {
        Self {
            memory_path: None,
            retry_delays: [Duration::from_secs(60), Duration::from_secs(300)],
        }
    }
}

pub struct LocalMemoryStore {
    runtime: Arc<dyn AgentRuntime>,
    project: LocalMemoryProject,
    pub project_directory: PathBuf,
    pub current_directory: PathBuf,
    pub staging_directory: PathBuf,
    pub state_path: PathBuf,
    pub control_path: PathBuf,
    memory_path: String,
    retry_delays: [Duration; 2],
}

impl LocalMemoryStore {
    pub fn new(
        runtime: Arc<dyn AgentRuntime>,
        agent_dir: &Path,
        project: LocalMemoryProject,
        memory_path: Option<&str>,
    ) -> Result<Self> {
        Self::with_options(
            runtime,
            agent_dir,
            project,
            LocalMemoryStoreOptions {
                memory_path,
                ..Default::default()
            },
        )
    }

    pub fn with_options(
        runtime: Arc<dyn AgentRuntime>,
        agent_dir: &Path,
        project: LocalMemoryProject,
        options: LocalMemoryStoreOptions<'_>,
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
            memory_path: options.memory_path.unwrap_or(".memory").into(),
            retry_delays: options.retry_delays,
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
        let initialize = self
            .state_lock(self.initialize_locked(lease.as_ref(), now))
            .await;
        if let Some(lease) = &mut lease {
            lease.release().await?;
        }
        initialize
    }

    async fn initialize_locked(
        &self,
        lease: Option<&LocalMemoryLease>,
        now: OffsetDateTime,
    ) -> Result<()> {
        let runtime = self.runtime.as_ref();
        let metadata_path = self.project_directory.join("project.json");
        let metadata = json!({"version":1,"canonicalRoot":self.project.canonical_root});
        if !read_json(runtime, &metadata_path, MAX_CONTROL_BYTES)
            .await
            .is_ok_and(|value| {
                value.is_some_and(|data| {
                    data["version"].as_f64() == Some(1.0)
                        && data["canonicalRoot"] == metadata["canonicalRoot"]
                })
            })
        {
            let _ = write_json(runtime, &metadata_path, &metadata).await;
        }
        if self.read_control().await?.is_none() {
            self.write_control(&attempt::empty_control(now)?).await?;
        }
        if let Some(lease) = lease {
            self.recover_transactions(lease).await?;
        }
        let current = inspect(files(runtime)?, &self.current_directory).await?;
        if current
            .as_ref()
            .is_some_and(|stat| stat.kind == FileKind::Symlink)
        {
            return Err(Error::message(
                "Canonical memory current directory cannot be a symlink",
            ));
        }
        if current.is_none() {
            verify_initialization_lease(lease).await?;
            hydrate_memory_directory(
                runtime,
                create_empty_memory_artifact(&self.memory_path),
                &self.current_directory,
                &self.read_options(),
                false,
            )
            .await?;
        }
        let artifact =
            read_memory_directory(runtime, &self.current_directory, &self.read_options()).await?;
        let fingerprint = memory_artifact_fingerprint(&artifact.files);
        let existing = self.read_state().await?;
        if existing
            .as_ref()
            .is_none_or(|s| s["memoryFingerprint"] != fingerprint)
        {
            verify_initialization_lease(lease).await?;
            let mut state = existing.unwrap_or_else(|| json!({"version":1,"memoryFingerprint":"","pending":{},"processed":{},"updatedAt":""}));
            state["memoryFingerprint"] = fingerprint.into();
            state["updatedAt"] = timestamp(now)?.into();
            self.write_state(state).await?;
        }
        Ok(())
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
            let mut state = self.status().await?;
            let id = checkpoint.session_id.as_str();
            for table in ["pending", "processed", "dropped"] {
                let saved = &state[table][id]["checkpoint"];
                if same_cursor(saved, &checkpoint) {
                    return Ok(false);
                }
            }
            let previous = &state["pending"][id];
            let accepted = if previous.is_null() {
                1
            } else {
                accepted_updates(previous).saturating_add(1)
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
            self.write_state(state).await?;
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
        let malformed = || {
            Error::message("Local memory state is malformed or unsupported; processing is blocked")
        };
        let Value::Object(mut data) = data else {
            return Err(malformed());
        };
        if data.get("version").and_then(Value::as_f64) != Some(1.0)
            || !data.get("memoryFingerprint").is_some_and(Value::is_string)
            || !data.get("pending").is_some_and(Value::is_object)
            || !data.get("processed").is_some_and(Value::is_object)
            || !data.get("updatedAt").is_some_and(Value::is_string)
            || data.get("dropped").is_some_and(|value| !value.is_object())
        {
            return Err(malformed());
        }
        let mut ordered = json!({"version":1});
        for key in [
            "memoryFingerprint",
            "pending",
            "processed",
            "dropped",
            "updatedAt",
        ] {
            if let Some(value) = data.shift_remove(key) {
                ordered[key] = value;
            }
        }
        Ok(Some(ordered))
    }

    pub async fn status(&self) -> Result<Value> {
        self.read_state()
            .await?
            .ok_or_else(|| Error::message("Local memory state is missing or invalid"))
    }

    pub async fn drop_checkpoints(
        &self,
        lease: &LocalMemoryLease,
        failures: &[CheckpointFailure],
        now: OffsetDateTime,
    ) -> Result<usize> {
        self.state_lock(async {
            verify_lease(Some(lease)).await?;
            let mut state = self.status().await?;
            let dropped_at = timestamp(now)?;
            let mut count = 0;
            for failure in failures {
                let id = &failure.checkpoint.session_id;
                if !same_cursor(&state["pending"][id]["checkpoint"], &failure.checkpoint) {
                    continue;
                }
                delete(&mut state["pending"], id);
                state["dropped"][id] = json!({
                    "checkpoint": failure.checkpoint,
                    "droppedAt": dropped_at,
                    "reason": failure.reason,
                });
                count += 1;
            }
            if count > 0 {
                verify_lease(Some(lease)).await?;
                state["updatedAt"] = dropped_at.into();
                self.write_state(state).await?;
            }
            Ok(count)
        })
        .await
    }

    pub async fn pending_accepted_updates(
        &self,
        include: impl Fn(&SessionCheckpoint) -> bool,
    ) -> Result<u64> {
        let state = self.status().await?;
        let mut total = 0_u64;
        for entry in state["pending"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, entry)| entry)
        {
            let checkpoint = from_value(&entry["checkpoint"])?;
            if include(&checkpoint) {
                total = total.saturating_add(accepted_updates(entry));
            }
        }
        Ok(total)
    }

    pub async fn processing_snapshot(
        &self,
        max_sessions: usize,
        include: impl Fn(&SessionCheckpoint) -> bool,
    ) -> Result<LocalMemoryProcessingSnapshot> {
        self.state_lock(async {
            let state = self.status().await?;
            let artifact = read_memory_directory(
                self.runtime.as_ref(),
                &self.current_directory,
                &self.read_options(),
            )
            .await?;
            let fingerprint = memory_artifact_fingerprint(&artifact.files);
            let mut pending = state["pending"]
                .as_object()
                .into_iter()
                .flat_map(|pending| pending.values())
                .collect::<Vec<_>>();
            pending.sort_by(|left, right| {
                locale_compare(
                    left["recordedAt"].as_str().unwrap_or_default(),
                    right["recordedAt"].as_str().unwrap_or_default(),
                )
            });
            let mut checkpoints = Vec::with_capacity(max_sessions.min(pending.len()));
            for entry in pending {
                if checkpoints.len() == max_sessions {
                    break;
                }
                let checkpoint = from_value(&entry["checkpoint"])?;
                if !include(&checkpoint) {
                    continue;
                }
                if !entry["recordedAt"].is_string() {
                    return Err(Error::message("Invalid memory checkpoint timestamp"));
                }
                checkpoints.push(StoredCheckpoint {
                    checkpoint,
                    wire: Arc::new(entry.clone()),
                });
            }
            Ok(LocalMemoryProcessingSnapshot {
                artifact,
                fingerprint,
                checkpoints,
                state,
            })
        })
        .await
    }

    async fn write_state(&self, mut state: Value) -> Result<()> {
        felan_json::order_keys(&mut state);
        write_json(self.runtime.as_ref(), &self.state_path, &state).await
    }

    async fn fingerprint_at(&self, path: &Path) -> Result<Option<String>> {
        match read_memory_directory(self.runtime.as_ref(), path, &self.read_options()).await {
            Ok(artifact) => Ok(Some(memory_artifact_fingerprint(&artifact.files))),
            Err(error) if has_code(&error, "ENOENT") => Ok(None),
            Err(error) => Err(error),
        }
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

fn timestamp(now: OffsetDateTime) -> Result<String> {
    lease::timestamp(now.to_offset(UtcOffset::UTC))
}

async fn verify_initialization_lease(lease: Option<&LocalMemoryLease>) -> Result<()> {
    if lease.is_none() {
        return Err(Error::message(
            "Local memory initialization needs writer ownership for recovery; retry after the writer releases its lease",
        ));
    }
    verify_lease(lease).await
}

async fn verify_lease(lease: Option<&LocalMemoryLease>) -> Result<()> {
    if let Some(lease) = lease
        && lease.verify().await?
    {
        Ok(())
    } else {
        Err(Error::message("Memory writer lease was lost"))
    }
}

fn accepted_updates(entry: &Value) -> u64 {
    integer(&entry["acceptedUpdates"]).unwrap_or(1)
}

fn integer(value: &Value) -> Option<u64> {
    let number = value.as_f64()?;
    if (0.0..=9_007_199_254_740_991.0).contains(&number) && number.fract() == 0.0 {
        Some(number as u64)
    } else {
        None
    }
}

fn same_cursor(saved: &Value, checkpoint: &SessionCheckpoint) -> bool {
    saved["transcriptDigest"] == checkpoint.transcript_digest
        && match &checkpoint.leaf_id {
            Some(leaf) => saved["leafId"] == *leaf,
            None => saved.get("leafId").is_some_and(Value::is_null),
        }
}

fn delete(value: &mut Value, key: &str) {
    if let Some(object) = value.as_object_mut() {
        object.shift_remove(key);
    }
}

fn from_value<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T> {
    T::deserialize(value).map_err(|error| Error::message(error.to_string()))
}

/// Writers replace these files by rename while readers run. A snapshot that overlaps a rename
/// reports the file as changed, and the next snapshot reads the complete new file. The original
/// reads state and control without a snapshot, so it never reports a replaced file as unreadable.
async fn read_json(runtime: &dyn AgentRuntime, path: &Path, limit: usize) -> Result<Option<Value>> {
    const ATTEMPTS: usize = 5;
    let mut attempt = 1;
    let snapshot = loop {
        match files(runtime)?.snapshot(path, limit).await {
            Err(error) if attempt < ATTEMPTS && error.to_string() == FILE_CHANGED_WHILE_READING => {
                attempt += 1;
            }
            result => break result,
        }
    };
    match snapshot {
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
