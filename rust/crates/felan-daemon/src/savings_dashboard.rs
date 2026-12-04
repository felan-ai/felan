use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::{Date, Duration, OffsetDateTime, macros::format_description};

pub(crate) struct DashboardInput<'a> {
    pub buckets: &'a [Value],
    pub diagnostics: &'a [String],
    pub now: OffsetDateTime,
    pub current_session_id: &'a str,
    pub current_project_key: &'a str,
    pub cwd: &'a str,
    pub sessions: &'a [(String, String, String)],
    pub range: Option<&'a str>,
    pub tab: Option<&'a str>,
}

pub(crate) struct Dashboard {
    pub data: Option<Value>,
    pub markdown: String,
    pub summary: String,
}

const RANGES: [&str; 5] = ["session", "7d", "30d", "90d", "all"];
const CATEGORIES: [&str; 4] = [
    "output-optimization",
    "model-routing",
    "context-management",
    "other",
];
const INVALID: &str = "Invalid savings dashboard data.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bucket {
    day: String,
    session_id: String,
    project_key: String,
    producer_id: String,
    category: String,
    operation: Option<String>,
    basis: Basis,
    calls: i64,
    baseline: Outcome,
    actual: Outcome,
}

#[derive(Deserialize)]
struct Basis {
    kind: String,
    method: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outcome {
    cost_usd: Option<f64>,
    tokens: Option<Tokens>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tokens {
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Amount {
    saved_usd: f64,
    baseline_usd: f64,
    actual_usd: f64,
    decisions: i64,
    saved_tokens: i64,
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Share {
    saved_usd: f64,
    decisions: i64,
    saved_tokens: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionInfo {
    id: String,
    title: String,
    project: usize,
    last_day: String,
    extensions: Vec<SessionExtension>,
}

#[derive(Serialize)]
struct SessionExtension {
    #[serde(flatten)]
    share: Share,
    extension: usize,
}

#[derive(Serialize)]
struct CategoryRow {
    #[serde(flatten)]
    amount: Amount,
    category: String,
}

#[derive(Serialize)]
struct Operation {
    #[serde(flatten)]
    amount: Amount,
    operation: String,
    basis: String,
    method: String,
}

#[derive(Serialize)]
struct ExtensionRow {
    #[serde(flatten)]
    amount: Amount,
    extension: usize,
    operations: Vec<Operation>,
}

#[derive(Serialize)]
struct SessionRow {
    #[serde(flatten)]
    share: Share,
    session: usize,
}

#[derive(Serialize)]
struct ProjectRow {
    #[serde(flatten)]
    amount: Amount,
    project: usize,
    sessions: usize,
}

#[derive(Serialize)]
struct Point {
    #[serde(flatten)]
    amount: Amount,
    period: String,
}

#[derive(Serialize)]
struct Trend {
    granularity: &'static str,
    points: Vec<Point>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Unpriced {
    decisions: i64,
    saved_tokens: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Range {
    id: &'static str,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    to: String,
    totals: Amount,
    unpriced: Unpriced,
    current_session: Amount,
    current_project: Amount,
    categories: Vec<CategoryRow>,
    extensions: Vec<ExtensionRow>,
    sessions: Vec<SessionRow>,
    projects: Vec<ProjectRow>,
    trend: Trend,
    omitted_sessions: usize,
}

struct RangeModel {
    range: Range,
    sessions: Vec<(String, Share)>,
}

#[derive(Serialize)]
struct ExtensionInfo {
    id: String,
    label: String,
    category: String,
}

#[derive(Serialize)]
struct ProjectInfo {
    label: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DashboardData<'a> {
    generated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_day: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_day: Option<String>,
    initial_range: &'a str,
    initial_tab: &'a str,
    current_session: usize,
    current_project: usize,
    extensions: &'a [ExtensionInfo],
    sessions: Vec<&'a SessionInfo>,
    projects: &'a [ProjectInfo],
    ranges: Vec<&'a Range>,
    diagnostics: Vec<String>,
}

fn compare(a: &str, b: &str) -> Ordering {
    static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
        icu_collator::Collator::try_new(Default::default(), Default::default())
            .expect("built-in ICU collation data")
    });
    COLLATOR.compare(a, b)
}

fn text(value: &str) -> String {
    let mut line = String::new();
    let mut space = false;
    for c in value.chars() {
        if c.is_whitespace() || c.is_control() || c == '\u{feff}' {
            space = !line.is_empty();
        } else {
            if space {
                line.push(' ');
                space = false;
            }
            line.push(c);
        }
    }
    if line.len() <= 256 {
        return line;
    }
    let mut end = 0;
    for (i, c) in line.char_indices() {
        if i + c.len_utf8() > 253 {
            break;
        }
        end = i + c.len_utf8();
    }
    format!("{}…", &line[..end])
}

fn basename(path: &str) -> &str {
    path.split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or("")
}
fn label(id: &str) -> &str {
    match id {
        "@felan-ai/agent-core/dynamic-thinking" => "Dynamic thinking",
        "@felan-ai/ext-markitdown" => "MarkItDown",
        "@felan-ai/ext-output-style" => "Output style",
        "@felan-ai/ext-prewalk" => "Prewalk",
        "@felan-ai/ext-rtk-optimizer" => "RTK optimizer",
        "@felan-ai/ext-subagents" => "Subagents",
        _ => id,
    }
}
fn day(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}
fn parse_day(s: &str) -> Result<Date, String> {
    let date = Date::parse(s, format_description!("[year]-[month]-[day]"))
        .map_err(|_| INVALID.to_owned())?;
    if day(date) != s {
        return Err(INVALID.to_owned());
    }
    Ok(date)
}
fn timestamp(now: OffsetDateTime) -> String {
    let now = now.to_offset(time::UtcOffset::UTC);
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}Z",
        day(now.date()),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}
fn amount(rows: &[&Bucket]) -> Amount {
    let mut a = Amount::default();
    for b in rows {
        if let (Some(baseline), Some(actual)) = (b.baseline.cost_usd, b.actual.cost_usd) {
            a.baseline_usd += baseline;
            a.actual_usd += actual;
            a.saved_usd += baseline - actual;
            a.decisions += b.calls;
            a.saved_tokens = a.saved_tokens.saturating_add(token_delta(b));
        }
    }
    a.saved_usd = (a.saved_usd * 1e6 + 0.5).floor() / 1e6;
    a.baseline_usd = (a.baseline_usd * 1e6 + 0.5).floor() / 1e6;
    a.actual_usd = (a.actual_usd * 1e6 + 0.5).floor() / 1e6;
    a
}
fn share(rows: &[&Bucket]) -> Share {
    let a = amount(rows);
    Share {
        saved_usd: a.saved_usd,
        decisions: a.decisions,
        saved_tokens: a.saved_tokens,
    }
}
fn token_delta(b: &Bucket) -> i64 {
    fn total(t: &Tokens) -> i64 {
        t.input
            .saturating_add(t.output)
            .saturating_add(t.cache_read)
            .saturating_add(t.cache_write)
    }
    match (&b.baseline.tokens, &b.actual.tokens) {
        (Some(a), Some(b)) => total(a).saturating_sub(total(b)),
        _ => 0,
    }
}
fn rank(a: Share, b: Share) -> Ordering {
    b.saved_usd
        .total_cmp(&a.saved_usd)
        .then_with(|| b.decisions.cmp(&a.decisions))
}
fn amount_share(a: Amount) -> Share {
    Share {
        saved_usd: a.saved_usd,
        decisions: a.decisions,
        saved_tokens: a.saved_tokens,
    }
}
fn groups<'a, K: Eq + std::hash::Hash>(
    rows: &[&'a Bucket],
    key: impl Fn(&'a Bucket) -> K,
) -> IndexMap<K, Vec<&'a Bucket>> {
    let mut result = IndexMap::new();
    for &row in rows {
        result.entry(key(row)).or_insert_with(Vec::new).push(row);
    }
    result
}
fn range_label(id: &str) -> String {
    match id {
        "session" => "This session".into(),
        "all" => "All time".into(),
        _ => format!("Last {} days", &id[..id.len() - 1]),
    }
}
fn months(start: &str, end: &str) -> Result<Vec<String>, String> {
    let first = parse_day(&format!("{start}-01"))?;
    let last = parse_day(&format!("{end}-01"))?;
    let mut y = first.year();
    let mut m = u8::from(first.month());
    let mut out = Vec::new();
    while (y, m) <= (last.year(), u8::from(last.month())) {
        out.push(format!("{y:04}-{m:02}"));
        if m == 12 {
            y += 1;
            m = 1;
        } else {
            m += 1;
        }
    }
    Ok(out)
}

fn make_range(
    id: &'static str,
    input: &DashboardInput<'_>,
    rows: &[&Bucket],
    today: Date,
    first_day: Option<&str>,
    extension_index: &HashMap<String, usize>,
    project_index: &HashMap<String, usize>,
) -> Result<RangeModel, String> {
    let length = match id {
        "7d" => Some(7),
        "30d" => Some(30),
        "90d" => Some(90),
        _ => None,
    };
    let from = length.map(|n| day(today - Duration::days(n - 1)));
    let to = day(today);
    let selected: Vec<_> = rows
        .iter()
        .copied()
        .filter(|b| {
            (id != "session" || b.session_id == input.current_session_id)
                && from
                    .as_ref()
                    .is_none_or(|start| b.day >= *start && b.day <= to)
        })
        .collect();
    let periods = if let Some(n) = length {
        let start = today - Duration::days(n - 1);
        (0..n).map(|i| day(start + Duration::days(i))).collect()
    } else {
        let first = if id == "session" {
            selected.iter().map(|b| b.day.as_str()).min()
        } else {
            first_day
        };
        let start = first.unwrap_or(&to);
        months(start.get(..7).ok_or_else(|| INVALID.to_owned())?, &to[..7])?
    };
    let current_session: Vec<_> = selected
        .iter()
        .copied()
        .filter(|b| b.session_id == input.current_session_id)
        .collect();
    let current_project: Vec<_> = selected
        .iter()
        .copied()
        .filter(|b| b.project_key == input.current_project_key)
        .collect();
    let unpriced_rows: Vec<_> = selected
        .iter()
        .copied()
        .filter(|b| b.baseline.cost_usd.is_none() || b.actual.cost_usd.is_none())
        .collect();
    let categories = CATEGORIES
        .iter()
        .filter_map(|category| {
            let group: Vec<_> = selected
                .iter()
                .copied()
                .filter(|b| b.category == *category)
                .collect();
            (!group.is_empty()).then(|| CategoryRow {
                amount: amount(&group),
                category: (*category).to_owned(),
            })
        })
        .collect();
    let mut extensions: Vec<_> = groups(&selected, |b| b.producer_id.as_str())
        .into_iter()
        .map(|(producer, group)| {
            let mut operations: Vec<_> = groups(&group, |b| {
                (
                    b.operation.as_deref().unwrap_or(""),
                    b.basis.kind.as_str(),
                    b.basis.method.as_str(),
                )
            })
            .into_iter()
            .map(|((operation, basis, method), rows)| Operation {
                amount: amount(&rows),
                operation: text(if operation.is_empty() {
                    "unspecified"
                } else {
                    operation
                }),
                basis: basis.to_owned(),
                method: text(method),
            })
            .collect();
            operations.sort_by(|a, b| rank(amount_share(a.amount), amount_share(b.amount)));
            ExtensionRow {
                amount: amount(&group),
                extension: extension_index[producer],
                operations,
            }
        })
        .collect();
    extensions.sort_by(|a, b| rank(amount_share(a.amount), amount_share(b.amount)));
    let mut sessions: Vec<_> = groups(&selected, |b| b.session_id.as_str())
        .into_iter()
        .map(|(id, rows)| (id.to_owned(), share(&rows)))
        .collect();
    sessions.sort_by(|a, b| rank(a.1, b.1));
    let mut projects: Vec<_> = groups(&selected, |b| b.project_key.as_str())
        .into_iter()
        .map(|(key, group)| ProjectRow {
            amount: amount(&group),
            project: project_index[key],
            sessions: group
                .iter()
                .map(|b| b.session_id.as_str())
                .collect::<HashSet<_>>()
                .len(),
        })
        .collect();
    projects.sort_by(|a, b| rank(amount_share(a.amount), amount_share(b.amount)));
    let by_period = groups(
        &selected,
        |b| if from.is_none() { &b.day[..7] } else { &b.day },
    );
    let points = periods
        .into_iter()
        .map(|period| Point {
            amount: amount(by_period.get(period.as_str()).map_or(&[], Vec::as_slice)),
            period,
        })
        .collect();
    Ok(RangeModel {
        range: Range {
            id,
            label: range_label(id),
            from: from.clone(),
            to,
            totals: amount(&selected),
            unpriced: Unpriced {
                decisions: unpriced_rows.iter().map(|b| b.calls).sum(),
                saved_tokens: unpriced_rows
                    .iter()
                    .fold(0_i64, |total, b| total.saturating_add(token_delta(b))),
            },
            current_session: amount(&current_session),
            current_project: amount(&current_project),
            categories,
            extensions,
            sessions: Vec::new(),
            projects,
            trend: Trend {
                granularity: if from.is_none() { "month" } else { "day" },
                points,
            },
            omitted_sessions: 0,
        },
        sessions,
    })
}

pub(crate) fn build(input: DashboardInput<'_>) -> Result<Dashboard, String> {
    let initial_range = input.range.unwrap_or("30d");
    let initial_tab = input.tab.unwrap_or("overview");
    if !RANGES.contains(&initial_range)
        || !["overview", "extensions", "sessions", "projects"].contains(&initial_tab)
    {
        return Err(INVALID.to_owned());
    }
    let buckets: Vec<Bucket> = input
        .buckets
        .iter()
        .map(|value| serde_json::from_value(value.clone()).map_err(|_| INVALID.to_owned()))
        .collect::<Result<_, _>>()?;
    for bucket in &buckets {
        parse_day(&bucket.day)?;
        if !CATEGORIES.contains(&bucket.category.as_str())
            || !["observed-comparison", "estimated-baseline"].contains(&bucket.basis.kind.as_str())
            || bucket.calls < 0
            || [bucket.baseline.cost_usd, bucket.actual.cost_usd]
                .into_iter()
                .flatten()
                .any(|cost| !cost.is_finite() || cost < 0.0)
        {
            return Err(INVALID.to_owned());
        }
    }
    let today = input.now.to_offset(time::UtcOffset::UTC).date();
    let all: Vec<_> = buckets.iter().collect();
    let first_day = all.iter().map(|b| b.day.as_str()).min();
    let last_day = all.iter().map(|b| b.day.as_str()).max();
    let mut project_labels = HashMap::new();
    let session_labels: HashMap<_, _> = input
        .sessions
        .iter()
        .map(|(id, title, cwd)| {
            let hash = hex::encode(Sha256::digest(cwd.as_bytes()));
            let base = basename(cwd);
            project_labels.insert(
                hash,
                text(if base.is_empty() {
                    if cwd.is_empty() {
                        "Unknown project"
                    } else {
                        cwd
                    }
                } else {
                    base
                }),
            );
            (id.as_str(), title.as_str())
        })
        .collect();
    if !input.cwd.is_empty() && !project_labels.contains_key(input.current_project_key) {
        let base = basename(input.cwd);
        project_labels.insert(
            input.current_project_key.to_owned(),
            text(if base.is_empty() { input.cwd } else { base }),
        );
    }
    let project_label = |key: &str| {
        project_labels
            .get(key)
            .cloned()
            .unwrap_or_else(|| format!("Project {}", key.chars().take(8).collect::<String>()))
    };
    let mut extension_ids: Vec<_> = groups(&all, |b| b.producer_id.as_str())
        .into_keys()
        .collect();
    extension_ids.sort_by(|a, b| compare(label(a), label(b)).then_with(|| compare(a, b)));
    let extension_index: HashMap<String, usize> = extension_ids
        .iter()
        .enumerate()
        .map(|(i, id)| ((*id).to_owned(), i))
        .collect();
    let extensions: Vec<_> = extension_ids
        .iter()
        .map(|id| {
            let mut counts = [0_i64; 4];
            for b in all.iter().filter(|b| b.producer_id == *id) {
                if let Some(index) = CATEGORIES
                    .iter()
                    .position(|category| *category == b.category)
                {
                    counts[index] += b.calls;
                }
            }
            let category = (0..4)
                .max_by_key(|&i| (counts[i], std::cmp::Reverse(i)))
                .unwrap_or(0);
            ExtensionInfo {
                id: text(id),
                label: text(label(id)),
                category: CATEGORIES[category].to_owned(),
            }
        })
        .collect();
    let mut project_keys: Vec<String> = groups(&all, |b| b.project_key.as_str())
        .into_keys()
        .map(str::to_owned)
        .collect();
    if !project_keys
        .iter()
        .any(|key| key == input.current_project_key)
    {
        project_keys.push(input.current_project_key.to_owned());
    }
    project_keys
        .sort_by(|a, b| compare(&project_label(a), &project_label(b)).then_with(|| compare(a, b)));
    let project_index: HashMap<String, usize> = project_keys
        .iter()
        .enumerate()
        .map(|(i, key)| (key.clone(), i))
        .collect();
    let projects: Vec<_> = project_keys
        .iter()
        .map(|key| ProjectInfo {
            label: project_label(key),
        })
        .collect();
    let grouped = groups(&all, |b| b.session_id.as_str());
    let mut ids: Vec<_> = grouped.keys().copied().collect();
    if !ids.contains(&input.current_session_id) {
        ids.push(input.current_session_id);
    }
    let mut sessions = IndexMap::new();
    for id in ids {
        let mut own = grouped.get(id).cloned().unwrap_or_default();
        own.sort_by(|a, b| compare(&a.day, &b.day));
        let latest = own.last().copied();
        let mut session_extensions: Vec<_> = groups(&own, |b| b.producer_id.as_str())
            .into_iter()
            .map(|(producer, rows)| SessionExtension {
                share: share(&rows),
                extension: extension_index[producer],
            })
            .collect();
        session_extensions.sort_by(|a, b| {
            b.share
                .saved_usd
                .total_cmp(&a.share.saved_usd)
                .then_with(|| a.extension.cmp(&b.extension))
        });
        let title = session_labels
            .get(id)
            .copied()
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Session {}", id.chars().take(8).collect::<String>()));
        sessions.insert(
            id.to_owned(),
            SessionInfo {
                id: text(id),
                title: text(&title),
                project: project_index
                    [latest.map_or(input.current_project_key, |b| &b.project_key)],
                last_day: latest.map_or_else(|| day(today), |b| b.day.clone()),
                extensions: session_extensions,
            },
        );
    }
    let mut ranges: Vec<_> = RANGES
        .iter()
        .map(|id| {
            make_range(
                id,
                &input,
                &all,
                today,
                first_day,
                &extension_index,
                &project_index,
            )
        })
        .collect::<Result<_, _>>()?;
    loop {
        let mut referenced: HashSet<&str> = HashSet::from([input.current_session_id]);
        for range in &ranges {
            referenced.extend(range.sessions.iter().map(|(id, _)| id.as_str()));
        }
        let mut visible: Vec<_> = sessions
            .iter()
            .filter(|(id, _)| referenced.contains(id.as_str()))
            .collect();
        visible.sort_by(|(left_id, left), (right_id, right)| {
            compare(&right.last_day, &left.last_day).then_with(|| compare(left_id, right_id))
        });
        let indexes: HashMap<&str, usize> = visible
            .iter()
            .enumerate()
            .map(|(i, (id, _))| (id.as_str(), i))
            .collect();
        for range in &mut ranges {
            range.range.sessions = range
                .sessions
                .iter()
                .map(|(id, share)| SessionRow {
                    share: *share,
                    session: indexes[id.as_str()],
                })
                .collect();
        }
        let dashboard = DashboardData {
            generated_at: timestamp(input.now),
            first_day: first_day.map(str::to_owned),
            last_day: last_day.map(str::to_owned),
            initial_range,
            initial_tab,
            current_session: indexes[input.current_session_id],
            current_project: project_index[input.current_project_key],
            extensions: &extensions,
            sessions: visible.iter().map(|(_, session)| *session).collect(),
            projects: &projects,
            ranges: ranges.iter().map(|range| &range.range).collect(),
            diagnostics: input.diagnostics.iter().map(|d| text(d)).collect(),
        };
        let value = serde_json::to_value(&dashboard).map_err(|_| INVALID.to_owned())?;
        let encoded = felan_json::to_string(&value);
        if encoded.len() <= 512 * 1024 || ranges.iter().all(|range| range.sessions.is_empty()) {
            let range = ranges
                .iter()
                .find(|r| r.range.id == initial_range)
                .ok_or_else(|| INVALID.to_owned())?;
            let summary = format!(
                "{} saved, {}",
                usd(range.range.totals.saved_usd),
                range.range.label.to_lowercase()
            );
            let markdown = markdown(&dashboard, &range.range);
            let data = (encoded.len() <= 512 * 1024).then(|| json!({"dashboard": encoded}));
            return Ok(Dashboard {
                data,
                markdown,
                summary,
            });
        }
        let mut widest = 0;
        for i in 1..ranges.len() {
            if ranges[i].sessions.len() > ranges[widest].sessions.len() {
                widest = i;
            }
        }
        let count = ranges[widest].sessions.len().div_ceil(5).max(1);
        let keep = ranges[widest].sessions.len() - count;
        ranges[widest].sessions.truncate(keep);
        ranges[widest].range.omitted_sessions += count;
    }
}

fn usd(value: f64) -> String {
    let micros = (value.abs() * 1_000_000.0).round();
    let raw = if micros <= u64::MAX as f64 {
        let cents = (micros as u128 + 5_000) / 10_000;
        format!("{}.{:02}", cents / 100, cents % 100)
    } else {
        format!("{:.2}", value.abs())
    };
    let (whole, fraction) = raw.split_once('.').unwrap_or((&raw, "00"));
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if value < 0.0 && raw != "0.00" {
        "-"
    } else {
        ""
    };
    format!("{sign}${grouped}.{fraction}")
}
fn tokens(value: i64) -> String {
    let size = value.unsigned_abs();
    let scale = if size >= 1_000_000_000 {
        Some((1_000_000_000_u64, "B"))
    } else if size >= 1_000_000 {
        Some((1_000_000, "M"))
    } else if size >= 1_000 {
        Some((1_000, "K"))
    } else {
        None
    };
    let digits = if let Some((unit, suffix)) = scale {
        let value = size as f64 / unit as f64;
        let bits = value.to_bits();
        let significand = u128::from((bits & ((1_u64 << 52) - 1)) | (1_u64 << 52));
        let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 - 52;
        let scaled = significand * 10;
        let tenths = if exponent >= 0 {
            scaled << exponent
        } else {
            let divisor = 1_u128 << -exponent;
            (scaled + divisor / 2) / divisor
        };
        if tenths % 10 == 0 {
            format!("{}{suffix}", tenths / 10)
        } else {
            format!("{}.{}{suffix}", tenths / 10, tenths % 10)
        }
    } else {
        size.to_string()
    };
    format!("{}{}", if value < 0 { "-" } else { "" }, digits)
}
fn token_impact(value: i64) -> String {
    if value == 0 {
        "no token change".to_owned()
    } else {
        format!(
            "{} {} tokens",
            tokens(value.saturating_abs()),
            if value > 0 { "fewer" } else { "more" }
        )
    }
}
fn category_label(category: &str) -> String {
    let mut chars = category.chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str().replace('-', " ")),
        None => String::new(),
    }
}
fn cell(value: &str) -> String {
    value.replace('\\', "\\\\").replace('|', "\\|")
}
fn markdown(dashboard: &DashboardData<'_>, range: &Range) -> String {
    let mut lines = vec![
        format!("# Estimated savings — {}", range.label),
        String::new(),
        format!(
            "Estimated API-equivalent cost avoided: **{}** (baseline {}, actual {})",
            usd(range.totals.saved_usd),
            usd(range.totals.baseline_usd),
            usd(range.totals.actual_usd)
        ),
        format!(
            "Measured optimization decisions: {} · Token impact: {}",
            range.totals.decisions,
            token_impact(range.totals.saved_tokens)
        ),
        format!(
            "This session: {} · This project: {}",
            usd(range.current_session.saved_usd),
            usd(range.current_project.saved_usd)
        ),
    ];
    if range.unpriced.decisions != 0 {
        lines.push(format!(
            "{} decisions without a price are excluded from USD totals ({}).",
            range.unpriced.decisions,
            token_impact(range.unpriced.saved_tokens)
        ));
    }
    if !range.categories.is_empty() {
        lines.extend([
            String::new(),
            "| Category | Decisions | Saved |".into(),
            "| --- | ---: | ---: |".into(),
        ]);
        lines.extend(range.categories.iter().map(|row| {
            format!(
                "| {} | {} | {} |",
                category_label(&row.category),
                row.amount.decisions,
                usd(row.amount.saved_usd)
            )
        }));
    }
    if !range.extensions.is_empty() {
        lines.extend([
            String::new(),
            "| Extension | Category | Decisions | Tokens saved | Saved |".into(),
            "| --- | --- | ---: | ---: | ---: |".into(),
        ]);
        lines.extend(range.extensions.iter().map(|row| {
            let ext = &dashboard.extensions[row.extension];
            format!(
                "| {} | {} | {} | {} | {} |",
                cell(&ext.label),
                category_label(&ext.category),
                row.amount.decisions,
                tokens(row.amount.saved_tokens),
                usd(row.amount.saved_usd)
            )
        }));
    }
    if !range.sessions.is_empty() {
        lines.extend([
            String::new(),
            "| Session | Project | Decisions | Saved |".into(),
            "| --- | --- | ---: | ---: |".into(),
        ]);
        lines.extend(range.sessions.iter().map(|row| {
            let session = &dashboard.sessions[row.session];
            format!(
                "| {} | {} | {} | {} |",
                cell(&session.title),
                cell(&dashboard.projects[session.project].label),
                row.share.decisions,
                usd(row.share.saved_usd)
            )
        }));
        if range.omitted_sessions != 0 {
            lines.extend([
                String::new(),
                format!(
                    "{} smaller sessions are not listed.",
                    range.omitted_sessions
                ),
            ]);
        }
    }
    lines.extend([String::new(), "Values are API-equivalent estimates priced from the model catalog when each decision was measured. Days are UTC.".into()]);
    if let Some(first) = &dashboard.first_day {
        lines.push(format!("Measurements retained since {first}."));
    }
    lines.extend(
        dashboard
            .diagnostics
            .iter()
            .map(|d| format!("Warning: {d}")),
    );
    lines.join("\n")
}
