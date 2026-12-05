use super::{
    file_name, hex_digest, now_ms,
    path::{is_windows_runtime_path, join_runtime_path},
    quote_posix,
};
use felan_extension::automation::{
    ComparisonKind, SavingsCategory, SavingsMeasurement, SavingsOutcome, SavingsReporter,
    TokenUsage,
};
use felan_models::ModelReference;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, ExecOptions, FileReadOptions, ListFilesOptions, StorageScope,
};
use futures::future::join_all;
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path, sync::LazyLock};

const DIRECTORY: &str = "rtk-optimizer/gain";
const MAX_AGE_MS: u64 = 24 * 60 * 60 * 1_000;
const MAX_FILES: usize = 512;
const MAX_SEGMENTS: usize = 64;
const MAX_OUTPUT: usize = 64 * 1024;
const MAX_MANIFEST: usize = 1024;

static CAPTURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9]{13})-[0-9a-f-]{36}\.db(?:-(?:wal|shm|journal))?$")
        .expect("valid capture filename pattern")
});
static DATABASE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9a-f]{64})\.db(?:-(?:wal|shm|journal))?$")
        .expect("valid database filename pattern")
});
static MANIFEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9a-f]{64})\.json$").expect("valid manifest filename pattern")
});

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GainSegment {
    pub(super) key: String,
    pub(super) database_path: String,
    pub(super) manifest_path: String,
    pub(super) model: Option<ModelReference>,
}

impl GainSegment {
    fn new(root: &str, model: Option<ModelReference>) -> Self {
        let key = segment_key(model.as_ref());
        Self {
            database_path: join_runtime_path(root, &gain_path(&key, ".db")),
            manifest_path: gain_path(&key, ".json"),
            key,
            model,
        }
    }
}

pub(crate) async fn create_segment(
    runtime: &dyn AgentRuntime,
    model: Option<ModelReference>,
) -> Option<GainSegment> {
    create_segment_at(runtime, model, now_ms()).await
}

pub(super) async fn create_segment_at(
    runtime: &dyn AgentRuntime,
    model: Option<ModelReference>,
    now: u64,
) -> Option<GainSegment> {
    let storage = runtime.storage(StorageScope::Session);
    let root = storage.root().to_string_lossy();
    if is_windows_runtime_path(&root) || !valid_model(model.as_ref()) {
        return None;
    }
    let segment = GainSegment::new(&root, model);
    let manifest = match &segment.model {
        Some(model) => {
            json!({"version": 1, "updatedAt": now, "provider": model.provider, "model": model.id})
        }
        None => json!({"version": 1, "updatedAt": now}),
    };
    let bytes = felan_json::to_string(&manifest);
    if bytes.len() > MAX_MANIFEST {
        return None;
    }
    storage.mkdir(Path::new(DIRECTORY), true).await.ok()?;
    prune_captures(storage, now).await;
    storage
        .write_file(Path::new(&segment.manifest_path), bytes.as_bytes())
        .await
        .ok()?;
    Some(segment)
}

pub(crate) fn wrap_with_gain(command: &str, segment: &GainSegment) -> String {
    format!(
        "(RTK_DB_PATH={}; export RTK_DB_PATH; {command}\n\n)",
        quote_posix(&segment.database_path)
    )
}

pub(crate) async fn flush_segments(
    runtime: &dyn AgentRuntime,
    reporter: Option<&dyn SavingsReporter>,
    executable: &str,
) {
    let storage = runtime.storage(StorageScope::Session);
    let segments = discover_segments_at(storage, now_ms()).await;
    join_all(segments.into_iter().map(|segment| async move {
        let Some(totals) = read_segment(runtime, executable, &segment).await else {
            return;
        };
        if let Some(reporter) = reporter.filter(|_| totals.calls > 0) {
            let outcome = |input| SavingsOutcome {
                cost_usd: None,
                model: segment.model.clone(),
                tokens: Some(TokenUsage {
                    input: input as f64,
                    output: 0.0,
                    cache_read: None,
                    cache_write: None,
                    cache_write_1h: None,
                }),
            };
            if reporter
                .report(SavingsMeasurement {
                    category: SavingsCategory::OutputOptimization,
                    operation: Some("rtk-command-output".into()),
                    baseline: outcome(totals.input_tokens),
                    actual: outcome(totals.output_tokens),
                    kind: ComparisonKind::ObservedComparison,
                    method: "rtk-tracking-byte4-v1".into(),
                    calls: u32::try_from(totals.calls).ok(),
                    tool: None,
                    techniques: None,
                })
                .await
                .is_err()
            {
                return;
            }
        }
        discard_segment(storage, &segment).await;
    }))
    .await;
}

pub(super) async fn discover_segments_at(
    storage: &dyn AgentRuntimeStorage,
    now: u64,
) -> Vec<GainSegment> {
    let root = storage.root().to_string_lossy();
    if is_windows_runtime_path(&root) {
        return Vec::new();
    }
    let Ok(entries) = list(storage).await else {
        return Vec::new();
    };
    let names = entries
        .iter()
        .map(|path| file_name(path))
        .collect::<Vec<_>>();
    let mut retained = HashSet::new();
    let mut segments = Vec::new();
    for name in &names {
        let Some(key) = file_key(&MANIFEST, name) else {
            continue;
        };
        let manifest_path = join_runtime_path(DIRECTORY, name);
        let segment = async {
            let (updated_at, model) = read_manifest(storage, Path::new(&manifest_path)).await?;
            if !valid_model(model.as_ref()) || now.saturating_sub(updated_at) > MAX_AGE_MS {
                return None;
            }
            let segment = GainSegment::new(&root, model);
            (segment.key == key).then_some(segment)
        }
        .await;
        if let Some(segment) = segment.filter(|_| segments.len() < MAX_SEGMENTS) {
            retained.insert(key);
            segments.push(segment);
        } else {
            discard_key(storage, key).await;
            retained.remove(key);
        }
    }
    join_all(names.iter().filter_map(|name| {
        let key = file_key(&DATABASE, name)?;
        retained.insert(key).then(|| discard_key(storage, key))
    }))
    .await;
    segments
}

async fn prune_captures(storage: &dyn AgentRuntimeStorage, now: u64) {
    let Ok(entries) = list(storage).await else {
        return;
    };
    join_all(entries.iter().filter_map(|entry| {
        let name = file_name(entry);
        let timestamp = file_key(&CAPTURE, &name)?.parse::<u64>().ok()?;
        (now.saturating_sub(timestamp) > MAX_AGE_MS).then_some(async move {
            let _ = storage
                .remove(Path::new(&join_runtime_path(DIRECTORY, &name)), false)
                .await;
        })
    }))
    .await;

    let Ok(entries) = list(storage).await else {
        return;
    };
    join_all(entries.iter().map(|entry| async move {
        let name = file_name(entry);
        let Some(key) = file_key(&MANIFEST, &name) else {
            return;
        };
        let path = join_runtime_path(DIRECTORY, &name);
        if read_manifest(storage, Path::new(&path))
            .await
            .is_none_or(|(updated_at, _)| now.saturating_sub(updated_at) > MAX_AGE_MS)
        {
            discard_key(storage, key).await;
        }
    }))
    .await;
}

async fn list(storage: &dyn AgentRuntimeStorage) -> felan_runtime::Result<Vec<std::path::PathBuf>> {
    storage
        .list_files(
            Path::new(DIRECTORY),
            &ListFilesOptions {
                limit: Some(MAX_FILES),
                ..Default::default()
            },
        )
        .await
}

async fn read_manifest(
    storage: &dyn AgentRuntimeStorage,
    path: &Path,
) -> Option<(u64, Option<ModelReference>)> {
    let bytes = storage
        .read_file(
            path,
            &FileReadOptions {
                max_bytes: Some(MAX_MANIFEST),
            },
        )
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let parsed = felan_json::parse(text.strip_prefix('\u{feff}').unwrap_or(&text)).ok()?;
    if counter(&parsed["version"]) != Some(1) {
        return None;
    }
    let updated = counter(&parsed["updatedAt"])?;
    let model = match (parsed.get("provider"), parsed.get("model")) {
        (None, None) => None,
        (Some(provider), Some(model)) => Some(ModelReference {
            provider: provider.as_str()?.into(),
            id: model.as_str()?.into(),
        }),
        _ => return None,
    };
    Some((updated, model))
}

pub(super) async fn read_segment(
    runtime: &dyn AgentRuntime,
    executable: &str,
    segment: &GainSegment,
) -> Option<GainTotals> {
    let result = runtime
        .exec(
            "/usr/bin/env",
            &[
                format!("RTK_DB_PATH={}", segment.database_path),
                executable.into(),
                "gain".into(),
                "--format".into(),
                "json".into(),
            ],
            &ExecOptions {
                timeout: Some(5_000),
                max_output_bytes: Some(MAX_OUTPUT),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if result.killed || result.code != 0 || result.truncated == Some(true) {
        return None;
    }
    parse_summary(&result.stdout)
}

pub(super) async fn discard_segment(storage: &dyn AgentRuntimeStorage, segment: &GainSegment) {
    discard_key(storage, &segment.key).await;
}

async fn discard_key(storage: &dyn AgentRuntimeStorage, key: &str) {
    join_all(
        [".db", ".db-wal", ".db-shm", ".db-journal", ".json"]
            .into_iter()
            .map(|suffix| async move {
                let _ = storage
                    .remove(Path::new(&gain_path(key, suffix)), false)
                    .await;
            }),
    )
    .await;
}

pub(super) struct GainTotals {
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

pub(super) fn parse_summary(text: &str) -> Option<GainTotals> {
    let parsed = felan_json::parse(text).ok()?;
    let summary = &parsed["summary"];
    let calls = counter(&summary["total_commands"])?;
    let input_tokens = counter(&summary["total_input"])?;
    let output_tokens = counter(&summary["total_output"])?;
    let saved_tokens = counter(&summary["total_saved"])?;
    if saved_tokens != input_tokens.saturating_sub(output_tokens)
        || (calls == 0 && (input_tokens != 0 || output_tokens != 0))
    {
        return None;
    }
    Some(GainTotals {
        calls,
        input_tokens,
        output_tokens,
    })
}

fn counter(value: &Value) -> Option<u64> {
    let number = value.as_f64()?;
    ((0.0..=9_007_199_254_740_991.0).contains(&number) && number.fract() == 0.0)
        .then_some(number as u64)
}

fn file_key<'a>(pattern: &Regex, name: &'a str) -> Option<&'a str> {
    Some(pattern.captures(name)?.get(1)?.as_str())
}

fn gain_path(key: &str, suffix: &str) -> String {
    join_runtime_path(DIRECTORY, &format!("{key}{suffix}"))
}

fn segment_key(model: Option<&ModelReference>) -> String {
    if let Some(model) = model {
        let mut digest = Sha256::new();
        digest.update(&model.provider);
        digest.update([0]);
        digest.update(&model.id);
        hex_digest(&digest.finalize())
    } else {
        hex_digest(&Sha256::digest(b"unknown"))
    }
}

fn valid_model(model: Option<&ModelReference>) -> bool {
    model.is_none_or(|model| bounded_label(&model.provider, 64) && bounded_label(&model.id, 128))
}

fn bounded_label(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.encode_utf16().count() <= limit
        && !value.contains(['\0', '\r', '\n'])
}
