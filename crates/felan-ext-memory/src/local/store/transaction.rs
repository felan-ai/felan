use std::path::{Path, PathBuf};

use felan_runtime::RuntimeFileInfo;
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use super::attempt::{
    acknowledged_commit, is_fingerprint, nonempty, optional, parse_timestamp, publication_allowed,
    same_stored_checkpoint, valid_checkpoints, valid_identity,
};
use super::{
    Error, FileKind, ListFilesOptions, LocalMemoryAttemptIdentity, LocalMemoryLease,
    LocalMemoryStore, MAX_CONTROL_BYTES, MemoryArtifact, MemoryValidationOptions, Result,
    StoredCheckpoint, accepted_updates, delete, files, has_code, hydrate_memory_directory, inspect,
    memory_artifact_fingerprint, read_json, remove_if_present, timestamp, verify_lease, write_json,
};

impl LocalMemoryStore {
    pub async fn create_staging_directory(&self) -> Result<PathBuf> {
        let fs = files(self.runtime.as_ref())?;
        fs.ensure_private_directory(&self.staging_directory, true)
            .await?;
        let path = self
            .staging_directory
            .join(format!("run-{}", Uuid::new_v4()));
        fs.ensure_private_directory(&path, true).await?;
        Ok(path)
    }

    pub async fn clear_staging(&self) -> Result<()> {
        remove_if_present(self.runtime.as_ref(), &self.staging_directory, true).await?;
        files(self.runtime.as_ref())?
            .ensure_private_directory(&self.staging_directory, true)
            .await
    }

    pub async fn commit(
        &self,
        lease: &LocalMemoryLease,
        base_fingerprint: &str,
        artifact: MemoryArtifact,
        processed: &[StoredCheckpoint],
        attempt: Option<&LocalMemoryAttemptIdentity>,
    ) -> Result<String> {
        self.commit_at(lease, base_fingerprint, artifact, processed, attempt, None)
            .await
    }

    pub async fn commit_at(
        &self,
        lease: &LocalMemoryLease,
        base_fingerprint: &str,
        artifact: MemoryArtifact,
        processed: &[StoredCheckpoint],
        attempt: Option<&LocalMemoryAttemptIdentity>,
        now: Option<OffsetDateTime>,
    ) -> Result<String> {
        if !lease.verify().await? {
            return Err(Error::message("Memory writer lease was lost before commit"));
        }
        let runtime = self.runtime.as_ref();
        let fs = files(runtime)?;
        let fingerprint = memory_artifact_fingerprint(&artifact.files);
        let staging = self.create_staging_directory().await?;
        let staged_memory = staging.join("memory");
        let previous = staging.join("previous");
        let journal_path = staging.join("commit.json");
        hydrate_memory_directory(
            runtime,
            artifact,
            &staged_memory,
            &MemoryValidationOptions {
                memory_path: Some(self.memory_path()),
                ..Default::default()
            },
            false,
        )
        .await?;
        let mut journal = json!({
            "version": 2,
            "phase": "prepared",
            "baseFingerprint": base_fingerprint,
            "fingerprint": fingerprint,
            "checkpoints": processed,
        });
        if let Some(attempt) = attempt {
            journal["attempt"] = json!({"runId": attempt.run_id, "generation": attempt.generation, "leaseToken": lease.token});
        }
        self.state_lock(async {
            let mut control = self
                .control(now.unwrap_or_else(OffsetDateTime::now_utc))
                .await?;
            if !publication_allowed(&control, attempt, &lease.token) {
                return Err(Error::message(
                    "Memory publication is disabled or the attempt was fenced",
                ));
            }
            if attempt.is_some() {
                let active = &control["activeAttempt"];
                if active["baseFingerprint"] != base_fingerprint
                    || !active["checkpoints"].as_array().is_some_and(|checkpoints| {
                        checkpoints.len() == processed.len()
                            && checkpoints
                                .iter()
                                .zip(processed)
                                .all(|(stored, entry)| same_stored_checkpoint(stored, &entry.wire))
                    })
                {
                    return Err(Error::message(
                        "Memory publication does not match the active attempt input",
                    ));
                }
            }
            let current = super::read_memory_directory(
                runtime,
                &self.current_directory,
                &self.read_options(),
            )
            .await?;
            if memory_artifact_fingerprint(&current.files) != base_fingerprint {
                return Err(Error::message("Memory changed while the dream was running"));
            }
            let state = self.status().await?;
            if state["memoryFingerprint"] != base_fingerprint {
                return Err(Error::message(
                    "Memory state changed while the dream was running",
                ));
            }
            verify_lease(Some(lease)).await?;
            write_json(runtime, &journal_path, &journal).await?;
            verify_lease(Some(lease)).await?;
            fs.move_file(&self.current_directory, &previous).await?;
            let publication = async {
                let at = timestamp(now.unwrap_or_else(OffsetDateTime::now_utc))?;
                fs.move_file(&staged_memory, &self.current_directory)
                    .await?;
                if !lease.verify().await? {
                    return Err(Error::message(
                        "Memory writer lease was lost after replacement",
                    ));
                }
                journal["phase"] = "published".into();
                journal["publishedAt"] = at.clone().into();
                write_json(runtime, &journal_path, &journal).await?;
                verify_lease(Some(lease)).await?;
                self.write_state(acknowledge(state, &fingerprint, processed, &at))
                    .await?;
                Ok(at)
            }
            .await;
            let at = match publication {
                Ok(at) => at,
                Err(error) => {
                    journal["phase"] = "rolled_back".into();
                    delete(&mut journal, "publishedAt");
                    write_json(runtime, &journal_path, &journal).await?;
                    self.restore_previous(&previous, base_fingerprint).await?;
                    remove_if_present(runtime, &staging, true).await?;
                    return Err(error);
                }
            };
            if attempt.is_some() {
                verify_lease(Some(lease)).await?;
                control["activeAttempt"]["published"] =
                    json!({"fingerprint": fingerprint, "at": at});
                control["updatedAt"] = at.into();
                self.write_control(&control).await?;
            }
            Ok(())
        })
        .await?;
        remove_if_present(runtime, &staging, true).await?;
        Ok(fingerprint)
    }

    pub(super) async fn recover_transactions(&self, lease: &LocalMemoryLease) -> Result<()> {
        verify_lease(Some(lease)).await?;
        self.read_control().await?;
        let staging = self
            .directory_info(
                &self.staging_directory,
                "Memory staging directory is unsafe; recovery is blocked",
            )
            .await?;
        for (path, directory) in self.transaction_directories().await? {
            let journal_path = path.join("commit.json");
            let journal = read_json(self.runtime.as_ref(), &journal_path, MAX_CONTROL_BYTES)
                .await
                .map_err(|_| {
                    Error::message("Memory commit journal is unsafe; recovery is blocked")
                })?;
            if let Some(journal) = journal {
                if !journal.is_object() {
                    return Err(Error::message(
                        "Memory commit journal is unsafe; recovery is blocked",
                    ));
                }
                self.recover_transaction(lease, &path, &journal).await?;
            }
            verify_lease(Some(lease)).await?;
            self.verify_directory(
                &self.staging_directory,
                &staging,
                "Memory staging directory changed; recovery is blocked",
            )
            .await?;
            self.verify_directory(
                &path,
                &directory,
                "Memory transaction directory changed; recovery is blocked",
            )
            .await?;
            remove_if_present(self.runtime.as_ref(), &path, true).await?;
        }
        Ok(())
    }

    async fn recover_transaction(
        &self,
        lease: &LocalMemoryLease,
        path: &Path,
        journal: &Value,
    ) -> Result<()> {
        let legacy = valid_legacy_journal(journal);
        if !legacy && !valid_journal(journal) {
            return Err(Error::message(
                "Memory commit journal is malformed or unsupported; recovery is blocked",
            ));
        }
        let current = self
            .optional_directory(
                &self.current_directory,
                "Canonical memory current directory is unsafe; recovery is blocked",
            )
            .await?;
        self.optional_directory(
            &path.join("memory"),
            "Staged memory directory is unsafe; recovery is blocked",
        )
        .await?;
        let previous = path.join("previous");
        let previous_info = self
            .optional_directory(
                &previous,
                "Previous memory directory is unsafe; recovery is blocked",
            )
            .await?;
        verify_lease(Some(lease)).await?;
        if legacy {
            if current.is_none() && previous_info.is_some() {
                files(self.runtime.as_ref())?
                    .move_file(&previous, &self.current_directory)
                    .await?;
            }
        } else {
            let current_fingerprint = if current.is_some() {
                self.fingerprint_at(&self.current_directory).await?
            } else {
                None
            };
            let state = self
                .read_state()
                .await?
                .ok_or_else(|| Error::message("Memory state is missing during commit recovery"))?;
            let output_present = current_fingerprint.as_deref() == journal["fingerprint"].as_str();
            if output_present
                && acknowledged_commit(&state, &journal["fingerprint"], &journal["checkpoints"])
            {
                return Ok(());
            }
            if current.is_none()
                || (output_present && journal["fingerprint"] != journal["baseFingerprint"])
            {
                let base = journal["baseFingerprint"].as_str().ok_or_else(|| {
                    Error::message(
                        "Memory commit journal is malformed or unsupported; recovery is blocked",
                    )
                })?;
                self.restore_previous(&previous, base).await?;
            }
        }
        Ok(())
    }

    async fn restore_previous(&self, previous: &Path, base_fingerprint: &str) -> Result<()> {
        let previous_info = self
            .directory_info(
                previous,
                "Previous canonical memory is unsafe; recovery is blocked",
            )
            .await?;
        if self.fingerprint_at(previous).await?.as_deref() != Some(base_fingerprint) {
            return Err(Error::message(
                "Previous canonical memory is missing or changed; recovery is blocked",
            ));
        }
        self.optional_directory(
            &self.current_directory,
            "Canonical memory current directory is unsafe; recovery is blocked",
        )
        .await?;
        self.verify_directory(
            previous,
            &previous_info,
            "Previous canonical memory changed; recovery is blocked",
        )
        .await?;
        remove_if_present(self.runtime.as_ref(), &self.current_directory, true).await?;
        files(self.runtime.as_ref())?
            .move_file(previous, &self.current_directory)
            .await
    }

    async fn transaction_directories(&self) -> Result<Vec<(PathBuf, RuntimeFileInfo)>> {
        let runtime = self.runtime.as_ref();
        let fs = files(runtime)?;
        let paths = match runtime
            .list_files(
                &self.staging_directory,
                &ListFilesOptions {
                    include_directories: true,
                    include_other: true,
                    ..Default::default()
                },
            )
            .await
        {
            Ok(paths) => paths,
            Err(error) if has_code(&error, "ENOENT") => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut directories = Vec::with_capacity(paths.len());
        for name in paths {
            if name.components().count() != 1 || name.file_name().is_none() {
                return Err(Error::message(
                    "Memory staging contains an unsafe transaction entry; recovery is blocked",
                ));
            }
            let path = self.staging_directory.join(name);
            let Some(stat) = inspect(fs, &path).await? else {
                return Ok(Vec::new());
            };
            if stat.kind != FileKind::Directory {
                return Err(Error::message(
                    "Memory staging contains an unsafe transaction entry; recovery is blocked",
                ));
            }
            directories.push((path, stat));
        }
        Ok(directories)
    }

    async fn directory_info(&self, path: &Path, message: &'static str) -> Result<RuntimeFileInfo> {
        self.optional_directory(path, message)
            .await?
            .ok_or_else(|| Error::message(message))
    }

    async fn verify_directory(
        &self,
        path: &Path,
        expected: &RuntimeFileInfo,
        message: &'static str,
    ) -> Result<()> {
        let actual = self.directory_info(path, message).await?;
        if actual.identity != expected.identity {
            return Err(Error::message(message));
        }
        Ok(())
    }

    async fn optional_directory(
        &self,
        path: &Path,
        message: &'static str,
    ) -> Result<Option<RuntimeFileInfo>> {
        let stat = inspect(files(self.runtime.as_ref())?, path).await?;
        if stat
            .as_ref()
            .is_some_and(|stat| stat.kind != FileKind::Directory)
        {
            return Err(Error::message(message));
        }
        Ok(stat)
    }
}

fn acknowledge(
    mut state: Value,
    fingerprint: &str,
    checkpoints: &[StoredCheckpoint],
    at: &str,
) -> Value {
    for checkpoint in checkpoints {
        let id = &checkpoint.checkpoint.session_id;
        if let Some(entry) = state["pending"].get_mut(id) {
            let remaining =
                accepted_updates(entry).saturating_sub(checkpoint.accepted_updates().unwrap_or(1));
            if remaining > 0 {
                entry["acceptedUpdates"] = remaining.into();
            } else {
                delete(&mut state["pending"], id);
            }
        }
        state["processed"][id] = checkpoint.wire.as_ref().clone();
        let processed = &mut state["processed"][id];
        processed["processedAt"] = at.into();
        processed["memoryFingerprint"] = fingerprint.into();
    }
    state["memoryFingerprint"] = fingerprint.into();
    state["updatedAt"] = at.into();
    state
}

fn valid_journal(journal: &Value) -> bool {
    journal["version"].as_f64() == Some(2.0)
        && matches!(
            journal["phase"].as_str(),
            Some("prepared" | "published" | "rolled_back")
        )
        && is_fingerprint(&journal["baseFingerprint"])
        && is_fingerprint(&journal["fingerprint"])
        && valid_checkpoints(&journal["checkpoints"])
        && optional(journal, "attempt", |a| {
            valid_identity(a) && nonempty(&a["leaseToken"])
        })
        && optional(journal, "publishedAt", |p| parse_timestamp(p).is_some())
}

fn valid_legacy_journal(journal: &Value) -> bool {
    journal["version"].as_f64() == Some(1.0)
        && is_fingerprint(&journal["baseFingerprint"])
        && is_fingerprint(&journal["fingerprint"])
        && journal["processed"]
            .as_array()
            .is_some_and(|ids| ids.iter().all(nonempty))
}
