use serde_json::{Value, json};

pub(crate) fn range_days(id: &str) -> Option<i64> {
    let digits = id.strip_suffix('d')?;
    if digits.len() > 8 || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

pub(crate) fn range_label(id: &str) -> String {
    match range_days(id) {
        None => "All time".into(),
        Some(1) => "Last 24 hours".into(),
        Some(days) => format!("Last {days} days"),
    }
}

pub(crate) fn is_whitespace(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn insights_text(value: &str, max_bytes: usize) -> String {
    let line = value
        .split(|c| is_whitespace(c) || matches!(c, '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.len() <= max_bytes {
        return line;
    }
    let cutoff = line.floor_char_boundary(max_bytes.saturating_sub('…'.len_utf8()));
    format!("{}…", &line[..cutoff])
}

const BYTE_LIMIT: usize = 512 * 1024;
const INVALID: &str = "Invalid insights dashboard data.";
type Checked<T> = Result<T, &'static str>;

pub(crate) fn encode_dashboard(dashboard: &Value) -> Checked<Option<Value>> {
    validate_dashboard(dashboard)?;
    let encoded = felan_json::to_string(dashboard);
    Ok((encoded.len() <= BYTE_LIMIT).then(|| json!({"dashboard":encoded})))
}

#[cfg(test)]
pub(crate) fn read_dashboard(value: &Value) -> Checked<Value> {
    let bytes = value["dashboard"]
        .as_str()
        .filter(|s| s.len() <= BYTE_LIMIT)
        .ok_or(INVALID)?;
    let decoded = felan_json::parse(bytes).map_err(|_| INVALID)?;
    validate_dashboard(&decoded)?;
    Ok(decoded)
}

fn object(value: &Value, required: &[&str], optional: &[&str]) -> Checked<()> {
    let fields = value.as_object().ok_or(INVALID)?;
    if required.iter().any(|key| !fields.contains_key(*key))
        || fields
            .keys()
            .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
    {
        return Err(INVALID);
    }
    Ok(())
}

fn string(value: &Value, max: usize) -> Checked<&str> {
    value
        .as_str()
        .filter(|s| {
            s.len() <= max
                && !s
                    .chars()
                    .any(|c| matches!(c,'\0'..='\u{1f}'|'\u{7f}'..='\u{9f}'))
        })
        .ok_or(INVALID)
}
fn count(value: &Value) -> Checked<f64> {
    value
        .as_f64()
        .filter(|n| (0. ..=9_007_199_254_740_991.).contains(n) && n.fract() == 0.)
        .ok_or(INVALID)
}
fn amount(value: &Value) -> Checked<()> {
    value
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.)
        .map(|_| ())
        .ok_or(INVALID)
}
fn instant(value: &Value) -> Checked<()> {
    let value = value.as_str().filter(|s| s.len() == 24).ok_or(INVALID)?;
    let date = crate::date::millis(value).and_then(crate::date::iso);
    if date.as_deref() != Some(value) {
        return Err(INVALID);
    }
    Ok(())
}
fn list(value: &Value) -> Checked<&[Value]> {
    value.as_array().map(Vec::as_slice).ok_or(INVALID)
}
fn hourly(value: &Value) -> Checked<()> {
    let buckets = list(value)?;
    if buckets.len() != 24 {
        return Err(INVALID);
    }
    for bucket in buckets {
        count(bucket)?;
    }
    Ok(())
}
fn fields(value: &Value, names: &[&str], counts: &[&str], amounts: &[&str]) -> Checked<()> {
    let required = names
        .iter()
        .chain(counts)
        .chain(amounts)
        .copied()
        .collect::<Vec<_>>();
    object(value, &required, &[])?;
    for field in names {
        string(&value[*field], 256)?;
    }
    for field in counts {
        count(&value[*field])?;
    }
    for field in amounts {
        amount(&value[*field])?;
    }
    Ok(())
}

pub(crate) fn validate_dashboard(d: &Value) -> Checked<()> {
    object(
        d,
        &[
            "generatedAt",
            "range",
            "loadedSessions",
            "totals",
            "daily",
            "hourly",
            "tools",
            "models",
            "projects",
            "thinkingLevels",
            "stopReasons",
            "rage",
            "sessions",
        ],
        &["reportPath", "notice"],
    )?;
    instant(&d["generatedAt"])?;
    let range = &d["range"];
    object(range, &["id", "label", "to"], &["from"])?;
    let id = string(&range["id"], 256)?;
    if id != "all" && range_days(id).is_none() {
        return Err(INVALID);
    }
    string(&range["label"], 256)?;
    instant(&range["to"])?;
    if let Some(from) = range.get("from") {
        instant(from)?;
    }
    let loaded = count(&d["loadedSessions"])?;
    if let Some(path) = d.get("reportPath") {
        string(path, 4096)?;
    }
    if let Some(notice) = d.get("notice") {
        object(notice, &["level", "text"], &[])?;
        if !matches!(notice["level"].as_str(), Some("info" | "warning")) {
            return Err(INVALID);
        }
        string(&notice["text"], 1024)?;
    }
    let totals = &d["totals"];
    fields(
        totals,
        &[],
        &["sessions", "messages", "userMessages", "multiModelSessions"],
        &[
            "tokens",
            "cost",
            "durationMinutes",
            "avgSessionMinutes",
            "avgMessagesPerSession",
        ],
    )?;
    let mut prev = "";
    for day in list(&d["daily"])? {
        fields(
            day,
            &["date"],
            &["sessions", "messages"],
            &["tokens", "cost"],
        )?;
        let date = day["date"].as_str().ok_or(INVALID)?;
        if date.len() != 10 || date <= prev {
            return Err(INVALID);
        }
        instant(&json!(format!("{date}T00:00:00.000Z")))?;
        prev = date;
    }
    hourly(&d["hourly"])?;
    for model in list(&d["models"])? {
        fields(
            model,
            &["name"],
            &["sessions", "messages"],
            &[
                "tokens",
                "cost",
                "avgSessionMinutes",
                "toolErrorsPerSession",
            ],
        )?;
    }
    for project in list(&d["projects"])? {
        fields(
            project,
            &["name"],
            &["sessions", "messages"],
            &["tokens", "cost", "durationMinutes"],
        )?;
    }
    let rage = &d["rage"];
    object(
        rage,
        &[
            "total",
            "messagesWithSwears",
            "byModel",
            "byHour",
            "byProject",
            "topWords",
        ],
        &[],
    )?;
    count(&rage["total"])?;
    count(&rage["messagesWithSwears"])?;
    hourly(&rage["byHour"])?;
    for values in [
        &d["tools"],
        &d["thinkingLevels"],
        &d["stopReasons"],
        &rage["byModel"],
        &rage["byProject"],
    ] {
        for entry in list(values)? {
            fields(entry, &["name"], &["count"], &[])?;
        }
    }
    for word in list(&rage["topWords"])? {
        fields(word, &["word", "group"], &["count"], &[])?;
    }
    let s = &d["sessions"];
    object(s, &["query", "page", "pageCount", "matched", "rows"], &[])?;
    string(&s["query"], 1024)?;
    let (page, pages, matched, sessions) = (
        count(&s["page"])?,
        count(&s["pageCount"])?,
        count(&s["matched"])?,
        count(&totals["sessions"])?,
    );
    let rows = list(&s["rows"])?;
    let size = crate::dashboard::PAGE_SIZE as f64;
    if sessions > loaded
        || matched > sessions
        || pages != (matched / size).ceil().max(1.)
        || page >= pages
        || rows.len() as f64 != (matched - page * size).min(size)
    {
        return Err(INVALID);
    }
    for row in rows {
        object(
            row,
            &[
                "start",
                "project",
                "messages",
                "tokens",
                "durationMinutes",
                "cost",
                "models",
            ],
            &[],
        )?;
        instant(&row["start"])?;
        string(&row["project"], 256)?;
        count(&row["messages"])?;
        for key in ["tokens", "durationMinutes", "cost"] {
            amount(&row[key])?;
        }
        for model in list(&row["models"])? {
            string(model, 256)?;
        }
    }
    Ok(())
}
