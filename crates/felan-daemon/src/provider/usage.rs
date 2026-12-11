use super::*;
use felan_runtime::{AgentRuntimeStorage, FileReadOptions, ListFilesOptions, StorageScope};
use regex::Regex;
use std::sync::LazyLock;
#[cfg(unix)]
use std::{collections::HashMap, sync::Mutex, time::Duration};
use time::OffsetDateTime;
#[cfg(unix)]
use tokio::{
    sync::{RwLock, watch},
    time::Instant,
};

const ROOT: &str = "savings/v1";
const MAX_FILES: usize = 10_000;
const MAX_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 4 * 1024 * 1024;
#[cfg(unix)]
const CACHE_TTL: Duration = Duration::from_secs(30);
#[cfg(unix)]
const DAY: Duration = Duration::from_secs(86_400);
#[cfg(unix)]
const ARCHIVE_AFTER: time::Duration = time::Duration::days(7);

type Range = (String, String);
type DayRange<'a> = (&'a str, &'a str);

#[cfg(unix)]
static CACHE: LazyLock<UsageCache> = LazyLock::new(|| UsageCache::new(Instant::now));

fn cancelled(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        return Err(fail("Operation cancelled."));
    }
    Ok(())
}

fn includes(range: DayRange<'_>, bucket: &Value) -> bool {
    let day = bucket["day"].as_str().unwrap_or_default();
    range.0 <= day && day <= range.1
}
fn slug(v: &Value, max: usize) -> bool {
    v.as_str().is_some_and(|s| {
        !s.is_empty()
            && s.len() <= max
            && (s.as_bytes()[0].is_ascii_lowercase() || s.as_bytes()[0].is_ascii_digit())
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._/-".contains(&c))
    })
}
fn outcome(v: &Value) -> bool {
    (v.get("costUsd").is_some() || v.get("tokens").is_some())
        && v.get("costUsd")
            .is_none_or(|n| n.as_f64().is_some_and(|n| n >= 0.))
        && v.get("model")
            .is_none_or(|m| m.is_null() || slug(&m["provider"], 64) && slug(&m["id"], 128))
        && v.get("tokens").and_then(Value::as_object).is_none_or(|t| {
            t.values().all(|n| {
                n.as_f64()
                    .is_some_and(|n| n.fract() == 0. && (0.0..=9_007_199_254_740_991.).contains(&n))
            })
        })
}
fn valid(v: &Value, archived: bool) -> bool {
    static WRITER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-f0-9-]{36}$").unwrap());
    (archived || v["version"] == 1)
        && v["writerId"].as_str().is_some_and(|s| WRITER.is_match(s))
        && v["sequence"]
            .as_u64()
            .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n))
        && v["updatedAt"].is_string()
        && v["buckets"]
            .as_array()
            .is_some_and(|a| a.len() <= 2000 && a.iter().all(valid_bucket))
}
fn valid_bucket(b: &Value) -> bool {
    static PRODUCER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9@][A-Za-z0-9@._/-]{0,127}$").unwrap());
    slug(&b["day"], 10)
        && slug(&b["sessionId"], 128)
        && slug(&b["projectKey"], 128)
        && b["producerId"]
            .as_str()
            .is_some_and(|s| PRODUCER.is_match(s))
        && matches!(
            b["category"].as_str(),
            Some("output-optimization" | "model-routing" | "context-management" | "other")
        )
        && matches!(
            b["basis"]["kind"].as_str(),
            Some("observed-comparison" | "estimated-baseline")
        )
        && slug(&b["basis"]["method"], 128)
        && b.get("operation").is_none_or(|v| slug(v, 64))
        && b.get("tool").is_none_or(|v| slug(v, 64))
        && b.get("techniques").is_none_or(|v| {
            v.as_array()
                .is_some_and(|a| a.len() <= 16 && a.iter().all(|s| slug(s, 64)))
        })
        && b.get("calls")
            .is_none_or(|v| v.as_u64().is_some_and(|n| (1..=10000).contains(&n)))
        && outcome(&b["baseline"])
        && outcome(&b["actual"])
}

pub(super) async fn query(
    runtime: &dyn AgentRuntime,
    p: &Value,
    signal: CancellationToken,
) -> Result<Value> {
    let bad = || fail("Invalid savings date range.");
    let date = |v: &Value| {
        let ms = v.as_i64().ok_or_else(bad)?;
        Ok::<_, Error>((
            ms,
            time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
                .map_err(|_| bad())?
                .date()
                .to_string(),
        ))
    };
    let (from, first) = date(&p["from"])?;
    let (to, last) = date(&p["to"])?;
    if from > to {
        return Err(bad());
    }
    let storage = runtime.storage(StorageScope::Agent);
    #[cfg(unix)]
    if runtime.kind() == felan_runtime::RuntimeKind::Host {
        // A shared scan can outlive its first caller. The native provider owns storage at this root.
        let storage = Arc::new(felan_runtime::create_local_runtime_storage(storage.root()));
        let totals = CACHE.query(storage.clone(), (first, last), &signal).await?;
        CACHE.compact(storage, signal, runtime.logger());
        return Ok(totals.json());
    }
    let range = (first.as_str(), last.as_str());
    let report = read_report(storage, &signal, Some(range), |bucket| {
        includes(range, bucket)
    })
    .await?;
    Ok(Totals::from_report(&report).json())
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Totals {
    saved: f64,
    unpriced: bool,
}

impl Totals {
    fn from_report(report: &Report) -> Self {
        let (baseline, actual, unpriced) = report.totals();
        Self {
            saved: baseline - actual,
            unpriced,
        }
    }

    fn json(self) -> Value {
        json!({"savedCostUsd":self.saved,"hasUnpricedMeasurements":self.unpriced})
    }
}

#[cfg(unix)]
struct UsageCache {
    roots: Mutex<HashMap<PathBuf, Arc<RootCache>>>,
    now: fn() -> Instant,
}

#[cfg(unix)]
#[derive(Default)]
struct RootCache {
    state: Mutex<RootState>,
    storage_access: RwLock<()>,
}

#[cfg(unix)]
#[derive(Default)]
struct RootState {
    ready: HashMap<Range, (Instant, Totals)>,
    scans: HashMap<Range, Scan>,
    compacting: bool,
    compacted_at: Option<Instant>,
}

#[cfg(unix)]
struct Scan {
    abort: CancellationToken,
    result: watch::Receiver<Option<Result<Totals>>>,
    waiters: usize,
}

#[cfg(unix)]
struct Waiter<'a> {
    root: &'a RootCache,
    range: &'a Range,
    result: watch::Receiver<Option<Result<Totals>>>,
}

#[cfg(unix)]
impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        let mut state = self.root.state.lock().unwrap();
        if let Some(scan) = state.scans.get_mut(self.range)
            && scan.result.same_channel(&self.result)
        {
            scan.waiters -= 1;
            if scan.waiters == 0 {
                scan.abort.cancel();
                state.scans.remove(self.range);
            }
        }
    }
}

#[cfg(unix)]
impl UsageCache {
    fn new(now: fn() -> Instant) -> Self {
        Self {
            roots: Mutex::default(),
            now,
        }
    }

    fn root(&self, storage: &dyn AgentRuntimeStorage) -> Arc<RootCache> {
        self.roots
            .lock()
            .unwrap()
            .entry(storage.root().into())
            .or_default()
            .clone()
    }

    async fn query(
        &self,
        storage: Arc<dyn AgentRuntimeStorage>,
        range: Range,
        signal: &CancellationToken,
    ) -> Result<Totals> {
        cancelled(signal)?;
        let root = self.root(storage.as_ref());
        let now = self.now;
        let mut waiter = {
            let mut state = root.state.lock().unwrap();
            if let Some((at, totals)) = state.ready.get(&range)
                && now() - *at < CACHE_TTL
            {
                cancelled(signal)?;
                return Ok(*totals);
            }
            let scan = state.scans.entry(range.clone()).or_insert_with(|| {
                let (send, result) = watch::channel(None);
                let abort = CancellationToken::new();
                tokio::spawn(scan_usage(
                    root.clone(),
                    storage,
                    range.clone(),
                    now,
                    abort.clone(),
                    send,
                ));
                Scan {
                    abort,
                    result,
                    waiters: 0,
                }
            });
            scan.waiters += 1;
            Waiter {
                root: &root,
                range: &range,
                result: scan.result.clone(),
            }
        };
        tokio::select! {
            biased;
            _ = signal.cancelled() => Err(fail("Operation cancelled.")),
            result = waiter.result.wait_for(Option::is_some) => {
                cancelled(signal)?;
                result.ok().and_then(|result| result.clone()).unwrap_or_else(|| Err(fail("Operation cancelled.")))
            }
        }
    }

    fn compact(
        &self,
        storage: Arc<dyn AgentRuntimeStorage>,
        signal: CancellationToken,
        logger: &dyn felan_runtime::Logger,
    ) {
        let root = self.root(storage.as_ref());
        let now = (self.now)();
        {
            let mut state = root.state.lock().unwrap();
            if signal.is_cancelled()
                || state.compacting
                || state.compacted_at.is_some_and(|at| now - at < DAY)
            {
                return;
            }
            state.compacting = true;
            state.compacted_at = Some(now);
        }
        let logger = logger.child(Default::default());
        tokio::spawn(async move {
            let _guard = root.storage_access.write().await;
            let result =
                compact_storage(storage.as_ref(), OffsetDateTime::now_utc(), &signal).await;
            {
                let mut state = root.state.lock().unwrap();
                state.compacting = false;
                if signal.is_cancelled() {
                    state.compacted_at = None;
                }
                if !matches!(result, Ok(false)) {
                    state.ready.clear();
                }
            }
            if let Err(error) = result
                && !signal.is_cancelled()
            {
                let fields = [
                    ("component".into(), json!("savings")),
                    ("error".into(), json!(error.message)),
                ]
                .into_iter()
                .collect();
                logger.warn(fields, Some("Savings compaction failed."));
            }
        });
    }
}

#[cfg(unix)]
async fn scan_usage(
    root: Arc<RootCache>,
    storage: Arc<dyn AgentRuntimeStorage>,
    range: Range,
    now: fn() -> Instant,
    abort: CancellationToken,
    send: watch::Sender<Option<Result<Totals>>>,
) {
    let _guard = tokio::select! {
        biased;
        _ = abort.cancelled() => return,
        guard = root.storage_access.read() => guard,
    };
    let bounds = (range.0.as_str(), range.1.as_str());
    let result = tokio::select! {
        biased;
        _ = abort.cancelled() => return,
        result = read_report(storage.as_ref(), &abort, Some(bounds), |bucket| includes(bounds, bucket)) => result,
    }.map(|report| Totals::from_report(&report));
    let mut state = root.state.lock().unwrap();
    if !abort.is_cancelled() {
        state.scans.remove(&range);
        if let Ok(totals) = result {
            let now = now();
            state.ready.retain(|_, (at, _)| now - *at < CACHE_TTL);
            state.ready.insert(range, (now, totals));
        }
        let _ = send.send(Some(result));
    }
}

pub(crate) struct Report {
    pub buckets: Vec<Value>,
    pub diagnostics: Vec<String>,
}
impl Report {
    pub(crate) fn totals(&self) -> (f64, f64, bool) {
        let mut baseline = 0.;
        let mut actual = 0.;
        let mut unpriced = false;
        for b in &self.buckets {
            for (side, total) in [("baseline", &mut baseline), ("actual", &mut actual)] {
                if let Some(cost) = b[side]["costUsd"].as_f64() {
                    *total += cost;
                } else {
                    unpriced = true;
                }
            }
        }
        (baseline, actual, unpriced)
    }
}

fn key(bucket: &Value) -> String {
    let mut fields = Vec::with_capacity(15);
    for name in [
        "day",
        "sessionId",
        "projectKey",
        "producerId",
        "category",
        "operation",
        "basis",
        "tool",
        "techniques",
    ] {
        fields.push(&bucket[name]);
    }
    for side in ["baseline", "actual"] {
        for name in ["model", "priceSource", "priceFingerprint"] {
            fields.push(&bucket[side][name]);
        }
    }
    felan_json::to_string(&json!(fields))
}

fn merge(left: &mut Value, right: &Value) {
    left["calls"] = json!(
        left["calls"].as_u64().unwrap_or_default() + right["calls"].as_u64().unwrap_or_default()
    );
    for side in ["baseline", "actual"] {
        if let Some(outcome) = left[side].as_object_mut() {
            if let Some(total) = outcome
                .get("costUsd")
                .and_then(Value::as_f64)
                .zip(right[side]["costUsd"].as_f64())
                .map(|(a, b)| a + b)
            {
                outcome.insert("costUsd".into(), json!(total));
            } else {
                outcome.shift_remove("costUsd");
            }
            match (
                outcome.get_mut("tokens").and_then(Value::as_object_mut),
                right[side]["tokens"].as_object(),
            ) {
                (Some(left), Some(right)) => {
                    for (token, value) in left {
                        *value = value
                            .as_u64()
                            .zip(right.get(token).and_then(Value::as_u64))
                            .map_or(Value::Null, |(a, b)| json!(a.saturating_add(b)));
                    }
                }
                _ => {
                    outcome.shift_remove("tokens");
                }
            }
        }
    }
}

pub(crate) async fn report(
    runtime: &dyn AgentRuntime,
    signal: CancellationToken,
    select: impl Fn(&Value) -> bool,
) -> Result<Report> {
    let storage = runtime.storage(StorageScope::Agent);
    #[cfg(unix)]
    let root = CACHE.root(storage);
    #[cfg(unix)]
    let _guard = tokio::select! {
        biased;
        _ = signal.cancelled() => return Err(fail("Operation cancelled.")),
        guard = root.storage_access.read() => guard,
    };
    read_report(storage, &signal, None, select).await
}

async fn list(
    storage: &dyn AgentRuntimeStorage,
    signal: &CancellationToken,
) -> felan_runtime::Result<Vec<PathBuf>> {
    let result = storage
        .list_files(
            Path::new(ROOT),
            &ListFilesOptions {
                recursive: true,
                pattern: Some("**/*.json".into()),
                limit: Some(MAX_FILES + 1),
                signal: Some(signal.clone()),
                ..Default::default()
            },
        )
        .await;
    match result {
        Err(felan_runtime::Error::System { code, .. }) if code == "ENOENT" => Ok(Vec::new()),
        result => result,
    }
}

#[derive(Default)]
struct StoreFiles {
    writers: IndexMap<String, Vec<(f64, PathBuf)>>,
    archives: Vec<(PathBuf, Range)>,
}

fn index_files(files: &[PathBuf]) -> StoreFiles {
    static WRITER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:savings/v1/)?writers/([a-f0-9-]{36})/([0-9]+)\.json$").unwrap()
    });
    static ARCHIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:savings/v1/)?archive/([0-9]{4}-[0-9]{2}-[0-9]{2})_([0-9]{4}-[0-9]{2}-[0-9]{2})_[a-f0-9-]{36}\.json$").unwrap()
    });
    let mut index = StoreFiles::default();
    for file in files
        .iter()
        .take(MAX_FILES)
        .filter_map(|path| path.to_str())
    {
        let relative = file.replace('\\', "/");
        let path =
            || Path::new(ROOT).join(relative.strip_prefix("savings/v1/").unwrap_or(&relative));
        if let Some(m) = WRITER.captures(&relative) {
            index
                .writers
                .entry(m[1].into())
                .or_default()
                .push((m[2].parse().unwrap_or(f64::INFINITY), path()));
        } else if let Some(m) = ARCHIVE.captures(&relative)
            && m[1] <= m[2]
        {
            index.archives.push((path(), (m[1].into(), m[2].into())));
        }
    }
    for generations in index.writers.values_mut() {
        generations.sort_by(|(a, _), (b, _)| b.total_cmp(a));
    }
    index
}

async fn read_json(
    storage: &dyn AgentRuntimeStorage,
    path: &Path,
    max_bytes: usize,
) -> Option<Value> {
    let bytes = storage
        .read_file(
            path,
            &FileReadOptions {
                max_bytes: Some(max_bytes),
            },
        )
        .await
        .ok()?;
    felan_json::parse(&String::from_utf8_lossy(&bytes)).ok()
}

fn offer(newest: &mut IndexMap<String, Value>, snapshot: Value) {
    let writer = snapshot["writerId"].as_str().unwrap_or_default();
    if newest
        .get(writer)
        .is_none_or(|current| snapshot["sequence"].as_u64() > current["sequence"].as_u64())
    {
        newest.insert(writer.into(), snapshot);
    }
}

async fn read_report(
    storage: &dyn AgentRuntimeStorage,
    signal: &CancellationToken,
    range: Option<DayRange<'_>>,
    select: impl Fn(&Value) -> bool,
) -> Result<Report> {
    let mut diagnostics = Vec::new();
    let files = match list(storage, signal).await {
        Ok(files) => files,
        Err(error) => {
            cancelled(signal)?;
            diagnostics.push(format!("Unable to read savings storage: {error}"));
            Vec::new()
        }
    };
    let index = index_files(&files);
    let mut newest = IndexMap::new();
    for generations in index.writers.into_values() {
        let mut invalid = false;
        let mut found = false;
        for (_, path) in generations {
            cancelled(signal)?;
            let Some(snapshot) = read_json(storage, &path, MAX_SNAPSHOT_BYTES)
                .await
                .filter(|v| valid(v, false))
            else {
                invalid = true;
                continue;
            };
            offer(&mut newest, snapshot);
            found = true;
            break;
        }
        if invalid {
            diagnostics.push(
                if found {
                    "Latest savings snapshot was invalid; used a fallback generation"
                } else {
                    "All savings snapshot generations were invalid"
                }
                .into(),
            );
        }
    }
    for (path, (min, max)) in index.archives {
        if range.is_some_and(|(first, last)| max.as_str() < first || min.as_str() > last) {
            continue;
        }
        cancelled(signal)?;
        let name = path.strip_prefix(ROOT).unwrap_or(&path).display();
        let Some(writers) =
            read_json(storage, &path, MAX_ARCHIVE_BYTES)
                .await
                .and_then(|mut archive| {
                    if archive["version"] == 1
                        && archive["kind"] == "archive"
                        && archive["createdAt"].is_string()
                    {
                        archive["writers"].take().as_array_mut().map(std::mem::take)
                    } else {
                        None
                    }
                })
        else {
            diagnostics.push(format!(
                "Savings archive {name} was invalid and was skipped"
            ));
            continue;
        };
        let mut skipped = 0;
        for snapshot in writers {
            if valid(&snapshot, true)
                && snapshot["buckets"].as_array().is_some_and(|buckets| {
                    buckets.iter().all(|bucket| includes((&min, &max), bucket))
                })
            {
                offer(&mut newest, snapshot);
            } else {
                skipped += 1;
            }
        }
        if skipped > 0 {
            let noun = if skipped == 1 { "entry" } else { "entries" };
            diagnostics.push(format!(
                "Savings archive {name} had {skipped} invalid writer {noun}, skipped"
            ));
        }
    }
    cancelled(signal)?;
    if files.len() > MAX_FILES {
        diagnostics.push(format!(
            "Savings storage holds more than {MAX_FILES} snapshot files; totals may be incomplete"
        ));
    }
    let mut buckets = IndexMap::new();
    for mut snapshot in newest.into_values() {
        if let Value::Array(values) = snapshot["buckets"].take() {
            for bucket in values.into_iter().filter(&select) {
                match buckets.entry(key(&bucket)) {
                    indexmap::map::Entry::Occupied(mut entry) => merge(entry.get_mut(), &bucket),
                    indexmap::map::Entry::Vacant(entry) => {
                        entry.insert(bucket);
                    }
                }
            }
        }
    }
    Ok(Report {
        buckets: buckets.into_values().collect(),
        diagnostics,
    })
}

#[cfg(unix)]
async fn compact_storage(
    storage: &dyn AgentRuntimeStorage,
    now: OffsetDateTime,
    signal: &CancellationToken,
) -> Result<bool> {
    use time::format_description::well_known::Rfc3339;
    static DAY_PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$").unwrap());
    cancelled(signal)?;
    let files = list(storage, signal)
        .await
        .map_err(|e| fail(e.to_string()))?;
    let cutoff = now - ARCHIVE_AFTER;
    let mut remove = Vec::new();
    let mut entries = Vec::new();
    for (writer_id, generations) in index_files(&files).writers {
        cancelled(signal)?;
        // A bad newest generation does not establish that the writer is inactive.
        let Some(mut snapshot) = read_json(storage, &generations[0].1, MAX_SNAPSHOT_BYTES)
            .await
            .filter(|v| valid(v, false))
        else {
            continue;
        };
        if snapshot["writerId"] != writer_id
            || snapshot["updatedAt"]
                .as_str()
                .and_then(|date| OffsetDateTime::parse(date, &Rfc3339).ok())
                .is_none_or(|date| date >= cutoff)
        {
            continue;
        }
        let buckets = snapshot["buckets"].take();
        let mut days = buckets
            .as_array()
            .into_iter()
            .flatten()
            .map(|b| b["day"].as_str().unwrap_or_default());
        if !days.clone().all(|d| DAY_PATTERN.is_match(d)) {
            continue;
        }
        if let Some(first) = days.next() {
            let (min, max) = days.fold((first, first), |(min, max), day| {
                (min.min(day), max.max(day))
            });
            let bounds = (min.to_owned(), max.to_owned());
            let entry = felan_json::to_string(
                &json!({"writerId":writer_id,"sequence":snapshot["sequence"],
                "updatedAt":snapshot["updatedAt"],"buckets":buckets}),
            );
            entries.push((bounds, entry));
        }
        remove.push((writer_id, generations));
    }
    let changed = !remove.is_empty();
    if !entries.is_empty() {
        entries.sort_by(|(a, _), (b, _)| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        write_archives(storage, now, entries, signal).await?;
    }
    for (writer, generations) in remove {
        for (_, path) in generations {
            cancelled(signal)?;
            match storage.remove(&path, false).await {
                Ok(()) => {}
                Err(felan_runtime::Error::System { code, .. }) if code == "ENOENT" => {}
                Err(error) => return Err(fail(error.to_string())),
            }
        }
        cancelled(signal)?;
        let root = storage.root().to_path_buf();
        tokio::task::spawn_blocking(move || remove_empty_writer(&root, &writer))
            .await
            .map_err(|error| fail(error.to_string()))??;
    }
    Ok(changed)
}

#[cfg(unix)]
fn remove_empty_writer(root: &Path, writer: &str) -> Result<()> {
    use nix::{
        errno::Errno,
        fcntl::{OFlag, open, openat},
        sys::stat::Mode,
        unistd::{UnlinkatFlags, unlinkat},
    };
    // Scoped storage has no rmdir. Pin the native directories without following links.
    let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let attempt = || {
        use std::path::Component;
        if !root.is_absolute() {
            return Err(Errno::ENOTDIR);
        }
        let mut dir = open(Path::new("/"), flags, Mode::empty())?;
        for component in root.components().skip(1) {
            let Component::Normal(name) = component else {
                return Err(Errno::ENOTDIR);
            };
            dir = openat(&dir, name, flags, Mode::empty())?;
        }
        for component in ["savings", "v1", "writers"] {
            dir = openat(&dir, component, flags, Mode::empty())?;
        }
        unlinkat(&dir, writer, UnlinkatFlags::RemoveDir)
    };
    match attempt() {
        Ok(())
        | Err(Errno::ENOENT | Errno::ENOTEMPTY | Errno::EEXIST | Errno::ENOTDIR | Errno::ELOOP) => {
            Ok(())
        }
        Err(error) => Err(fail(error.to_string())),
    }
}

#[cfg(unix)]
async fn write_archives(
    storage: &dyn AgentRuntimeStorage,
    now: OffsetDateTime,
    entries: Vec<(Range, String)>,
    signal: &CancellationToken,
) -> Result<()> {
    let directory = Path::new(ROOT).join("archive");
    let header = felan_json::to_string(
        &json!({"version":1,"kind":"archive","createdAt":timestamp(now),"writers":[]}),
    );
    let head = header.strip_suffix("]}").unwrap();
    cancelled(signal)?;
    storage
        .mkdir(&directory, true)
        .await
        .map_err(|e| fail(e.to_string()))?;
    let mut entries = entries.into_iter().peekable();
    while let Some((mut bounds, entry)) = entries.next() {
        let mut archive = head.to_owned();
        archive.push_str(&entry);
        while entries
            .peek()
            .is_some_and(|(_, next)| archive.len() + 4 + next.len() <= MAX_ARCHIVE_BYTES)
        {
            let ((min, max), next) = entries.next().unwrap();
            bounds.0 = bounds.0.min(min);
            bounds.1 = bounds.1.max(max);
            archive.push(',');
            archive.push_str(&next);
        }
        archive.push_str("]}");
        let path = directory.join(format!(
            "{}_{}_{}.json",
            bounds.0,
            bounds.1,
            uuid::Uuid::new_v4()
        ));
        cancelled(signal)?;
        storage
            .write_file(&path, archive.as_bytes())
            .await
            .map_err(|e| fail(e.to_string()))?;
    }
    Ok(())
}

fn timestamp(now: OffsetDateTime) -> String {
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}Z",
        now.date(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

use felan_extension::{
    automation::{
        ComparisonKind, SavingsCategory, SavingsMeasurement, SavingsOutcome, SavingsReporter,
    },
    providers::ModelRuntime,
};

#[cfg(unix)]
pub(crate) fn bind_savings(
    registry: &crate::registry::Registry,
    root: &str,
    runtime: Arc<dyn AgentRuntime>,
    models: Arc<dyn ModelRuntime>,
) -> Arc<DynamicThinkingReporter> {
    use std::sync::Weak;
    type Writers = HashMap<(String, String), Weak<DynamicThinkingReporter>>;
    static WRITERS: LazyLock<Mutex<Writers>> = LazyLock::new(Mutex::default);

    if let Some(writer) = registry
        .entry(root)
        .ok()
        .and_then(|entry| entry.dynamic_savings.clone())
    {
        return writer;
    }
    let key = (
        registry.input.owner.identity().instance_id.clone(),
        root.to_owned(),
    );
    let mut writers = WRITERS.lock().unwrap();
    writers.retain(|_, writer| writer.strong_count() > 0);
    if let Some(writer) = writers.get(&key).and_then(Weak::upgrade) {
        return writer;
    }
    // A client can attach to a child before its root is resident.
    let project = registry
        .input
        .store
        .lock()
        .unwrap()
        .find_session_metadata(root)
        .ok()
        .flatten()
        .and_then(|row| row["cwd"].as_str().map(PathBuf::from));
    let writer = Arc::new(DynamicThinkingReporter::new(
        runtime,
        root.to_owned(),
        models,
        project.as_deref(),
    ));
    writers.insert(key, Arc::downgrade(&writer));
    writer
}

pub(crate) struct DynamicThinkingReporter {
    runtime: Arc<dyn AgentRuntime>,
    models: Arc<dyn ModelRuntime>,
    root_id: String,
    project_key: String,
    writer: tokio::sync::Mutex<Writer>,
}

#[derive(Default)]
struct Writer {
    id: Option<uuid::Uuid>,
    sequence: u64,
    buckets: IndexMap<String, Value>,
}

struct ExtensionReporter {
    writer: Arc<DynamicThinkingReporter>,
    producer: String,
}

impl DynamicThinkingReporter {
    fn new(
        runtime: Arc<dyn AgentRuntime>,
        root_id: String,
        models: Arc<dyn ModelRuntime>,
        project: Option<&Path>,
    ) -> Self {
        let project_key = hash(
            project
                .unwrap_or_else(|| runtime.cwd())
                .to_string_lossy()
                .as_bytes(),
        );
        Self {
            runtime,
            models,
            root_id,
            project_key,
            writer: Default::default(),
        }
    }

    pub(crate) fn for_extension(self: &Arc<Self>, producer: &str) -> Arc<dyn SavingsReporter> {
        Arc::new(ExtensionReporter {
            writer: self.clone(),
            producer: producer.into(),
        })
    }

    async fn record(&self, producer: &str, m: SavingsMeasurement) -> felan_extension::Result<()> {
        let invalid = || "Invalid savings measurement".to_owned();
        let category = match m.category {
            SavingsCategory::OutputOptimization => "output-optimization",
            SavingsCategory::ModelRouting => "model-routing",
            SavingsCategory::ContextManagement => "context-management",
            SavingsCategory::Other => "other",
        };
        let kind = match m.kind {
            ComparisonKind::ObservedComparison => "observed-comparison",
            ComparisonKind::EstimatedBaseline => "estimated-baseline",
        };
        let baseline = self.resolve_outcome(m.baseline).ok_or_else(invalid)?;
        let actual = self.resolve_outcome(m.actual).ok_or_else(invalid)?;
        let mut writer = self.writer.lock().await;
        let now = OffsetDateTime::now_utc();
        let mut bucket = json!({"day":now.date().to_string(),"sessionId":self.root_id,
            "projectKey":self.project_key,"producerId":producer,"category":category});
        if let Some(operation) = m.operation {
            bucket["operation"] = json!(operation);
        }
        bucket["basis"] = json!({"kind":kind,"method":m.method});
        if let Some(tool) = m.tool {
            bucket["tool"] = json!(tool);
        }
        if let Some(techniques) = m.techniques {
            bucket["techniques"] = json!(techniques);
        }
        bucket["calls"] = json!(m.calls.unwrap_or(1));
        bucket["baseline"] = baseline;
        bucket["actual"] = actual;
        if !valid_bucket(&bucket) {
            return Err(invalid());
        }
        let k = key(&bucket);
        if let Some(previous) = writer.buckets.get_mut(&k) {
            merge(previous, &bucket);
        } else {
            writer.buckets.insert(k, bucket);
            if writer.buckets.len() > 2000 {
                writer.buckets.shift_remove_index(0);
            }
        }
        if let Err(error) = self.persist(&mut writer, now).await {
            self.runtime.logger().warn(
                [("error".into(), json!(error.to_string()))]
                    .into_iter()
                    .collect(),
                Some("Savings snapshot write failed."),
            );
        }
        Ok(())
    }

    fn resolve_outcome(&self, value: SavingsOutcome) -> Option<Value> {
        let mut result = json!({});
        if let Some(cost) = value.cost_usd {
            if !cost.is_finite() || cost < 0.0 {
                return None;
            }
            result["costUsd"] = json!(cost);
        }
        if let Some(model) = &value.model {
            result["model"] = json!(model);
        }
        if let Some(t) = value.tokens {
            let read = t.cache_read.unwrap_or_default();
            let write = t.cache_write.unwrap_or_default();
            let long = t.cache_write_1h.unwrap_or_default();
            if ![t.input, t.output, read, write, long]
                .iter()
                .all(|n| n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(n))
            {
                return None;
            }
            result["tokens"] = json!({"input":t.input as u64,"output":t.output as u64,
                "cacheRead":read as u64,"cacheWrite":write as u64,"cacheWrite1h":long as u64});
            if value.cost_usd.is_none()
                && let Some(model) = value
                    .model
                    .and_then(|m| self.models.find(&m.provider, &m.id))
            {
                let c = &model.cost;
                let input = t.input + read + write;
                let (i, o, r, w) = c
                    .tiers
                    .iter()
                    .flatten()
                    .filter(|tier| {
                        input > tier.input_tokens_above && tier.input_tokens_above >= 0.0
                    })
                    .reduce(|first, next| {
                        if next.input_tokens_above > first.input_tokens_above {
                            next
                        } else {
                            first
                        }
                    })
                    .map_or((c.input, c.output, c.cache_read, c.cache_write), |tier| {
                        (tier.input, tier.output, tier.cache_read, tier.cache_write)
                    });
                let cost = i * t.input / 1e6
                    + o * t.output / 1e6
                    + r * read / 1e6
                    + (w * (write - long) + i * 2.0 * long) / 1e6;
                return Some(
                    json!({"costUsd":cost,"model":result["model"],"tokens":result["tokens"],
                    "priceSource":"model-catalog","priceFingerprint":hash(felan_json::to_string(&json!(c)).as_bytes())}),
                );
            }
        } else if value.cost_usd.is_none() {
            return None;
        }
        result["priceSource"] = json!(if value.cost_usd.is_some() {
            "producer-reported"
        } else {
            "unavailable"
        });
        Some(result)
    }

    async fn persist(&self, writer: &mut Writer, now: OffsetDateTime) -> Result<()> {
        let id = *writer.id.get_or_insert_with(uuid::Uuid::new_v4);
        writer.sequence += 1;
        let seq = writer.sequence;
        let bytes = felan_json::to_string(
            &json!({"version":1,"writerId":id.to_string(),"sequence":seq,"updatedAt":timestamp(now),
            "buckets":writer.buckets.values().collect::<Vec<_>>()}),
        );
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(fail("Savings snapshot exceeds size limit"));
        }
        let directory = Path::new(ROOT).join("writers").join(id.to_string());
        let storage = self.runtime.storage(StorageScope::Agent);
        storage
            .mkdir(&directory, true)
            .await
            .map_err(|e| fail(e.to_string()))?;
        storage
            .write_file(&directory.join(format!("{seq}.json")), bytes.as_bytes())
            .await
            .map_err(|e| fail(e.to_string()))?;
        if seq > 4 {
            let _ = storage
                .remove(&directory.join(format!("{}.json", seq - 4)), false)
                .await;
        }
        Ok(())
    }
}

fn hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

#[async_trait::async_trait]
impl SavingsReporter for DynamicThinkingReporter {
    async fn report(&self, measurement: SavingsMeasurement) -> felan_extension::Result<()> {
        self.record("@felan-ai/agent-core/dynamic-thinking", measurement)
            .await
    }
}

#[async_trait::async_trait]
impl SavingsReporter for ExtensionReporter {
    async fn report(&self, measurement: SavingsMeasurement) -> felan_extension::Result<()> {
        self.writer.record(&self.producer, measurement).await
    }
}

#[cfg(all(test, unix))]
mod tests;
