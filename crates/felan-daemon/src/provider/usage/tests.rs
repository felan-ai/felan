use super::*;
use felan_runtime::{LocalRuntimeStorage, create_local_runtime_storage};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tempfile::TempDir;
use time::format_description::well_known::Rfc3339;
use tokio::sync::Semaphore;

fn recorded() -> Value {
    felan_json::parse(include_str!("../../../cases/savings/reference.json")).unwrap()
}

fn assert_usage(totals: Totals, reference: &Value) {
    assert_eq!(
        felan_json::to_string(&totals.json()),
        felan_json::to_string(&reference["usage"])
    );
}

fn store(files: &Value) -> (TempDir, LocalRuntimeStorage) {
    let scratch = tempfile::tempdir_in("/tmp").unwrap();
    let root = scratch.path().canonicalize().unwrap();
    for (name, bytes) in files.as_object().unwrap() {
        let path = root.join(ROOT).join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes.as_str().unwrap()).unwrap();
    }
    let storage = create_local_runtime_storage(root);
    (scratch, storage)
}

#[tokio::test]
async fn savings_command_matches_mixed_archive_recording() {
    let reference = recorded();
    let (_scratch, storage) = store(&reference["files"]);
    let report = read_report(&storage, &CancellationToken::new(), None, |_| true)
        .await
        .unwrap();
    let dashboard = crate::savings_dashboard::build(crate::savings_dashboard::DashboardInput {
        buckets: &report.buckets,
        diagnostics: &report.diagnostics,
        now: OffsetDateTime::parse(reference["now"].as_str().unwrap(), &Rfc3339).unwrap(),
        current_session_id: "resumed",
        current_project_key: "project",
        cwd: reference["cwd"].as_str().unwrap(),
        sessions: &[],
        range: Some("all"),
        tab: Some("extensions"),
    })
    .unwrap();
    let expected = &reference["document"];
    assert_eq!(
        json!(format!("Estimated savings: {}", dashboard.summary)),
        expected["fallback"]
    );
    assert_eq!(json!(dashboard.markdown), expected["markdown"]);
    assert_eq!(dashboard.data.as_ref().unwrap(), &expected["data"]);
}

struct CountedStorage {
    storage: LocalRuntimeStorage,
    reads: Mutex<Vec<PathBuf>>,
    actions: Mutex<Vec<(&'static str, String)>>,
    cancel_after_write: Option<CancellationToken>,
    listings: AtomicUsize,
    started: Semaphore,
    gate: Option<Semaphore>,
}

impl CountedStorage {
    fn new(storage: LocalRuntimeStorage, gate: Option<Semaphore>) -> Self {
        Self {
            storage,
            reads: Mutex::default(),
            actions: Mutex::default(),
            cancel_after_write: None,
            listings: AtomicUsize::default(),
            started: Semaphore::new(0),
            gate,
        }
    }

    fn listings(&self) -> usize {
        self.listings.load(Ordering::Relaxed)
    }
}

#[async_trait::async_trait]
impl AgentRuntimeStorage for CountedStorage {
    fn root(&self) -> &Path {
        self.storage.root()
    }

    async fn read_file(
        &self,
        path: &Path,
        options: &FileReadOptions,
    ) -> felan_runtime::Result<Vec<u8>> {
        self.reads.lock().unwrap().push(path.into());
        self.storage.read_file(path, options).await
    }

    async fn list_files(
        &self,
        path: &Path,
        options: &ListFilesOptions,
    ) -> felan_runtime::Result<Vec<PathBuf>> {
        self.listings.fetch_add(1, Ordering::Relaxed);
        if let Some(gate) = &self.gate {
            self.started.add_permits(1);
            gate.acquire().await.unwrap().forget();
        }
        self.storage.list_files(path, options).await
    }

    async fn write_file(&self, path: &Path, bytes: &[u8]) -> felan_runtime::Result<()> {
        self.storage.write_file(path, bytes).await?;
        self.actions
            .lock()
            .unwrap()
            .push(("write", normalized_file(path.strip_prefix(ROOT).unwrap())));
        if let Some(signal) = &self.cancel_after_write {
            signal.cancel();
        }
        Ok(())
    }

    async fn append_file(&self, path: &Path, bytes: &[u8]) -> felan_runtime::Result<()> {
        self.storage.append_file(path, bytes).await
    }

    async fn mkdir(&self, path: &Path, recursive: bool) -> felan_runtime::Result<()> {
        self.storage.mkdir(path, recursive).await
    }

    async fn remove(&self, path: &Path, recursive: bool) -> felan_runtime::Result<()> {
        self.storage.remove(path, recursive).await?;
        self.actions
            .lock()
            .unwrap()
            .push(("remove", normalized_file(path.strip_prefix(ROOT).unwrap())));
        Ok(())
    }
}

#[tokio::test]
async fn bounded_usage_matches_archive_recording_and_skips_nonoverlap() {
    let reference = recorded();
    let (_scratch, storage) = store(&reference["files"]);
    let storage = CountedStorage::new(storage, None);
    let day = reference["day"].as_str().unwrap();
    let report = read_report(&storage, &CancellationToken::new(), Some((day, day)), |b| {
        includes((day, day), b)
    })
    .await
    .unwrap();
    assert_usage(Totals::from_report(&report), &reference);
    assert_eq!(json!(*storage.reads.lock().unwrap()), reference["reads"]);
}

fn normalized_file(file: &Path) -> String {
    let name = file.to_str().unwrap();
    if name.starts_with("archive/") {
        let (prefix, id) = name
            .strip_suffix(".json")
            .unwrap()
            .rsplit_once('_')
            .unwrap();
        uuid::Uuid::parse_str(id).unwrap();
        format!("{prefix}.json")
    } else {
        name.to_owned()
    }
}

#[tokio::test]
async fn compaction_matches_original_archive_and_live_generations() {
    let reference = recorded();
    let now = OffsetDateTime::parse(reference["now"].as_str().unwrap(), &Rfc3339).unwrap();
    for (name, interrupt) in [("compaction", false), ("interruption", true)] {
        let (_scratch, storage) = store(&reference["compactFiles"]);
        let signal = CancellationToken::new();
        let mut storage = CountedStorage::new(storage, None);
        storage.cancel_after_write = interrupt.then(|| signal.clone());
        let expected = &reference[name];
        let totals = |report: &Report| felan_json::to_string(&Totals::from_report(report).json());
        let before = read_report(&storage, &CancellationToken::new(), None, |_| true)
            .await
            .unwrap();
        assert_eq!(totals(&before), felan_json::to_string(&expected["before"]));
        let work = compact_storage(&storage, now, &signal).await;
        if interrupt {
            assert_eq!(work.unwrap_err().message, "Operation cancelled.");
        } else {
            assert!(work.unwrap());
            assert!(!compact_storage(&storage, now, &signal).await.unwrap());
        }
        let signal = CancellationToken::new();
        let after = read_report(&storage, &signal, None, |_| true)
            .await
            .unwrap();
        assert_eq!(totals(&after), felan_json::to_string(&expected["after"]));
        assert_eq!(json!(*storage.actions.lock().unwrap()), expected["actions"]);
        let mut actual = serde_json::Map::new();
        for file in list(&storage, &signal).await.unwrap() {
            let bytes = storage
                .read_file(&Path::new(ROOT).join(&file), &FileReadOptions::default())
                .await
                .unwrap();
            actual.insert(
                normalized_file(&file),
                json!(String::from_utf8(bytes).unwrap()),
            );
        }
        assert_eq!(Value::Object(actual), expected["files"]);
    }
}

#[test]
fn removing_writer_directory_keeps_a_new_generation() {
    let scratch = tempfile::tempdir_in("/tmp").unwrap();
    let id = "a0000000-0000-4000-8000-000000000001";
    let root = scratch.path().canonicalize().unwrap();
    let writer = root.join(ROOT).join("writers").join(id);
    std::fs::create_dir_all(&writer).unwrap();
    let generation = writer.join("2.json");
    std::fs::write(&generation, b"new generation").unwrap();
    remove_empty_writer(&root, id).unwrap();
    assert!(generation.is_file());
    std::fs::remove_file(generation).unwrap();
    remove_empty_writer(&root, id).unwrap();
    assert!(!writer.exists());
}

#[tokio::test]
async fn savings_reporters_share_one_writer_and_keep_distinct_producers() {
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    let scratch = tempfile::tempdir_in("/tmp").unwrap();
    let root = scratch.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("storage")).unwrap();

    let runtime = HostAgentRuntime::new(
        &root,
        HostAgentRuntimeOptions::new(root.join("session"), root.join("storage")),
    )
    .unwrap();
    let writer = Arc::new(DynamicThinkingReporter::new(
        Arc::new(runtime),
        "root".into(),
        Arc::new(felan_models::ModelRegistry::load(root.clone())),
        None,
    ));
    let measurement = || {
        let outcome = || SavingsOutcome {
            cost_usd: Some(0.10),
            model: None,
            tokens: None,
        };
        SavingsMeasurement {
            category: SavingsCategory::OutputOptimization,
            operation: None,
            baseline: outcome(),
            actual: outcome(),
            kind: ComparisonKind::EstimatedBaseline,
            method: "fixture".into(),
            calls: None,
            tool: None,
            techniques: None,
        }
    };
    writer.report(measurement()).await.unwrap();
    writer
        .for_extension("@felan-ai/ext-subagents")
        .report(measurement())
        .await
        .unwrap();
    let storage = create_local_runtime_storage(root.join("storage"));
    let indexed = index_files(&list(&storage, &CancellationToken::new()).await.unwrap());
    assert_eq!(indexed.writers.len(), 1);
    let generations = indexed.writers.values().next().unwrap();
    assert_eq!(generations.len(), 2);
    let report = read_report(&storage, &CancellationToken::new(), None, |_| true)
        .await
        .unwrap();
    assert_eq!(
        report
            .buckets
            .iter()
            .map(|b| b["producerId"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "@felan-ai/agent-core/dynamic-thinking",
            "@felan-ai/ext-subagents"
        ]
    );
}

#[tokio::test]
async fn savings_cache_shares_reads_independently_cancels_waiters_and_expires() {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    static ELAPSED: AtomicU64 = AtomicU64::new(0);
    let cache = UsageCache::new(|| *START + Duration::from_secs(ELAPSED.load(Ordering::Relaxed)));
    let reference = recorded();
    let (_scratch, storage) = store(&reference["files"]);
    let storage = Arc::new(CountedStorage::new(storage, Some(Semaphore::new(0))));
    let range = || {
        let day = reference["day"].as_str().unwrap().to_owned();
        (day.clone(), day)
    };
    let first = CancellationToken::new();
    let second = CancellationToken::new();
    let mut cancelling = std::pin::pin!(cache.query(storage.clone(), range(), &first));
    let mut surviving = std::pin::pin!(cache.query(storage.clone(), range(), &second));
    assert!(futures::poll!(&mut cancelling).is_pending());
    assert!(futures::poll!(&mut surviving).is_pending());
    storage.started.acquire().await.unwrap().forget();
    assert_eq!(storage.listings(), 1);
    first.cancel();
    assert_eq!(
        cancelling.await.unwrap_err().message,
        "Operation cancelled."
    );
    storage.gate.as_ref().unwrap().add_permits(1);
    assert_usage(surviving.await.unwrap(), &reference);
    assert_eq!(storage.listings(), 1);
    assert_eq!(json!(*storage.reads.lock().unwrap()), reference["reads"]);

    ELAPSED.store(29, Ordering::Relaxed);
    assert_usage(
        cache
            .query(storage.clone(), range(), &second)
            .await
            .unwrap(),
        &reference,
    );
    assert!(cache.query(storage.clone(), range(), &first).await.is_err());
    assert_eq!(storage.listings(), 1);
    ELAPSED.store(30, Ordering::Relaxed);
    storage.gate.as_ref().unwrap().add_permits(1);
    assert_usage(
        cache
            .query(storage.clone(), range(), &second)
            .await
            .unwrap(),
        &reference,
    );
    assert_eq!(storage.listings(), 2);
    assert_eq!(
        storage.reads.lock().unwrap().len(),
        2 * reference["reads"].as_array().unwrap().len()
    );

    let other_day = "2026-03-01".to_owned();
    storage.gate.as_ref().unwrap().add_permits(1);
    cache
        .query(storage.clone(), (other_day.clone(), other_day), &second)
        .await
        .unwrap();
    assert_eq!(storage.listings(), 3);
    let (_other_scratch, other) = store(&reference["files"]);
    let other = Arc::new(CountedStorage::new(other, None));
    cache.query(other.clone(), range(), &second).await.unwrap();
    assert_eq!(other.listings(), 1);
}
