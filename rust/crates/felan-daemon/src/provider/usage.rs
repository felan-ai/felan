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
    let report = report(runtime, signal, |bucket| {
        let day = bucket["day"].as_str().unwrap_or_default();
        first.as_str() <= day && day <= last.as_str()
    })
    .await?;
    let (baseline, actual, has_unpriced) = report.totals();
    Ok(json!({"savedCostUsd":baseline-actual,"hasUnpricedMeasurements":has_unpriced}))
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
    let st = runtime.storage(StorageScope::Agent);
    let root = Path::new("savings/v1");
    let mut diagnostics = Vec::new();
    let files = match st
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
    {
        Ok(files) => files,
        Err(felan_runtime::Error::System { code, .. }) if code == "ENOENT" => Vec::new(),
        Err(error) => {
            diagnostics.push(format!("Unable to read savings storage: {error}"));
            Vec::new()
        }
    };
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
    let mut buckets = IndexMap::new();
    for (writer_id, files) in &mut writers {
        files.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        let mut invalid = false;
        let mut got_writer = false;
        for (_, file) in files {
            if signal.is_cancelled() {
                return Err(fail("Operation cancelled."));
            }
            let snapshot = st
                .read_file(
                    file,
                    &FileReadOptions {
                        max_bytes: Some(2 * 1024 * 1024),
                    },
                )
                .await
                .ok()
                .and_then(|bytes| felan_json::parse(&String::from_utf8_lossy(&bytes)).ok())
                .filter(valid);
            let Some(mut snapshot) = snapshot else {
                invalid = true;
                continue;
            };
            got_writer = snapshot["writerId"] == *writer_id;
            if invalid {
                diagnostics
                    .push("Latest savings snapshot was invalid; used a fallback generation".into());
            }
            if let Value::Array(values) = snapshot["buckets"].take() {
                for bucket in values.into_iter().filter(&select) {
                    match buckets.entry(key(&bucket)) {
                        indexmap::map::Entry::Occupied(mut entry) => {
                            merge(entry.get_mut(), &bucket)
                        }
                        indexmap::map::Entry::Vacant(entry) => {
                            entry.insert(bucket);
                        }
                    }
                }
            }
            break;
        }
        if invalid && !got_writer {
            diagnostics.push("All savings snapshot generations were invalid".into());
        }
    }
    if files.len() > 10000 {
        diagnostics.push(
            "Savings storage holds more than 10000 snapshot files; totals may be incomplete".into(),
        );
    }
    Ok(Report {
        buckets: buckets.into_values().collect(),
        diagnostics,
    })
}
