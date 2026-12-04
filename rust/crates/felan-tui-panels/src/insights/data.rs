use serde_json::Value;

use crate::{
    document::{bounded_text, count, day, instant, list, read_dashboard, shape},
    items, number as num, text,
};

pub(super) fn dashboard(data: &Value) -> Option<Value> {
    read_dashboard(data, valid)
}

fn valid(d: &Value) -> bool {
    let range = &d["range"];
    let totals = &d["totals"];
    let rage = &d["rage"];
    let daily = &d["daily"];
    shape(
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
        &["notice", "reportPath"],
    ) && instant(text(&d["generatedAt"]))
        && count(&d["loadedSessions"])
        && d.get("reportPath").is_none_or(|v| bounded_text(v, 4096))
        && d.get("notice").is_none_or(|v| {
            shape(v, &["level", "text"], &[])
                && matches!(text(&v["level"]), "info" | "warning")
                && bounded_text(&v["text"], 1024)
        })
        && shape(range, &["id", "label", "to"], &["from"])
        && range_id(text(&range["id"]))
        && bounded_text(&range["label"], 256)
        && instant(text(&range["to"]))
        && range.get("from").is_none_or(|v| instant(text(v)))
        && row(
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
        )
        && list(daily, |v| {
            row(v, &["date"], &["sessions", "messages"], &["tokens", "cost"]) && day(&v["date"])
        })
        && items(daily)
            .windows(2)
            .all(|v| text(&v[0]["date"]) < text(&v[1]["date"]))
        && hourly(&d["hourly"])
        && list(&d["models"], |v| {
            row(
                v,
                &["name"],
                &["sessions", "messages"],
                &[
                    "tokens",
                    "cost",
                    "avgSessionMinutes",
                    "toolErrorsPerSession",
                ],
            )
        })
        && list(&d["projects"], |v| {
            row(
                v,
                &["name"],
                &["sessions", "messages"],
                &["tokens", "cost", "durationMinutes"],
            )
        })
        && shape(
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
        )
        && count(&rage["total"])
        && count(&rage["messagesWithSwears"])
        && hourly(&rage["byHour"])
        && [
            &d["tools"],
            &d["thinkingLevels"],
            &d["stopReasons"],
            &rage["byModel"],
            &rage["byProject"],
        ]
        .iter()
        .all(|v| list(v, |x| row(x, &["name"], &["count"], &[])))
        && list(&rage["topWords"], |v| {
            row(v, &["word", "group"], &["count"], &[])
        })
        && page(
            &d["sessions"],
            num(&totals["sessions"]),
            num(&d["loadedSessions"]),
        )
}

fn page(p: &Value, total: f64, loaded: f64) -> bool {
    let matched = num(&p["matched"]);
    let pages = num(&p["pageCount"]);
    let page = num(&p["page"]);
    shape(p, &["query", "page", "pageCount", "matched", "rows"], &[])
        && bounded_text(&p["query"], 1024)
        && ["page", "pageCount", "matched"]
            .iter()
            .all(|key| count(&p[key]))
        && total <= loaded
        && matched <= total
        && pages == (matched / 40.0).ceil().max(1.0)
        && page < pages
        && items(&p["rows"]).len() as f64 == (matched - page * 40.0).min(40.0)
        && list(&p["rows"], |r| {
            shape(
                r,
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
            ) && instant(text(&r["start"]))
                && bounded_text(&r["project"], 256)
                && count(&r["messages"])
                && ["tokens", "durationMinutes", "cost"]
                    .iter()
                    .all(|key| amount(&r[key]))
                && list(&r["models"], |v| bounded_text(v, 256))
        })
}

fn range_id(id: &str) -> bool {
    id == "all"
        || id.strip_suffix('d').is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 8
                && !s.starts_with('0')
                && s.bytes().all(|b| b.is_ascii_digit())
        })
}

fn hourly(v: &Value) -> bool {
    items(v).len() == 24 && list(v, count)
}
fn amount(v: &Value) -> bool {
    v.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0)
}
fn row(r: &Value, names: &[&str], counts: &[&str], amounts: &[&str]) -> bool {
    r.as_object()
        .is_some_and(|r| r.len() == names.len() + counts.len() + amounts.len())
        && names.iter().all(|key| bounded_text(&r[key], 256))
        && counts.iter().all(|key| count(&r[key]))
        && amounts.iter().all(|key| amount(&r[key]))
}
