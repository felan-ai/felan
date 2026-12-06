use std::{collections::HashMap, path::Path};
#[cfg(unix)]
use std::{path::PathBuf, sync::LazyLock};

#[cfg(unix)]
use felan_runtime::{
    AgentRuntimeStorage, FileReadOptions, ListFilesOptions, create_local_runtime_storage,
};
#[cfg(unix)]
use indexmap::IndexMap;
#[cfg(unix)]
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::{
    application::isolated_environment,
    cli::{Invocation, Mode},
};

const USAGE: &str =
    "Usage: felan savings [--project|--session <id>] [--daily|--monthly] [--format text|json]";
#[cfg(unix)]
const MAX_FILES: usize = 10_000;
#[cfg(unix)]
const MAX_BYTES: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const MAX_ARCHIVE_BYTES: usize = 4 * 1024 * 1024;
const CATEGORIES: &[&str] = &[
    "output-optimization",
    "model-routing",
    "context-management",
    "other",
];

pub(crate) struct Options {
    project: bool,
    session: Option<String>,
    mode: Mode,
    range: Option<(String, String)>,
}

pub(crate) fn parse(args: &[String]) -> Result<Invocation, String> {
    let mut options = Options {
        project: false,
        session: None,
        mode: Mode::Text,
        range: None,
    };
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--project" => options.project = true,
            "--session" => {
                options.session = Some(
                    iter.next()
                        .filter(|s| !s.is_empty() && !s.starts_with('-'))
                        .ok_or("--session requires an id")?
                        .clone(),
                );
            }
            "--format" => {
                options.mode = match iter.next().map(String::as_str) {
                    Some("text") => Mode::Text,
                    Some("json") => Mode::Json,
                    _ => return Err("--format requires text or json".into()),
                }
            }
            "--daily" | "--monthly" => {
                let today = OffsetDateTime::now_utc().date().to_string();
                let from = if arg == "--daily" {
                    today.clone()
                } else {
                    format!("{}-01", &today[..today.len() - 3])
                };
                options.range = Some((from, today));
            }
            "--help" => return Ok(Invocation::Print(USAGE.into())),
            _ => return Err(format!("Unknown savings option: {arg}")),
        }
    }
    if options.project && options.session.is_some() {
        return Err("Cannot combine --project with --session".into());
    }
    Ok(Invocation::Savings(options))
}

pub(crate) async fn run(options: Options) -> Result<u8, String> {
    let agent = if std::env::var_os(felan_client::application::TRIAL_HOME_ENV).is_some() {
        let target = crate::daemon_target(None)?;
        felan_client::ResolvedDaemonTarget::resolve(target)
            .map_err(|error| error.message)?
            .agent_dir()
            .to_owned()
    } else {
        let agent = std::env::var_os("FELAN_AGENT_DIR")
            .ok_or("Set FELAN_AGENT_DIR to an isolated agent directory under /tmp.")?;
        isolated_environment(Path::new(&agent))?
    };
    let (buckets, diagnostics) = read_snapshots(&agent, date_bounds(&options)).await;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let project_key = Sha256::digest(cwd.to_string_lossy().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let report = report(options, &project_key, buckets, diagnostics);
    println!("{report}");
    Ok(0)
}

fn report(
    options: Options,
    project_key: &str,
    buckets: Vec<Value>,
    diagnostics: Vec<String>,
) -> String {
    let scope = if options.project {
        "project"
    } else if options.session.is_some() {
        "session"
    } else {
        "all"
    };
    let buckets = buckets.into_iter().filter(|b| {
        (!options.project || b["projectKey"] == project_key)
            && options
                .session
                .as_ref()
                .is_none_or(|s| b["sessionId"] == s.as_str())
            && options.range.as_ref().is_none_or(|(from, to)| {
                b["day"]
                    .as_str()
                    .is_some_and(|d| d >= from.as_str() && d <= to.as_str())
            })
    });
    let buckets = dedupe(buckets);
    let calls = buckets
        .iter()
        .map(|b| b["calls"].as_u64().unwrap_or_default())
        .sum::<u64>();
    let baseline = buckets.iter().map(|b| cost(&b["baseline"])).sum::<f64>();
    let actual = buckets.iter().map(|b| cost(&b["actual"])).sum::<f64>();
    let unpriced = buckets
        .iter()
        .any(|b| b["baseline"].get("costUsd").is_none() || b["actual"].get("costUsd").is_none());
    if options.mode == Mode::Json {
        return felan_json::to_string(
            &json!({"scope": scope, "bucketCount": buckets.len(), "calls": calls, "baselineCostUsd": baseline, "actualCostUsd": actual,
            "savedCostUsd": baseline - actual, "hasUnpricedMeasurements": unpriced, "buckets": buckets, "diagnostics": diagnostics}),
        );
    }
    let mut lines = vec![
        format!("Felan Code estimated savings — {scope}"),
        format!(
            "Estimated API-equivalent cost avoided: {}",
            usd(baseline - actual)
        ),
        format!("Measured optimization decisions: {calls}"),
    ];
    if unpriced {
        lines.push(
            "Some measurements have unavailable pricing and are excluded from the USD total."
                .into(),
        );
    }
    if !buckets.is_empty() {
        lines.push(String::new());
        lines.extend(table(&buckets));
    }
    lines.extend(
        diagnostics
            .into_iter()
            .map(|text| format!("Warning: {text}")),
    );
    lines.join("\n")
}

fn cost(outcome: &Value) -> f64 {
    outcome["costUsd"].as_f64().unwrap_or_default()
}

fn usd(value: f64) -> String {
    let sign = if value < 0.0 { "-" } else { "" };
    let value = value.abs();
    if value >= 1e21 || !value.is_finite() {
        let digits = if value.is_infinite() {
            "Infinity".to_owned()
        } else if value.is_nan() {
            "NaN".to_owned()
        } else {
            felan_json::number_to_string(value)
        };
        return format!("{sign}${digits}");
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 - 52;
    let scaled = u128::from((bits & ((1 << 52) - 1)) | (1 << 52)) * 100;
    // JavaScript toFixed rounds the binary value, with ties going away from zero.
    let cents = match exponent {
        0.. => scaled << exponent,
        -127..=-1 => (scaled + (1 << (-exponent - 1))) >> -exponent,
        _ => 0,
    };
    format!("{sign}${}.{:02}", cents / 100, cents % 100)
}

fn table(buckets: &[Value]) -> Vec<String> {
    let mut rows: HashMap<(&str, &str), (u64, f64)> = HashMap::new();
    for bucket in buckets {
        let entry = rows
            .entry((
                bucket["category"].as_str().unwrap_or_default(),
                bucket["producerId"].as_str().unwrap_or_default(),
            ))
            .or_default();
        entry.0 += bucket["calls"].as_u64().unwrap_or_default();
        entry.1 += cost(&bucket["baseline"]) - cost(&bucket["actual"]);
    }
    let collator = icu_collator::Collator::try_new(Default::default(), Default::default()).ok();
    let order = |category| CATEGORIES.iter().position(|c| *c == category);
    let mut rows: Vec<_> = rows.into_iter().collect();
    rows.sort_by(|((category, producer), _), ((other, next), _)| {
        order(*category).cmp(&order(*other)).then_with(|| {
            collator
                .as_ref()
                .map_or_else(|| producer.cmp(next), |c| c.compare(producer, next))
        })
    });
    let mut cells = vec![[
        "Category".into(),
        "Extension".into(),
        "Decisions".into(),
        "Savings".into(),
    ]];
    for ((category, producer), (calls, savings)) in rows {
        let mut name = category.replace('-', " ");
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        cells.push([name, producer.to_owned(), calls.to_string(), usd(savings)]);
    }
    let widths = [0, 1, 2, 3].map(|i| {
        cells
            .iter()
            .map(|row| row[i].len())
            .max()
            .unwrap_or_default()
    });
    let mut lines = cells
        .into_iter()
        .map(|row| {
            format!(
                "{:<a$}  {:<b$}  {:>c$}  {:>d$}",
                row[0],
                row[1],
                row[2],
                row[3],
                a = widths[0],
                b = widths[1],
                c = widths[2],
                d = widths[3]
            )
            .trim_end()
            .to_owned()
        })
        .collect::<Vec<_>>();
    lines.insert(1, widths.map(|w| "-".repeat(w)).join("  "));
    lines
}

fn dedupe(buckets: impl IntoIterator<Item = Value>) -> Vec<Value> {
    let mut result = Vec::new();
    let mut positions = HashMap::<String, usize>::new();
    for bucket in buckets {
        let key = [
            "day",
            "sessionId",
            "projectKey",
            "producerId",
            "category",
            "operation",
            "basis",
            "tool",
            "techniques",
        ]
        .map(|k| &bucket[k]);
        let mut key = key.into_iter().collect::<Vec<_>>();
        for side in ["baseline", "actual"] {
            key.extend(["model", "priceSource", "priceFingerprint"].map(|k| &bucket[side][k]));
        }
        let key = felan_json::to_string(&json!(key));
        if let Some(&index) = positions.get(&key) {
            merge(&mut result[index], &bucket);
        } else {
            positions.insert(key, result.len());
            result.push(bucket);
        }
    }
    result
}

fn merge(left: &mut Value, right: &Value) {
    left["calls"] = json!(
        left["calls"].as_u64().unwrap_or_default() + right["calls"].as_u64().unwrap_or_default()
    );
    for side in ["baseline", "actual"] {
        let (a, b) = (&left[side], &right[side]);
        let mut out = json!({});
        if a.get("costUsd").is_some() && b.get("costUsd").is_some() {
            out["costUsd"] = json!(cost(a) + cost(b));
        }
        if let Some(model) = a.get("model").filter(|v| !v.is_null()) {
            out["model"] = model.clone();
        }
        if let (Some(a), Some(b)) = (a["tokens"].as_object(), b["tokens"].as_object()) {
            let mut tokens = json!({});
            for (key, value) in a {
                tokens[key] = json!(
                    b.get(key)
                        .and_then(Value::as_u64)
                        .map(|r| r + value.as_u64().unwrap_or_default())
                );
            }
            out["tokens"] = tokens;
        }
        if let Some(source) = a.get("priceSource") {
            out["priceSource"] = source.clone();
        }
        if let Some(fingerprint) = a
            .get("priceFingerprint")
            .filter(|v| !v.is_null() && **v != "")
        {
            out["priceFingerprint"] = fingerprint.clone();
        }
        left[side] = out;
    }
}

type DayRange<'a> = (&'a str, &'a str);

fn date_bounds(options: &Options) -> Option<DayRange<'_>> {
    options
        .range
        .as_ref()
        .map(|(from, to)| (from.as_str(), to.as_str()))
}

#[cfg(unix)]
async fn read_snapshots(agent: &Path, range: Option<DayRange<'_>>) -> (Vec<Value>, Vec<String>) {
    let storage = create_local_runtime_storage(agent);
    let root = Path::new("storage/agent/savings/v1");
    let mut diagnostics = Vec::new();
    let files = match storage
        .list_files(
            root,
            &ListFilesOptions {
                recursive: true,
                pattern: Some("**/*.json".into()),
                limit: Some(MAX_FILES + 1),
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
    static GENERATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^writers/([a-f0-9-]{36})/([0-9]+)\.json$").expect("fixed savings path regex")
    });
    static ARCHIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^archive/([0-9]{4}-[0-9]{2}-[0-9]{2})_([0-9]{4}-[0-9]{2}-[0-9]{2})_[a-f0-9-]{36}\.json$")
            .expect("fixed savings archive path regex")
    });
    let mut writers = IndexMap::<String, Vec<(f64, PathBuf)>>::new();
    let mut archives = Vec::new();
    for path in files
        .iter()
        .take(MAX_FILES)
        .filter_map(|path| path.to_str())
    {
        let path = path.replace('\\', "/");
        if let Some(writer) = GENERATION.captures(&path) {
            writers.entry(writer[1].into()).or_default().push((
                writer[2].parse::<f64>().unwrap_or(f64::INFINITY),
                root.join(&path),
            ));
        } else if let Some(archive) = ARCHIVE.captures(&path)
            && archive[1] <= archive[2]
            && !range.is_some_and(|(from, to)| &archive[2] < from || &archive[1] > to)
        {
            archives.push((archive[1].to_owned(), archive[2].to_owned(), path));
        }
    }
    let mut newest = IndexMap::new();
    for mut writer in writers.into_values() {
        writer.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        let mut invalid = false;
        let mut found = false;
        for (_, path) in writer {
            let Some(snapshot) = read_savings_json(&storage, &path, MAX_BYTES)
                .await
                .and_then(|v| snapshot(v, false))
            else {
                invalid = true;
                continue;
            };
            keep_newest(&mut newest, snapshot);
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
    for (min, max, name) in archives {
        let Some(entries) = read_savings_json(&storage, &root.join(&name), MAX_ARCHIVE_BYTES)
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
        for entry in entries {
            if let Some(snapshot) = snapshot(entry, true)
                && snapshot.buckets.iter().all(|b| {
                    b["day"]
                        .as_str()
                        .is_some_and(|day| min.as_str() <= day && day <= max.as_str())
                })
            {
                keep_newest(&mut newest, snapshot);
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
    if files.len() > MAX_FILES {
        diagnostics.push(format!(
            "Savings storage holds more than {MAX_FILES} snapshot files; totals may be incomplete"
        ));
    }
    (
        newest
            .into_values()
            .flat_map(|(_, buckets)| buckets)
            .collect(),
        diagnostics,
    )
}

#[cfg(not(unix))]
async fn read_snapshots(_agent: &Path, _range: Option<DayRange<'_>>) -> (Vec<Value>, Vec<String>) {
    (
        Vec::new(),
        vec!["Savings storage is not available on this platform.".into()],
    )
}

#[cfg(unix)]
async fn read_savings_json(
    storage: &impl AgentRuntimeStorage,
    path: &Path,
    limit: usize,
) -> Option<Value> {
    let bytes = storage
        .read_file(
            path,
            &FileReadOptions {
                max_bytes: Some(limit),
            },
        )
        .await
        .ok()?;
    felan_json::parse(&String::from_utf8_lossy(&bytes)).ok()
}

#[cfg(unix)]
struct Snapshot {
    id: String,
    sequence: u64,
    buckets: Vec<Value>,
}

#[cfg(unix)]
fn snapshot(mut snapshot: Value, archived: bool) -> Option<Snapshot> {
    if !(archived || snapshot["version"] == 1) || !snapshot["updatedAt"].is_string() {
        return None;
    }
    let sequence = snapshot["sequence"]
        .as_u64()
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))?;
    let id = snapshot["writerId"]
        .as_str()
        .filter(|id| writer_id(id))?
        .to_owned();
    let Value::Array(buckets) = snapshot["buckets"].take() else {
        return None;
    };
    (buckets.len() <= 2_000 && buckets.iter().all(valid_bucket)).then_some(Snapshot {
        id,
        sequence,
        buckets,
    })
}

#[cfg(unix)]
fn keep_newest(newest: &mut IndexMap<String, (u64, Vec<Value>)>, snapshot: Snapshot) {
    if newest
        .get(&snapshot.id)
        .is_none_or(|(seq, _)| snapshot.sequence > *seq)
    {
        newest.insert(snapshot.id, (snapshot.sequence, snapshot.buckets));
    }
}

#[cfg(unix)]
fn writer_id(id: &str) -> bool {
    id.len() == 36
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

#[cfg(unix)]
fn slug(s: &Value, max: usize, producer: bool) -> bool {
    s.as_str().is_some_and(|s| {
        let letter = |b: u8| {
            b.is_ascii_digit()
                || b.is_ascii_lowercase()
                || (producer && (b.is_ascii_uppercase() || b == b'@'))
        };
        s.len() <= max
            && s.bytes().next().is_some_and(letter)
            && s.bytes().all(|b| letter(b) || b"._/-".contains(&b))
    })
}

#[cfg(unix)]
fn valid_bucket(bucket: &Value) -> bool {
    slug(&bucket["day"], 10, false)
        && slug(&bucket["sessionId"], 128, false)
        && slug(&bucket["projectKey"], 128, false)
        && slug(&bucket["producerId"], 128, true)
        && bucket["category"]
            .as_str()
            .is_some_and(|s| CATEGORIES.contains(&s))
        && ["operation", "tool"]
            .iter()
            .all(|k| bucket.get(k).is_none_or(|v| slug(v, 64, false)))
        && bucket.get("techniques").is_none_or(|v| {
            v.as_array()
                .is_some_and(|a| a.len() <= 16 && a.iter().all(|v| slug(v, 64, false)))
        })
        && matches!(
            bucket["basis"]["kind"].as_str(),
            Some("observed-comparison" | "estimated-baseline")
        )
        && slug(&bucket["basis"]["method"], 128, false)
        && bucket
            .get("calls")
            .is_none_or(|v| v.as_u64().is_some_and(|n| (1..=10_000).contains(&n)))
        && ["baseline", "actual"].iter().all(|key| {
            let outcome = &bucket[key];
            (outcome.get("costUsd").is_some() || outcome.get("tokens").is_some())
                && outcome
                    .get("costUsd")
                    .is_none_or(|v| v.as_f64().is_some_and(|n| n >= 0.0 && n.is_finite()))
                && outcome.get("model").is_none_or(|v| {
                    v.is_null() || (slug(&v["provider"], 64, false) && slug(&v["id"], 128, false))
                })
                && outcome.get("tokens").is_none_or(|v| {
                    v.is_null()
                        || v.as_object().is_some_and(|o| {
                            o.values()
                                .all(|v| v.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991))
                        })
                })
        })
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;

    use super::*;

    #[tokio::test]
    async fn original_savings_reports() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let reference = felan_json::parse(include_str!("../recordings/savings.json")).unwrap();
        for (file, bytes) in reference["files"].as_object().unwrap() {
            let path = dir
                .path()
                .join("storage/agent/savings/v1/writers")
                .join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes.as_str().unwrap()).unwrap();
        }
        for case in reference["cases"].as_array().unwrap() {
            let query = &case["query"];
            let options = Options {
                project: query["scope"] == "project",
                session: query["sessionId"].as_str().map(str::to_owned),
                mode: if case["format"] == "json" {
                    Mode::Json
                } else {
                    Mode::Text
                },
                range: query["from"]
                    .as_str()
                    .zip(query["to"].as_str())
                    .map(|(from, to)| (from.into(), to.into())),
            };
            let (buckets, diagnostics) = read_snapshots(dir.path(), date_bounds(&options)).await;
            let actual = report(options, "fixture-proj", buckets, diagnostics);
            assert_eq!(actual, case["stdout"][0].as_str().unwrap(), "{query}");
        }
    }
}
