#![cfg(unix)]

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use felan_ext_memory::local::lease::{
    LocalMemoryLease, LocalMemoryLeaseOptions, acquire_local_memory_lease,
};
use felan_runtime::{AgentRuntime, HostAgentRuntime, HostAgentRuntimeOptions, PathAccess};
use serde_json::{Value, json};

struct Fixture {
    directory: tempfile::TempDir,
    runtime: Arc<dyn AgentRuntime>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .prefix("felan-memory-lease-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = directory.path();
        let mut options = HostAgentRuntimeOptions::new(root.join("session"), root.join("agent"));
        options.path_access = PathAccess::Host;
        let runtime = Arc::new(HostAgentRuntime::new(root, options).unwrap());
        Self { directory, runtime }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    async fn acquire(&self, name: &str) -> felan_runtime::Result<Option<LocalMemoryLease>> {
        acquire_local_memory_lease(
            self.runtime.clone(),
            &self.path(name),
            LocalMemoryLeaseOptions {
                stale_ms: 30_000,
                update_ms: 1_000,
            },
        )
        .await
    }

    fn owner(&self, name: &str, lease: &LocalMemoryLease) -> PathBuf {
        self.path(name)
            .join(format!("writer.owner.{}.json", lease.token))
    }

    async fn touch(&self, path: &Path, offset: f64) {
        let now = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        self.runtime
            .files()
            .unwrap()
            .touch(path, now as f64 + offset)
            .await
            .unwrap();
    }

    async fn legacy(&self, name: &str, offset: f64, populated: bool) -> PathBuf {
        let lock = self.path(name).join("writer.lock");
        fs::create_dir_all(&lock).unwrap();
        let owner = lock.join("owner.json");
        fs::write(&owner, "{\"token\":\"legacy\"}").unwrap();
        if populated {
            fs::write(lock.join("marker"), "owned elsewhere").unwrap();
        }
        self.touch(&lock, offset).await;
        owner
    }
}

fn matches_typescript(case: &str, observed: Value) {
    let expected = felan_json::parse(include_str!("lease.json")).unwrap();
    assert_eq!(
        felan_json::to_string(&observed),
        felan_json::to_string(&expected[case]),
        "{case}",
    );
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn typescript_lease_oracle_is_current() {
    match Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/lease-oracle.mjs"
        ))
        .output()
    {
        Ok(result) if result.status.code() == Some(77) => {
            eprintln!("{}", String::from_utf8_lossy(&result.stdout));
        }
        Ok(result) => assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: node missing")
        }
        Err(error) => panic!("lease oracle: {error}"),
    }
}

#[tokio::test]
async fn lease_fences_replaced_owner_token() {
    let fixture = Fixture::new();
    let mut lease = fixture.acquire("single").await.unwrap().unwrap();
    let path = fixture.owner("single", &lease);
    let contended = fixture.acquire("single").await.unwrap().is_none();
    let initial = lease.verify().await.unwrap();
    fs::write(&path, "{\"token\":\"new-owner\"}\n").unwrap();
    let fenced = !lease.verify().await.unwrap();
    let signaled = lease.compromised().is_cancelled();
    lease.release().await.unwrap();
    lease.release().await.unwrap();
    matches_typescript(
        "singleOwner",
        json!({
            "contended": contended, "initial": initial, "fenced": fenced,
            "signaled": signaled, "replacement": fs::read_to_string(path).unwrap(),
        }),
    );
}

#[tokio::test]
async fn lease_takes_over_expired_locks() {
    let fixture = Fixture::new();
    let mut old = fixture.acquire("expired").await.unwrap().unwrap();
    let path = fixture.owner("expired", &old);
    for lock in ["writer.lock", "writer.gate.lock"] {
        fixture
            .touch(&fixture.path("expired").join(lock), -86_400_000.0)
            .await;
    }
    let mut next = fixture.acquire("expired").await.unwrap().unwrap();
    matches_typescript(
        "staleTakeover",
        json!({
            "oldFenced": !old.verify().await.unwrap(), "newCurrent": next.verify().await.unwrap(),
            "oldMetadata": path.try_exists().unwrap(),
        }),
    );
    next.release().await.unwrap();
    old.release().await.unwrap();
}

#[tokio::test]
async fn lease_heartbeat_preserves_fence_and_signals_lock_loss() {
    let fixture = Fixture::new();
    let mut lease = fixture.acquire("heartbeat").await.unwrap().unwrap();
    let lock = fixture.path("heartbeat/writer.lock");
    let modified = || fs::metadata(&lock).unwrap().modified().unwrap();
    let before = modified();
    let timeout = Duration::from_secs(20);
    let updated = tokio::time::timeout(timeout, async {
        while modified() == before {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .is_ok();
    let verified = lease.verify().await.unwrap();
    let signal = lease.compromised();
    let healthy = !signal.is_cancelled();
    fs::remove_dir(&lock).unwrap();
    let compromise = tokio::time::timeout(timeout, signal.cancelled())
        .await
        .is_ok();
    let fenced = !lease.verify().await.unwrap();
    lease.release().await.unwrap();
    matches_typescript(
        "heartbeat",
        json!({
            "updated": updated, "verified": verified, "healthy": healthy, "compromise": compromise, "fenced": fenced,
        }),
    );
}

#[tokio::test]
async fn lease_migrates_stale_legacy_owner_and_preserves_fresh_lock() {
    let fixture = Fixture::new();
    let stale = fixture.legacy("legacy", -86_400_000.0, false).await;
    let mut lease = fixture.acquire("legacy").await.unwrap().unwrap();
    let fresh = fixture.legacy("fresh", 30_000.0, false).await;
    matches_typescript(
        "legacyMigration",
        json!({
            "staleOwner": stale.try_exists().unwrap(), "current": lease.verify().await.unwrap(),
            "freshBlocked": fixture.acquire("fresh").await.unwrap().is_none(),
            "freshOwner": fs::read_to_string(fresh).unwrap(),
        }),
    );
    lease.release().await.unwrap();
}

#[tokio::test]
async fn lease_leaves_populated_legacy_directory_owned() {
    let fixture = Fixture::new();
    let owner = fixture.legacy("populated", -86_400_000.0, true).await;
    matches_typescript(
        "populatedLegacy",
        json!({
            "blocked": fixture.acquire("populated").await.unwrap().is_none(),
            "owner": owner.try_exists().unwrap(),
            "marker": fs::read_to_string(fixture.path("populated/writer.lock/marker")).unwrap(),
        }),
    );
}

#[tokio::test]
async fn lease_fenced_release_leaves_successor_current() {
    let fixture = Fixture::new();
    let mut old = fixture.acquire("successor").await.unwrap().unwrap();
    let old_owner = fixture.owner("successor", &old);
    for lock in ["writer.lock", "writer.gate.lock"] {
        fs::remove_dir(fixture.path("successor").join(lock)).unwrap();
    }
    let mut successor = fixture.acquire("successor").await.unwrap().unwrap();
    old.release().await.unwrap();
    matches_typescript(
        "successor",
        json!({
            "current": successor.verify().await.unwrap(), "oldMetadata": old_owner.try_exists().unwrap(),
            "blocked": fixture.acquire("successor").await.unwrap().is_none(),
        }),
    );
    successor.release().await.unwrap();
}

#[tokio::test]
async fn lease_failed_acquisition_cleans_up_and_releases_locks() {
    let fixture = Fixture::new();
    let directory = fixture.path("fault");
    let blocker = directory.join("writer.owner.unexpected");
    fs::create_dir_all(&blocker).unwrap();
    let failed = fixture.acquire("fault").await.is_err();
    let mut after = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("writer.owner."))
        .collect::<Vec<_>>();
    after.sort_unstable();
    fs::remove_dir(&blocker).unwrap();
    let mut recovered = fixture.acquire("fault").await.unwrap().unwrap();
    matches_typescript(
        "acquisitionCleanup",
        json!({
            "failed": failed, "after": after, "recovered": recovered.verify().await.unwrap(),
        }),
    );
    recovered.release().await.unwrap();
}
