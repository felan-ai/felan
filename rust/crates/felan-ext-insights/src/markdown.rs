use crate::{
    data::is_whitespace,
    parser::{array, number, text},
};
use serde_json::Value;

pub(crate) fn escape_markdown(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '\\' | '`' | '*' | '_' | '{' | '}' | '[' | ']' | '(' | ')' | '#' | '+' | '!' | '|'
            | '~' => {
                result.push('\\');
                result.push(c);
            }
            _ => result.push(c),
        }
    }
    result
}

fn row(values: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let cells = values
        .into_iter()
        .map(|value| {
            let line = value
                .as_ref()
                .split(is_whitespace)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            escape_markdown(&line)
        })
        .collect::<Vec<_>>()
        .join(" | ");
    format!("| {cells} |")
}

fn table(
    lines: &mut Vec<String>,
    heading: &str,
    headers: &[&str],
    rows: impl IntoIterator<Item = String>,
) {
    lines.extend([heading.into(), String::new()]);
    let mut rows = rows.into_iter().peekable();
    if rows.peek().is_none() {
        lines.push("_No data._".into());
    } else {
        lines.push(row(headers));
        lines.push(row(
            std::iter::once("---").chain(std::iter::repeat_n("---:", headers.len() - 1))
        ));
        lines.extend(rows);
    }
    lines.push(String::new());
}

fn display(n: f64) -> String {
    let abs = n.abs();
    let decimal = felan_json::number_to_string(abs);
    let repr = if decimal.contains('e') && abs < 1e21 {
        format!("{abs:.2}")
    } else if let Some((whole, part)) = decimal.split_once('.')
        && part.len() > 2
    {
        let digits = whole.parse::<u128>().unwrap_or_default() * 100
            + part[..2].parse::<u128>().unwrap_or_default()
            + u128::from(part.as_bytes()[2] >= b'5');
        format!("{}.{:02}", digits / 100, digits % 100)
    } else {
        decimal
    };
    let (whole, part) = repr.split_once('.').unwrap_or((&repr, ""));
    let mut result = String::new();
    if n.is_sign_negative() {
        result.push('-');
    }
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    let part = part.trim_end_matches('0');
    if !part.is_empty() {
        result.push('.');
        result.push_str(part);
    }
    result
}

fn fixed(n: f64, precision: usize) -> String {
    let abs = n.abs();
    if !n.is_finite() || abs >= 1e21 {
        return felan_json::number_to_string(n);
    }
    let bits = abs.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = (bits & ((1 << 52) - 1)) | if exponent > 0 { 1 << 52 } else { 0 };
    let scale = 10_u128.pow(precision as u32);
    let exact = u128::from(mantissa) * scale;
    let shift = 1075 - exponent.max(1);
    let whole = if shift >= 128 {
        0
    } else if shift > 0 {
        (exact + (1 << (shift - 1))) >> shift
    } else {
        exact << -shift
    };
    let sign = if n < 0. { "-" } else { "" };
    format!("{sign}{}.{:0precision$}", whole / scale, whole % scale)
}

fn currency(n: f64) -> String {
    format!(
        "{}${}",
        if n < 0. { "-" } else { "" },
        fixed(n.abs(), if n.abs() >= 0.1 { 2 } else { 4 })
    )
}
fn duration(n: f64) -> String {
    let minutes = (n + 0.5).floor() as i64;
    if minutes < 60 {
        format!("{minutes}m")
    } else if minutes % 60 == 0 {
        format!("{}h", minutes / 60)
    } else {
        format!("{}h {}m", minutes / 60, minutes % 60)
    }
}

fn final_text(lines: &[String]) -> String {
    lines.join("\n").trim_end().to_owned() + "\n"
}
fn count(v: &Value) -> String {
    display(number(v))
}
fn money(v: &Value) -> String {
    currency(number(v))
}
fn minutes(v: &Value) -> String {
    duration(number(v))
}

pub(crate) fn generate_markdown(analytics: &Value) -> String {
    let mut lines = vec!["# Felan Code Insights Report".into(), String::new()];
    if let Some(date) = analytics["export"]["generatedAt"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        lines.extend([format!("Generated: {date}"), String::new()]);
    }
    let start = text(&analytics["dateRange"]["start"]);
    let end = text(&analytics["dateRange"]["end"]);
    let range = if start.is_empty() && end.is_empty() {
        "n/a".into()
    } else {
        format!("{start} to {end}")
    };
    lines.extend([
        format!("Date range: {range}"),
        String::new(),
        "## Overview".into(),
        String::new(),
        format!("- Sessions: {}", count(&analytics["totalSessions"])),
        format!("- Messages: {}", count(&analytics["totalMessages"])),
        format!("- Tokens: {}", count(&analytics["totalTokens"])),
        format!("- Cost: {}", money(&analytics["totalCost"])),
        format!("- Total duration: {}", minutes(&analytics["totalDuration"])),
        format!(
            "- Average session duration: {}",
            minutes(&analytics["avgSessionDuration"])
        ),
        format!(
            "- Average messages/session: {}",
            count(&analytics["avgMessagesPerSession"])
        ),
        format!(
            "- Model-switching sessions: {}",
            count(&analytics["modelSwitchCount"])
        ),
        format!("- Rage hits: {}", count(&analytics["rageStats"]["total"])),
        String::new(),
    ]);
    table(
        &mut lines,
        "## Projects",
        &[
            "Project", "Sessions", "Messages", "Tokens", "Cost", "Duration",
        ],
        array(&analytics["projectStats"]).iter().take(10).map(|p| {
            row([
                text(&p["name"]).into(),
                count(&p["sessions"]),
                count(&p["messages"]),
                count(&p["tokens"]),
                money(&p["cost"]),
                minutes(&p["duration"]),
            ])
        }),
    );
    table(
        &mut lines,
        "## Models",
        &["Model", "Messages", "Tokens", "Cost", "Avg duration"],
        array(&analytics["modelStats"]).iter().take(10).map(|m| {
            row([
                text(&m["name"]).into(),
                count(&m["count"]),
                count(&m["tokens"]),
                money(&m["cost"]),
                minutes(&m["avgDuration"]),
            ])
        }),
    );
    if let Some(efficiency) = analytics.get("modelEfficiency") {
        table(
            &mut lines,
            "### Efficiency",
            &[
                "Model",
                "Sessions",
                "Messages",
                "Tokens",
                "Cost",
                "Cost/token",
                "Cost/message",
                "Avg duration",
                "Tool error rate",
            ],
            array(&efficiency["models"]).iter().take(10).map(|m| {
                row([
                    text(&m["model"]).into(),
                    count(&m["sessions"]),
                    count(&m["messages"]),
                    count(&m["tokens"]),
                    money(&m["cost"]),
                    money(&m["costPerToken"]),
                    money(&m["costPerMessage"]),
                    minutes(&m["avgSessionDuration"]),
                    m.get("toolErrorRate").map_or_else(
                        || "n/a".into(),
                        |v| format!("{}%", fixed(number(v) * 100., 1)),
                    ),
                ])
            }),
        );
    }
    tools(&mut lines, &analytics["topTools"]);
    final_text(&lines)
}

fn tools(lines: &mut Vec<String>, data: &Value) {
    table(
        lines,
        "## Tools",
        &["Tool", "Calls"],
        array(data)
            .iter()
            .take(10)
            .map(|t| row([text(&t["name"]).into(), count(&t["count"])])),
    );
}

pub(crate) fn generate_dashboard_markdown(d: &Value) -> String {
    let (totals, range, sessions) = (&d["totals"], &d["range"], &d["sessions"]);
    let from = range["from"]
        .as_str()
        .and_then(|s| s.get(..10))
        .unwrap_or("beginning");
    let to = text(&range["to"]).get(..10).unwrap_or_default();
    let mut lines = vec![
        "# Felan Code Insights Report".into(),
        String::new(),
        format!(
            "Range: {} ({from} to {to})",
            escape_markdown(text(&range["label"]))
        ),
        String::new(),
        format!(
            "- Sessions: {} of {} loaded",
            count(&totals["sessions"]),
            count(&d["loadedSessions"])
        ),
        format!("- Messages: {}", count(&totals["messages"])),
        format!("- Tokens: {}", count(&totals["tokens"])),
        format!("- Cost: {}", money(&totals["cost"])),
        format!("- Total duration: {}", minutes(&totals["durationMinutes"])),
        format!(
            "- Average session duration: {}",
            minutes(&totals["avgSessionMinutes"])
        ),
        format!(
            "- Average messages/session: {}",
            count(&totals["avgMessagesPerSession"])
        ),
        format!(
            "- Model-switching sessions: {}",
            count(&totals["multiModelSessions"])
        ),
        format!("- Rage hits: {}", count(&d["rage"]["total"])),
        String::new(),
    ];
    table(
        &mut lines,
        "## Projects",
        &[
            "Project", "Sessions", "Messages", "Tokens", "Cost", "Duration",
        ],
        array(&d["projects"]).iter().take(10).map(|p| {
            row([
                text(&p["name"]).into(),
                count(&p["sessions"]),
                count(&p["messages"]),
                count(&p["tokens"]),
                money(&p["cost"]),
                minutes(&p["durationMinutes"]),
            ])
        }),
    );
    table(
        &mut lines,
        "## Models",
        &[
            "Model",
            "Sessions",
            "Messages",
            "Tokens",
            "Cost",
            "Avg duration",
            "Tool errors/session",
        ],
        array(&d["models"]).iter().take(10).map(|m| {
            row([
                text(&m["name"]).into(),
                count(&m["sessions"]),
                count(&m["messages"]),
                count(&m["tokens"]),
                money(&m["cost"]),
                minutes(&m["avgSessionMinutes"]),
                count(&m["toolErrorsPerSession"]),
            ])
        }),
    );
    tools(&mut lines, &d["tools"]);
    let query = text(&sessions["query"]);
    let query = if query.is_empty() {
        String::new()
    } else {
        format!(" \"{}\"", escape_markdown(query))
    };
    let heading = format!(
        "## Sessions (page {} of {}, {} matching{query})",
        number(&sessions["page"]) + 1.,
        number(&sessions["pageCount"]),
        count(&sessions["matched"])
    );
    table(
        &mut lines,
        &heading,
        &[
            "Start", "Project", "Messages", "Tokens", "Duration", "Cost", "Models",
        ],
        array(&sessions["rows"]).iter().map(|s| {
            let models = array(&s["models"])
                .iter()
                .map(text)
                .collect::<Vec<_>>()
                .join(", ");
            row([
                text(&s["start"]).into(),
                text(&s["project"]).into(),
                count(&s["messages"]),
                count(&s["tokens"]),
                minutes(&s["durationMinutes"]),
                money(&s["cost"]),
                if models.is_empty() {
                    "—".into()
                } else {
                    models
                },
            ])
        }),
    );
    if let Some(path) = d["reportPath"].as_str().filter(|s| !s.is_empty()) {
        lines.push(format!("Full HTML report: {}", escape_markdown(path)));
    }
    final_text(&lines)
}
