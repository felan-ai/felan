use super::*;
use felan_runtime::{FileReadOptions, ListFilesOptions, StorageScope};
use regex::Regex;
use std::sync::LazyLock;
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
fn valid(v: &Value) -> bool {
    static WRITER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-f0-9-]{36}$").unwrap());
    static PRODUCER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9@][A-Za-z0-9@._/-]{0,127}$").unwrap());
    v["version"] == 1
        && v["writerId"].as_str().is_some_and(|s| WRITER.is_match(s))
        && v["sequence"]
            .as_u64()
            .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n))
        && v["updatedAt"].is_string()
        && v["buckets"].as_array().is_some_and(|a| {
            a.len() <= 2000
                && a.iter().all(|b| {
                    slug(&b["day"], 10)
                        && slug(&b["sessionId"], 128)
                        && slug(&b["projectKey"], 128)
                        && b["producerId"]
                            .as_str()
                            .is_some_and(|s| PRODUCER.is_match(s))
                        && matches!(
                            b["category"].as_str(),
                            Some(
                                "output-optimization"
                                    | "model-routing"
                                    | "context-management"
                                    | "other"
                            )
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
                })
        })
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
    let st = runtime.storage(StorageScope::Agent);
    let root = Path::new("savings/v1");
    let files = st
        .list_files(
            root,
            &ListFilesOptions {
                recursive: true,
                pattern: Some("**/*.json".into()),
                limit: Some(10001),
                signal: Some(signal.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap_or_default();
    static WRITER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:savings/v1/)?writers/([a-f0-9-]{36})/([0-9]+)\.json$").unwrap()
    });
    let mut writers: IndexMap<String, Vec<(f64, PathBuf)>> = IndexMap::new();
    for file in files.iter().take(10000) {
        let Some(m) = file.to_str().and_then(|s| WRITER.captures(s)) else {
            continue;
        };
        writers.entry(m[1].into()).or_default().push((
            m[2].parse().unwrap_or(f64::INFINITY),
            if file.starts_with(root) {
                file.clone()
            } else {
                root.join(file)
            },
        ));
    }
    let mut totals: IndexMap<String, [Option<f64>; 2]> = IndexMap::new();
    for files in writers.values_mut() {
        files.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        for (_, file) in files {
            if signal.is_cancelled() {
                return Err(fail("Operation cancelled."));
            }
            let Ok(bytes) = st
                .read_file(
                    file,
                    &FileReadOptions {
                        max_bytes: Some(2 * 1024 * 1024),
                    },
                )
                .await
            else {
                continue;
            };
            let Some(v) = std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| felan_json::parse(s).ok())
                .filter(valid)
            else {
                continue;
            };
            for b in v["buckets"].as_array().unwrap() {
                let day = b["day"].as_str().unwrap();
                if day < first.as_str() || day > last.as_str() {
                    continue;
                }
                let mut key = vec![];
                for k in [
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
                    key.push(&b[k]);
                }
                for side in ["baseline", "actual"] {
                    for k in ["model", "priceSource", "priceFingerprint"] {
                        key.push(&b[side][k]);
                    }
                }
                let pair = totals
                    .entry(felan_json::to_string(&json!(key)))
                    .or_insert([Some(0.), Some(0.)]);
                for (i, side) in ["baseline", "actual"].iter().enumerate() {
                    pair[i] = pair[i]
                        .zip(b[*side]["costUsd"].as_f64())
                        .map(|(a, b)| a + b);
                }
            }
            break;
        }
    }
    let baseline: f64 = totals.values().filter_map(|t| t[0]).sum();
    let actual: f64 = totals.values().filter_map(|t| t[1]).sum();
    Ok(
        json!({"savedCostUsd":baseline-actual,"hasUnpricedMeasurements":totals.values().flatten().any(Option::is_none)}),
    )
}
