#![cfg(unix)]

use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
};

use felan_ext_memory::{
    contracts::SessionCheckpoint,
    local::{
        lease::acquire_local_memory_lease,
        lock::{LocalFileLockOptions, acquire_local_file_lock, with_local_file_lock},
        project::resolve_local_memory_project,
        store::LocalMemoryStore,
    },
};
use felan_runtime::{AgentRuntime, HostAgentRuntime, HostAgentRuntimeOptions, PathAccess};
use serde_json::{Value, json};
use time::macros::datetime;

fn fixture_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("felan-memory-peer-")
        .rand_bytes(10)
        .tempdir_in("/tmp")
        .unwrap()
}

fn node(directory: &Path, action: &str) -> Command {
    let mut command = Command::new("node");
    command
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/storage-peer.mjs"
        ))
        .arg(directory)
        .arg(action);
    command
}

async fn peer(directory: &Path, action: &'static str) -> Option<Value> {
    let directory = directory.to_owned();
    let result = tokio::task::spawn_blocking(move || node(&directory, action).output())
        .await
        .unwrap();
    match result {
        Ok(result) if result.status.code() == Some(77) => {
            eprintln!("{}", String::from_utf8_lossy(&result.stdout));
            None
        }
        Ok(result) => {
            assert!(
                result.status.success(),
                "{action}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            Some(felan_json::parse(std::str::from_utf8(&result.stdout).unwrap()).unwrap())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing");
            None
        }
        Err(error) => panic!("node {action}: {error}"),
    }
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn pi_and_rust_share_the_writer_lease_and_state_lock_without_lost_updates() {
    let directory = fixture_dir();
    let root = directory.path();
    let Some(baseline) = peer(root, "baseline").await else {
        return;
    };
    let mut options = HostAgentRuntimeOptions::new(root.join("session"), root.join("agent"));
    options.path_access = PathAccess::Host;
    options.agent_dir = Some(root.join("agent"));
    let runtime: Arc<dyn AgentRuntime> = Arc::new(HostAgentRuntime::new(root, options).unwrap());
    let project = resolve_local_memory_project(runtime.as_ref(), root).await;
    let store = LocalMemoryStore::new(runtime.clone(), &root.join("agent"), project, None).unwrap();
    store
        .initialize(datetime!(2026-03-04 05:06:06.001 UTC))
        .await
        .unwrap();
    let checkpoint = |n: u32| SessionCheckpoint {
        session_id: "session".into(),
        session_file: "legacy-session.jsonl".into(),
        leaf_id: Some(format!("leaf-{n}")),
        transcript_digest: n.to_string().repeat(64),
    };
    assert!(
        store
            .record_checkpoint_at(checkpoint(1), datetime!(2026-03-04 05:06:07.001 UTC))
            .await
            .unwrap()
    );
    let options = LocalFileLockOptions {
        realpath: false,
        ..Default::default()
    };
    let mut lock = acquire_local_file_lock(runtime.clone(), &store.state_path, options.clone())
        .await
        .unwrap();
    let mut lease = acquire_local_memory_lease(
        runtime.clone(),
        &store.project_directory,
        Default::default(),
    )
    .await
    .unwrap()
    .unwrap();
    let owner = std::fs::read_to_string(
        store
            .project_directory
            .join(format!("writer.owner.{}.json", lease.token)),
    )
    .unwrap();
    let node_owner = felan_json::parse(baseline["owner"].as_str().unwrap()).unwrap();
    assert_eq!(node_owner["pid"], baseline["pid"]);
    let owner = felan_json::parse(&owner).unwrap();
    assert_eq!(owner["token"], lease.token);
    assert_eq!(owner["acquiredAt"], lease.acquired_at);
    assert_eq!(owner["pid"], std::process::id());
    assert_eq!(
        node_owner.as_object().unwrap().keys().collect::<Vec<_>>(),
        owner.as_object().unwrap().keys().collect::<Vec<_>>()
    );
    assert!(lease.verify().await.unwrap());
    let observed = peer(root, "contended").await.unwrap();
    lock.release().await.unwrap();
    lease.release().await.unwrap();
    assert_eq!(
        observed,
        json!({"code":"ELOCKED","message":"Lock file is already being held","writerAvailable":false})
    );
    assert_eq!(peer(root, "write").await.unwrap()["wrote"], true);

    let mut child = ChildGuard(
        node(root, "hold")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut out = BufReader::new(child.0.stdout.take().unwrap());
    let mut ready = String::new();
    out.read_line(&mut ready).unwrap();
    assert_eq!(ready, "ready\n");
    let result = acquire_local_file_lock(runtime.clone(), &store.state_path, options).await;
    assert!(matches!(result, Err(error) if error.code().as_deref() == Some("ELOCKED")));
    child.0.stdin.take().unwrap().write_all(b"done\n").unwrap();
    assert!(child.0.wait().unwrap().success());

    assert!(
        store
            .record_checkpoint_at(checkpoint(3), datetime!(2026-03-04 05:06:09.001 UTC))
            .await
            .unwrap()
    );
    assert!(!store.record_checkpoint(checkpoint(3)).await.unwrap());
    for (name, path) in [
        ("state", store.state_path.clone()),
        ("control", store.control_path.clone()),
        ("project", store.project_directory.join("project.json")),
        ("index", store.current_directory.join("index.md")),
        ("summary", store.current_directory.join("summary.md")),
    ] {
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            baseline[name],
            "{name}"
        );
    }
    let paths = std::fs::read_dir(&store.project_directory)
        .unwrap()
        .collect::<std::io::Result<Vec<_>>>()
        .unwrap();
    let mut files = paths
        .iter()
        .map(|p| p.file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    files.sort();
    assert_eq!(json!(files), baseline["files"]);
    let mut dirs = paths
        .iter()
        .filter(|p| p.file_type().unwrap().is_dir())
        .map(|p| p.file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    dirs.sort();
    assert_eq!(json!(dirs), baseline["directories"]);
}

#[tokio::test]
async fn projection_is_non_authoritative_and_refuses_symlinks() {
    use felan_ext_memory::local::hydration::read_memory_directory;
    use felan_ext_memory::validation::{MemoryValidationOptions, ValidationMode};
    use std::os::unix::fs::symlink;

    let directory = fixture_dir();
    let root = directory.path();
    let mut options = HostAgentRuntimeOptions::new(root.join("session"), root.join("agent"));
    options.path_access = PathAccess::Host;
    options.agent_dir = Some(root.join("agent"));
    let runtime: Arc<dyn AgentRuntime> = Arc::new(HostAgentRuntime::new(root, options).unwrap());
    let project = resolve_local_memory_project(runtime.as_ref(), root).await;
    let store = LocalMemoryStore::new(runtime.clone(), &root.join("agent"), project, None).unwrap();
    store
        .initialize(datetime!(2026-03-04 05:06:06.001 UTC))
        .await
        .unwrap();
    let before = store.read_current().await.unwrap();
    let projection = store.project_to(&root.join("session"), None).await.unwrap();
    assert_eq!(projection.fingerprint, before.fingerprint);
    let target = root.join("session/.memory");
    std::fs::write(target.join("summary.md"), "session-only change").unwrap();
    assert_eq!(store.read_current().await.unwrap(), before);
    std::fs::write(store.current_directory.join(".DS_Store"), "metadata").unwrap();
    assert_eq!(store.read_current().await.unwrap(), before);
    assert!(
        read_memory_directory(
            runtime.as_ref(),
            &store.current_directory,
            &MemoryValidationOptions::default()
        )
        .await
        .is_err()
    );
    let run_path = root.join("session/.memory/summary.md");
    std::fs::remove_file(&run_path).unwrap();
    symlink(store.current_directory.join("summary.md"), &run_path).unwrap();
    let error = read_memory_directory(
        runtime.as_ref(),
        &target,
        &MemoryValidationOptions {
            mode: ValidationMode::Read,
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), "Unsafe memory entry type: summary.md");
    std::fs::remove_dir_all(&target).unwrap();
    symlink(&store.current_directory, &target).unwrap();
    assert_eq!(
        store
            .project_to(&root.join("session"), None)
            .await
            .unwrap_err()
            .to_string(),
        "Refusing to hydrate through a symlink"
    );
    assert_eq!(store.read_current().await.unwrap(), before);
}

#[tokio::test]
async fn replaced_owner_record_fences_writer() {
    let directory = fixture_dir();
    let root = directory.path();
    let mut options = HostAgentRuntimeOptions::new(root.join("session"), root.join("agent"));
    options.path_access = PathAccess::Host;
    options.agent_dir = Some(root.join("agent"));
    let runtime: Arc<dyn AgentRuntime> = Arc::new(HostAgentRuntime::new(root, options).unwrap());
    let project = root.join("project");
    let mut lease = acquire_local_memory_lease(runtime.clone(), &project, Default::default())
        .await
        .unwrap()
        .unwrap();
    assert!(lease.verify().await.unwrap());
    assert!(
        acquire_local_memory_lease(runtime, &project, Default::default())
            .await
            .unwrap()
            .is_none()
    );
    let record = project.join(format!("writer.owner.{}.json", lease.token));
    std::fs::write(&record, "{\"token\":\"different\"}\n").unwrap();
    assert!(!lease.verify().await.unwrap());
    lease.release().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(record).unwrap(),
        "{\"token\":\"different\"}\n"
    );
}

/// The state lock is released by marking its directory stale, and the next holder takes the
/// directory over. Tasks that start that takeover together must each get the lock in turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tasks_of_one_process_take_a_released_lock_over_in_turn() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let directory = fixture_dir();
    let root = directory.path();
    let mut options = HostAgentRuntimeOptions::new(root.join("session"), root.join("agent"));
    options.path_access = PathAccess::Host;
    options.agent_dir = Some(root.join("agent"));
    let runtime: Arc<dyn AgentRuntime> = Arc::new(HostAgentRuntime::new(root, options).unwrap());
    let target = root.join("state.json");
    let holders = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..6 {
        let (runtime, target, holders) = (runtime.clone(), target.clone(), holders.clone());
        tasks.push(tokio::spawn(async move {
            for _ in 0..40 {
                // The retry schedule of the memory store's state lock.
                let options = LocalFileLockOptions {
                    realpath: false,
                    retry_delays: (0..20)
                        .map(|i| Duration::from_millis((10 << i).min(100)))
                        .collect(),
                    ..Default::default()
                };
                with_local_file_lock(runtime.clone(), &target, options, async {
                    assert_eq!(holders.fetch_add(1, Ordering::SeqCst), 0, "two holders");
                    tokio::task::yield_now().await;
                    holders.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
                .await
                .unwrap();
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
}

/// The state file is replaced by rename on every recorded checkpoint. A reader that overlaps a
/// replacement must get the old or the new state, never an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reader_never_fails_while_the_state_file_is_replaced() {
    let directory = fixture_dir();
    let root = directory.path();
    let mut options = HostAgentRuntimeOptions::new(root.join("session"), root.join("agent"));
    options.path_access = PathAccess::Host;
    options.agent_dir = Some(root.join("agent"));
    let runtime: Arc<dyn AgentRuntime> = Arc::new(HostAgentRuntime::new(root, options).unwrap());
    let project = resolve_local_memory_project(runtime.as_ref(), root).await;
    let store = Arc::new(
        LocalMemoryStore::new(runtime.clone(), &root.join("agent"), project, None).unwrap(),
    );
    store
        .initialize(datetime!(2026-03-04 05:06:06.001 UTC))
        .await
        .unwrap();
    let writer = tokio::spawn({
        let store = store.clone();
        async move {
            for n in 0..300_u32 {
                let checkpoint = SessionCheckpoint {
                    session_id: "session".into(),
                    session_file: "legacy-session.jsonl".into(),
                    leaf_id: Some(format!("leaf-{n}")),
                    transcript_digest: format!("{n:064}"),
                };
                store.record_checkpoint(checkpoint).await.unwrap();
            }
        }
    });
    let mut reads = 0_u32;
    while !writer.is_finished() {
        let state = store.status().await.unwrap();
        assert!(state["pending"].is_object());
        reads += 1;
    }
    writer.await.unwrap();
    assert!(reads > 0);
}
