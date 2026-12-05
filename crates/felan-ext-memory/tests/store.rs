#![cfg(unix)]

use std::{
    cell::Cell,
    fs,
    os::unix::fs::{MetadataExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use felan_ext_memory::{
    contracts::{MemoryArtifact, SessionCheckpoint},
    hydration::memory_artifact_fingerprint,
    local::{
        hydration::hydrate_memory_directory,
        lease::{LocalMemoryLease, acquire_local_memory_lease},
        project::LocalMemoryProject,
        store::{
            BeginLocalMemoryAttempt, CheckpointFailure, LocalMemoryAttempt,
            LocalMemoryAttemptIdentity, LocalMemoryAttemptOutcome, LocalMemoryProcessingSnapshot,
            LocalMemoryStore,
        },
    },
};
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, Error, ExecOptions, ExecResult, FileReadOptions,
    FileWriteOptions, HostAgentRuntime, HostAgentRuntimeOptions, ListFilesOptions, Logger,
    PathAccess, Result, RuntimeFileInfo, RuntimeFileSnapshot, RuntimeFiles, RuntimeKind,
    ShellOptions, StorageScope,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime, macros::datetime};

const START: OffsetDateTime = datetime!(2026-03-04 05:06:06.001 UTC);

#[derive(Default)]
struct Faults {
    move_target: Option<PathBuf>,
    remove_target: Option<PathBuf>,
    lose_lease: Option<(PathBuf, PathBuf)>,
}

struct FaultRuntime {
    host: HostAgentRuntime,
    faults: Mutex<Faults>,
}

#[async_trait]
impl AgentRuntime for FaultRuntime {
    fn kind(&self) -> RuntimeKind {
        self.host.kind()
    }
    fn cwd(&self) -> &Path {
        self.host.cwd()
    }
    fn logger(&self) -> &dyn Logger {
        self.host.logger()
    }
    fn files(&self) -> Option<&dyn RuntimeFiles> {
        Some(self)
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        self.host.storage(scope)
    }
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> Result<ExecResult> {
        self.host.exec(command, args, options).await
    }
    async fn shell(&self, command: &str, options: &ShellOptions) -> Result<ExecResult> {
        self.host.shell(command, options).await
    }
    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>> {
        self.host.read_file(path, options).await
    }
    async fn write_file(
        &self,
        path: &Path,
        content: &[u8],
        options: &FileWriteOptions,
    ) -> Result<()> {
        self.host.write_file(path, content, options).await
    }
    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        self.host.list_files(path, options).await
    }
    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()> {
        self.host.mkdir(path, recursive).await
    }
    async fn remove(&self, path: &Path, recursive: bool) -> Result<()> {
        {
            let mut faults = self.faults.lock().unwrap();
            if faults.remove_target.as_deref() == Some(path) {
                faults.remove_target = None;
                return Err(Error::message("Injected recovery cleanup failure"));
            }
        }
        self.host.remove(path, recursive).await
    }
    async fn read_agent_file(&self, path: &Path) -> Result<Vec<u8>> {
        self.host.read_agent_file(path).await
    }
    fn get_environment_variable(&self, name: &str) -> Result<Option<String>> {
        self.host.get_environment_variable(name)
    }
}

#[async_trait]
impl RuntimeFiles for FaultRuntime {
    async fn inspect(&self, path: &Path) -> Result<RuntimeFileInfo> {
        self.host.inspect(path).await
    }
    async fn canonical_path(&self, path: &Path) -> Result<PathBuf> {
        self.host.canonical_path(path).await
    }
    async fn move_file(&self, source: &Path, target: &Path) -> Result<()> {
        let owner = {
            let mut faults = self.faults.lock().unwrap();
            if faults.move_target.as_deref() == Some(target) {
                faults.move_target = None;
                return Err(Error::message("Injected atomic-write failure"));
            }
            if faults
                .lose_lease
                .as_ref()
                .is_some_and(|(path, _)| path == target)
            {
                faults.lose_lease.take().map(|(_, owner)| owner)
            } else {
                None
            }
        };
        self.host.move_file(source, target).await?;
        if let Some(owner) = owner {
            self.host.remove(&owner, false).await?;
        }
        Ok(())
    }
    async fn remove_empty_directory(&self, path: &Path) -> Result<()> {
        self.host.remove_empty_directory(path).await
    }
    async fn touch(&self, path: &Path, modified_at: f64) -> Result<()> {
        self.host.touch(path, modified_at).await
    }
    async fn ensure_private_directory(&self, path: &Path, recursive: bool) -> Result<()> {
        self.host.ensure_private_directory(path, recursive).await
    }
    async fn snapshot(&self, path: &Path, max_bytes: usize) -> Result<RuntimeFileSnapshot> {
        self.host.snapshot(path, max_bytes).await
    }
    async fn append(
        &self,
        path: &Path,
        content: &[u8],
        expected: Option<&RuntimeFileInfo>,
    ) -> Result<()> {
        self.host.append(path, content, expected).await
    }
}

struct Fixture {
    runtime: Arc<FaultRuntime>,
    store: LocalMemoryStore,
    directory: PathBuf,
    lease: Option<LocalMemoryLease>,
    snapshot: Option<LocalMemoryProcessingSnapshot>,
    active: Option<LocalMemoryAttempt>,
    metadata_stat: Option<fs::Metadata>,
    tokens: Vec<String>,
}

impl Fixture {
    fn new(directory: &Path) -> Self {
        let agent = directory.join("agent");
        let workspace = directory.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let mut options = HostAgentRuntimeOptions::new(directory.join("sessions"), &agent);
        options.path_access = PathAccess::Host;
        let runtime = Arc::new(FaultRuntime {
            host: HostAgentRuntime::new(&workspace, options).unwrap(),
            faults: Mutex::default(),
        });
        let store = LocalMemoryStore::new(
            runtime.clone(),
            &agent,
            LocalMemoryProject {
                canonical_root: workspace,
                key: "1".repeat(64),
            },
            None,
        )
        .unwrap();
        Self {
            runtime,
            store,
            directory: directory.into(),
            lease: None,
            snapshot: None,
            active: None,
            metadata_stat: None,
            tokens: Vec::new(),
        }
    }

    async fn step(
        &mut self,
        step: &Value,
        artifact: &MemoryArtifact,
        now: OffsetDateTime,
    ) -> Result<Value> {
        let store = &self.store;
        let metadata = store.project_directory.join("project.json");
        let transaction = store.staging_directory.join("run-fixture");
        let args = &step.as_array().unwrap()[1..];
        let lease = || self.lease.as_ref().unwrap();
        let snapshot = || self.snapshot.as_ref().unwrap();
        let active = || &self.active.as_ref().unwrap().identity;
        let state = match step[0].as_str().unwrap() {
            "record" => json!(store.record_checkpoint_at(checkpoint(args), now).await?),
            "init" => {
                store
                    .initialize(
                        now + Duration::seconds(
                            args.first().and_then(Value::as_i64).unwrap_or_default(),
                        ),
                    )
                    .await?;
                Value::Null
            }
            "init-invalid-state" => json!(if store.initialize(now).await.is_err() {
                "rejected"
            } else {
                "unexpected success"
            }),
            "lease" => {
                let lease = acquire_local_memory_lease(
                    self.runtime.clone(),
                    &store.project_directory,
                    Default::default(),
                )
                .await?
                .ok_or_else(|| Error::message("Fixture lease unavailable"))?;
                self.tokens.push(lease.token.clone());
                self.lease = Some(lease);
                Value::Null
            }
            "release" => {
                self.lease.as_mut().unwrap().release().await?;
                Value::Null
            }
            "contend" => {
                let other = acquire_local_memory_lease(
                    self.runtime.clone(),
                    &store.project_directory,
                    Default::default(),
                )
                .await?;
                if let Some(mut other) = other {
                    other.release().await?;
                    json!(true)
                } else {
                    json!(false)
                }
            }
            "verify" => json!(lease().verify().await?),
            "snapshot" => {
                let filter = args.get(1).and_then(Value::as_str);
                let selected = store
                    .processing_snapshot(args[0].as_u64().unwrap() as usize, |cp| {
                        filter.is_none_or(|id| id == cp.session_id)
                    })
                    .await?;
                let result = json!({"artifact": selected.artifact, "fingerprint": selected.fingerprint, "checkpoints": selected.checkpoints, "state": selected.state});
                self.snapshot = Some(selected);
                result
            }
            "updates" => json!(
                store
                    .pending_accepted_updates(|cp| args
                        .first()
                        .and_then(Value::as_str)
                        .is_none_or(|id| id == cp.session_id))
                    .await?
            ),
            "drop" => {
                let drops: Vec<_> = args
                    .iter()
                    .map(|pair| CheckpointFailure {
                        checkpoint: checkpoint(pair.as_array().unwrap()),
                        reason: "source_unavailable".into(),
                    })
                    .collect();
                json!(store.drop_checkpoints(lease(), &drops, now).await?)
            }
            "begin" => {
                let started = store
                    .begin_attempt(
                        lease(),
                        BeginLocalMemoryAttempt {
                            run_id: args[0].as_str().unwrap(),
                            base_fingerprint: &snapshot().fingerprint,
                            checkpoints: &snapshot().checkpoints,
                            bypass_retry_at: args
                                .get(1)
                                .and_then(Value::as_bool)
                                .unwrap_or_default(),
                            deadline_at: args.get(2).and_then(Value::as_str),
                        },
                        now + Duration::seconds(
                            args.get(3).and_then(Value::as_i64).unwrap_or_default(),
                        ),
                    )
                    .await?;
                let result = json!(started);
                if started.is_some() {
                    self.active = started;
                }
                result
            }
            "finish" => {
                let outcome = match args[0].as_str().unwrap() {
                    "success" => LocalMemoryAttemptOutcome::Success,
                    "failure" => LocalMemoryAttemptOutcome::Failure {
                        reason: "failed".into(),
                    },
                    _ => unreachable!("unknown outcome"),
                };
                store
                    .finish_attempt(
                        Some(lease()),
                        active(),
                        outcome,
                        now + Duration::seconds(
                            args.get(1).and_then(Value::as_i64).unwrap_or_default(),
                        ),
                    )
                    .await?
            }
            "reset" => {
                let checks = Cell::new(0);
                store
                    .reset_project_control(now, || {
                        checks.set(checks.get() + 1);
                        !args.first().and_then(Value::as_bool).unwrap_or(false) || checks.get() == 1
                    })
                    .await?
            }
            "cancel" => {
                store
                    .finish_attempt(
                        None,
                        active(),
                        LocalMemoryAttemptOutcome::Cancelled { reason: None },
                        now,
                    )
                    .await?
            }
            "cancel-active" => store.cancel_active_attempt(now).await?,
            "reconcile" => {
                store
                    .reconcile_abandoned_attempt(
                        lease(),
                        now + Duration::seconds(
                            args.first().and_then(Value::as_i64).unwrap_or_default(),
                        ),
                    )
                    .await?
            }
            "commit" => {
                let identity = args.first().map(|value| LocalMemoryAttemptIdentity {
                    generation: active().generation,
                    run_id: if *value == "wrong" {
                        "wrong".into()
                    } else {
                        active().run_id.clone()
                    },
                });
                json!(
                    store
                        .commit_at(
                            lease(),
                            &snapshot().fingerprint,
                            if args.get(1).is_some_and(|value| value == "unchanged") {
                                snapshot().artifact.clone()
                            } else {
                                artifact.clone()
                            },
                            &snapshot().checkpoints,
                            identity.as_ref(),
                            Some(now)
                        )
                        .await?
                )
            }
            "project" => {
                let projection = store
                    .project_to(&self.directory.join("sessions"), None)
                    .await?;
                json!({"projection": projection, "files": tree(Path::new(&projection.memory_path))})
            }
            "metadata" => {
                match args[0].as_str() {
                    Some("oversized") => fs::write(&metadata, "x".repeat(65 * 1024))?,
                    Some(text) => fs::write(&metadata, text)?,
                    None => fs::remove_file(&metadata)?,
                }
                Value::Null
            }
            "metadata-read" => read(&metadata),
            "metadata-stat" => {
                let stat = fs::metadata(&metadata)?;
                let mode = stat.mode() & 0o777;
                self.metadata_stat = Some(stat);
                json!(mode)
            }
            "metadata-unchanged" => {
                let before = self.metadata_stat.as_ref().unwrap();
                let after = fs::metadata(&metadata)?;
                json!(before.ino() == after.ino() && before.modified()? == after.modified()?)
            }
            "fail-move" => {
                self.runtime.faults.lock().unwrap().move_target =
                    Some(store.project_directory.join(args[0].as_str().unwrap()));
                Value::Null
            }
            "fail-cleanup" => {
                self.runtime.faults.lock().unwrap().remove_target = Some(transaction);
                Value::Null
            }
            "lose-lease-on-replace" => {
                self.runtime.faults.lock().unwrap().lose_lease = Some((
                    store.current_directory.clone(),
                    store
                        .project_directory
                        .join(format!("writer.owner.{}.json", lease().token)),
                ));
                Value::Null
            }
            "replace-current" => {
                hydrate_memory_directory(
                    self.runtime.as_ref(),
                    artifact.clone(),
                    &store.current_directory,
                    &Default::default(),
                    true,
                )
                .await?;
                Value::Null
            }
            "broken-current" => {
                fs::write(
                    store.current_directory.join("summary.md"),
                    "[Missing](pages/workflows/missing.md)",
                )?;
                fs::write(
                    store.current_directory.join("index.md"),
                    "# Incomplete index",
                )?;
                fs::create_dir_all(store.current_directory.join("pages/workflows"))?;
                fs::write(
                    store.current_directory.join("pages/workflows/release.md"),
                    "# Release without navigation or provenance",
                )?;
                Value::Null
            }
            "change-state-fingerprint" => {
                let mut state = store.status().await?;
                state["memoryFingerprint"] = "0".repeat(64).into();
                fs::write(&store.state_path, felan_json::to_string(&state))?;
                Value::Null
            }
            "legacy-checkpoint" => {
                let mut state = store.status().await?;
                let entry = &mut state["pending"]["session-1"];
                let mut checkpoint = json!({"old": true});
                for (key, value) in entry["checkpoint"].as_object().unwrap() {
                    checkpoint[key] = value.clone();
                }
                *entry = json!({"recordedAt":entry["recordedAt"],"legacy":"keep","checkpoint":checkpoint});
                fs::write(&store.state_path, felan_json::to_string(&state))?;
                Value::Null
            }
            "state" => {
                fs::write(&store.state_path, args[0].as_str().unwrap())?;
                Value::Null
            }
            "control" => {
                match args[0].as_str() {
                    None => fs::remove_file(&store.control_path)?,
                    Some("oversized") => fs::write(
                        &store.control_path,
                        felan_json::to_string(
                            &json!({"version":1,"generation":0,"consecutiveFailures":0,"updatedAt":"2026-03-04","extra":"x".repeat(64 * 1024)}),
                        ),
                    )?,
                    Some(text) => fs::write(&store.control_path, text)?,
                }
                Value::Null
            }
            "read-control" => store.control(now).await?,
            "control-mode" => json!(fs::metadata(&store.control_path)?.mode() & 0o777),
            "invalid-active" => {
                let mut control = store.control(now).await?;
                let active = &mut control["activeAttempt"];
                match args[0].as_str().unwrap() {
                    "generation" => active["generation"] = 9.into(),
                    "empty" => active["checkpoints"] = json!([]),
                    "duplicate" => {
                        active["checkpoints"] =
                            json!([active["checkpoints"][0], active["checkpoints"][0]])
                    }
                    "deadline" => active["deadlineAt"] = active["startedAt"].clone(),
                    "cursor" => active["checkpoints"] = json!([{}]),
                    _ => unreachable!("unknown malformed attempt fixture"),
                }
                fs::write(&store.control_path, felan_json::to_string(&control))?;
                Value::Null
            }
            "strip-publication" => {
                let mut control = store.control(now).await?;
                control["activeAttempt"] = json!(self.active.as_ref().unwrap());
                fs::write(&store.control_path, felan_json::to_string(&control))?;
                Value::Null
            }
            "manifest" => {
                let attempt = self.active.as_ref().unwrap();
                let path = store
                    .project_directory
                    .join("runs")
                    .join(&attempt.identity.run_id);
                fs::create_dir_all(&path)?;
                let fingerprint = if args[0] == true {
                    memory_artifact_fingerprint(&artifact.files)
                } else {
                    attempt.base_fingerprint.clone()
                };
                let checkpoints: Vec<_> = attempt
                    .checkpoints
                    .iter()
                    .map(|entry| entry.checkpoint())
                    .collect();
                fs::write(
                    path.join("manifest.json"),
                    felan_json::to_string(&json!({
                        "version":1,"kind":"memory","phase":"publish","sessionId":attempt.identity.run_id,"projectKey":"1".repeat(64),
                        "startedAt":attempt.started_at,"baseFingerprint":attempt.base_fingerprint,"outputFingerprint":fingerprint,"checkpoints":checkpoints,
                    })),
                )?;
                Value::Null
            }
            "raw-journal" => {
                fs::create_dir(&transaction)?;
                fs::write(transaction.join("commit.json"), args[0].as_str().unwrap())?;
                Value::Null
            }
            "fifo-journal" => {
                fs::create_dir(&transaction)?;
                assert!(
                    Command::new("mkfifo")
                        .arg(transaction.join("commit.json"))
                        .status()?
                        .success()
                );
                Value::Null
            }
            "symlink-transaction" => {
                let external = self.directory.join("external");
                fs::create_dir(&external)?;
                fs::write(external.join("sentinel.txt"), "outside storage")?;
                symlink(external, transaction)?;
                Value::Null
            }
            "journal" => {
                let phase = args[0].as_str().unwrap();
                let base = snapshot();
                let output = if phase == "unchanged" {
                    &base.artifact
                } else {
                    artifact
                };
                let fingerprint = memory_artifact_fingerprint(&output.files);
                let journal = if phase == "legacy" {
                    json!({"version":1,"baseFingerprint":base.fingerprint,"fingerprint":fingerprint,"processed":["session-1"]})
                } else {
                    let phase = if phase == "unchanged" {
                        "published"
                    } else {
                        phase
                    };
                    json!({"version":2,"phase":phase,"baseFingerprint":base.fingerprint,"fingerprint":fingerprint,"checkpoints":base.checkpoints})
                };
                fs::create_dir(&transaction)?;
                let stage = transaction.join("memory");
                hydrate_memory_directory(
                    self.runtime.as_ref(),
                    output.clone(),
                    &stage,
                    &Default::default(),
                    false,
                )
                .await?;
                fs::write(
                    transaction.join("commit.json"),
                    felan_json::to_string(&journal),
                )?;
                if args[1] != "staged" {
                    fs::rename(&store.current_directory, transaction.join("previous"))?;
                }
                if args[1] == "new-output" {
                    fs::rename(stage, &store.current_directory)?;
                }
                Value::Null
            }
            "dump" => self.dump(),
            other => panic!("Unknown fixture operation: {other}"),
        };
        Ok(state)
    }

    fn normalize(&self, value: &Value) -> String {
        let mut json =
            felan_json::to_string(value).replace(self.directory.to_str().unwrap(), "<case>");
        for (i, token) in self.tokens.iter().enumerate() {
            json = json.replace(token, &format!("<lease-{i}>"));
        }
        json
    }

    fn dump(&self) -> Value {
        let store = &self.store;
        let staging: Vec<_> = entries(&store.staging_directory)
            .iter()
            .map(|item| {
                if item.file_type().unwrap().is_dir() {
                    let files = tree(&item.path());
                    json!({"journal": files.get("commit.json"), "files": files})
                } else {
                    json!("<symlink>")
                }
            })
            .collect();
        let external = self.directory.join("external");
        let runs = store.project_directory.join("runs");
        let metadata: Vec<_> = entries(&store.project_directory)
            .into_iter()
            .map(|entry| entry.file_name().into_string().unwrap())
            .filter(|name| name.starts_with("project.json"))
            .collect();
        json!({
            "state": read(&store.state_path), "control": read(&store.control_path),
            "project": read(&store.project_directory.join("project.json")),
            "current": store.current_directory.exists().then(|| tree(&store.current_directory)), "staging": staging,
            "external": external.exists().then(|| tree(&external)), "runs": runs.exists().then(|| tree(&runs)), "metadataFiles": metadata,
        })
    }
}

fn checkpoint(args: &[Value]) -> SessionCheckpoint {
    let id = args[0].as_str().unwrap();
    let leaf = args[1].as_u64().unwrap();
    SessionCheckpoint {
        session_id: id.into(),
        session_file: format!("/sessions/{id}.jsonl"),
        leaf_id: (leaf != 0).then(|| format!("leaf-{leaf}")),
        transcript_digest: leaf.to_string().repeat(64),
    }
}

fn entries(path: &Path) -> Vec<fs::DirEntry> {
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap())
        .collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    entries
}

fn tree(path: &Path) -> Value {
    fn walk(base: &Path, path: &Path, output: &mut Map<String, Value>) {
        for item in entries(path) {
            let kind = item.file_type().unwrap();
            let child = item.path();
            if kind.is_dir() {
                walk(base, &child, output);
            } else {
                let text = if kind.is_file() {
                    fs::read_to_string(&child).unwrap()
                } else if kind.is_symlink() {
                    "<symlink>".into()
                } else {
                    "<other>".into()
                };
                output.insert(
                    child.strip_prefix(base).unwrap().to_str().unwrap().into(),
                    text.into(),
                );
            }
        }
    }
    let mut output = Map::new();
    walk(path, path, &mut output);
    output.into()
}

fn read(path: &Path) -> Value {
    match fs::read_to_string(path) {
        Ok(text) if text.len() > 64 * 1024 => json!({"sha256": hex::encode(Sha256::digest(text))}),
        Ok(text) => text.into(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(error) => panic!("{path:?}: {error}"),
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorded_store_cases_match_the_live_typescript_oracle() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/store-oracle.mjs");
    match Command::new("node").arg(script).output() {
        Ok(output) if output.status.code() == Some(77) => {
            eprintln!("{}", String::from_utf8_lossy(&output.stdout))
        }
        Ok(output) => {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stdout, include_bytes!("store.json"));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing; Rust replays store.json")
        }
        Err(error) => panic!("{error}"),
    }
}

#[tokio::test]
async fn store_transactions_match_typescript() {
    let recorded = felan_json::parse(include_str!("store.json")).unwrap();
    let artifact = serde_json::from_value(recorded["artifact"].clone()).unwrap();
    let root = tempfile::Builder::new()
        .prefix("felan-memory-store-")
        .tempdir_in("/tmp")
        .unwrap();
    for (index, case) in recorded["cases"].as_array().unwrap().iter().enumerate() {
        let mut fixture = Fixture::new(&root.path().join(index.to_string()));
        fixture.store.initialize(START).await.unwrap();
        let name = case["name"].as_str().unwrap();
        for (i, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let now = START + Duration::seconds((i + 1) as i64);
            let result = fixture
                .step(step, &artifact, now)
                .await
                .unwrap_or_else(|error| json!({"error": error.to_string()}));
            assert_eq!(
                fixture.normalize(&result),
                felan_json::to_string(&case["actual"][i]),
                "{name}, step {}: {step}",
                i + 1
            );
        }
        assert_eq!(
            fixture.normalize(&fixture.dump()),
            felan_json::to_string(&case["files"]),
            "{name}, on-disk files"
        );
        if let Some(lease) = &mut fixture.lease {
            lease.release().await.unwrap();
        }
    }
}
