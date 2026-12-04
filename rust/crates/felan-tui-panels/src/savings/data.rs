use serde_json::Value;

use super::{RANGE_IDS, TAB_IDS};
use crate::{
    charts::{decimal_group, rounded_decimal},
    fixed, items, text,
};

use crate::document::{
    bounded_text, count, date, day, instant, list, read_dashboard, shape, signed,
};

const SHARES: &[&str] = &["savedUsd", "decisions", "savedTokens"];
const AMOUNTS: &[&str] = &[
    "savedUsd",
    "baselineUsd",
    "actualUsd",
    "decisions",
    "savedTokens",
];
const CATEGORIES: &[&str] = &[
    "output-optimization",
    "model-routing",
    "context-management",
    "other",
];

pub(super) fn category(s: &str) -> &'static str {
    match s {
        "output-optimization" => "Output optimization",
        "model-routing" => "Model routing",
        "context-management" => "Context management",
        _ => "Other",
    }
}

pub(super) fn format_usd(n: f64) -> String {
    let cents = rounded_decimal(n.abs(), 2);
    format!(
        "{}${}",
        if n < 0.0 && cents != "0" { "-" } else { "" },
        decimal_group(&cents, 2)
    )
}

pub(super) fn format_tokens(n: f64) -> String {
    let abs = n.abs();
    let sign = if n < 0.0 { "-" } else { "" };
    for (floor, suffix) in [(1e9, "B"), (1e6, "M"), (1e3, "K")] {
        if abs >= floor {
            let digits = fixed(abs / floor, 1);
            return format!(
                "{sign}{}{suffix}",
                digits.strip_suffix(".0").unwrap_or(&digits)
            );
        }
    }
    format!("{sign}{abs}")
}

pub(super) fn impact(n: f64) -> String {
    if n == 0.0 {
        "no token change".into()
    } else {
        format!(
            "{} {} tokens",
            format_tokens(n.abs()),
            if n > 0.0 { "fewer" } else { "more" }
        )
    }
}

pub(super) fn dashboard(data: &Value) -> Option<Value> {
    read_dashboard(data, valid)
}

fn valid(d: &Value) -> bool {
    let optional = ["firstDay", "lastDay", "currentSession", "currentProject"];
    let ext = items(&d["extensions"]).len();
    let ses = items(&d["sessions"]).len();
    let prj = items(&d["projects"]).len();
    let range = items(&d["ranges"]);
    shape(
        d,
        &[
            "generatedAt",
            "initialRange",
            "initialTab",
            "extensions",
            "sessions",
            "projects",
            "ranges",
            "diagnostics",
        ],
        &optional,
    ) && instant(text(&d["generatedAt"]))
        && RANGE_IDS.contains(&text(&d["initialRange"]))
        && TAB_IDS.contains(&text(&d["initialTab"]))
        && match (d.get("firstDay"), d.get("lastDay")) {
            (None, None) => true,
            (Some(a), Some(b)) => day(a) && day(b) && text(a) <= text(b),
            _ => false,
        }
        && d.get("currentSession").is_none_or(|v| index(v, ses))
        && d.get("currentProject").is_none_or(|v| index(v, prj))
        && list(&d["extensions"], |r| {
            shape(r, &["id", "label", "category"], &[])
                && string(&r["id"])
                && string(&r["label"])
                && CATEGORIES.contains(&text(&r["category"]))
        })
        && list(&d["projects"], |r| {
            shape(r, &["label"], &[]) && string(&r["label"])
        })
        && list(&d["sessions"], |r| {
            shape(r, &["id", "title", "project", "lastDay", "extensions"], &[])
                && string(&r["id"])
                && string(&r["title"])
                && index(&r["project"], prj)
                && day(&r["lastDay"])
                && list(&r["extensions"], |x| {
                    shares(x, &["extension"]) && index(&x["extension"], ext)
                })
        })
        && list(&d["diagnostics"], string)
        && range.len() == RANGE_IDS.len()
        && range
            .iter()
            .zip(RANGE_IDS)
            .all(|(r, id)| r["id"] == id && view(r, id, ext, ses, prj))
}

fn view(r: &Value, id: &str, ext: usize, ses: usize, prj: usize) -> bool {
    let to = &r["to"];
    let unpriced = &r["unpriced"];
    let trend = &r["trend"];
    let by_day = trend["granularity"] == "day";
    shape(
        r,
        &[
            "id",
            "label",
            "to",
            "totals",
            "unpriced",
            "currentSession",
            "currentProject",
            "categories",
            "extensions",
            "sessions",
            "projects",
            "trend",
            "omittedSessions",
        ],
        &["from"],
    ) && string(&r["label"])
        && day(to)
        && if matches!(id, "session" | "all") {
            r.get("from").is_none()
        } else {
            day(&r["from"]) && text(&r["from"]) <= text(to)
        }
        && ["totals", "currentSession", "currentProject"]
            .iter()
            .all(|key| amount(&r[key], &[]))
        && shape(unpriced, &["decisions", "savedTokens"], &[])
        && count(&unpriced["decisions"])
        && signed(&unpriced["savedTokens"])
        && count(&r["omittedSessions"])
        && shape(trend, &["granularity", "points"], &[])
        && (by_day || trend["granularity"] == "month")
        && list(&trend["points"], |p| {
            amount(p, &["period"])
                && if by_day {
                    day(&p["period"])
                } else {
                    month(&p["period"])
                }
        })
        && items(&trend["points"])
            .windows(2)
            .all(|p| text(&p[0]["period"]) < text(&p[1]["period"]))
        && list(&r["categories"], |c| {
            amount(c, &["category"]) && CATEGORIES.contains(&text(&c["category"]))
        })
        && list(&r["sessions"], |s| {
            shares(s, &["session"]) && index(&s["session"], ses)
        })
        && list(&r["projects"], |p| {
            amount(p, &["project", "sessions"])
                && index(&p["project"], prj)
                && count(&p["sessions"])
        })
        && list(&r["extensions"], |e| {
            amount(e, &["extension", "operations"])
                && index(&e["extension"], ext)
                && list(&e["operations"], |o| {
                    amount(o, &["operation", "basis", "method"])
                        && string(&o["operation"])
                        && string(&o["method"])
                        && matches!(
                            text(&o["basis"]),
                            "observed-comparison" | "estimated-baseline"
                        )
                })
        })
}

fn string(v: &Value) -> bool {
    bounded_text(v, 256)
}
fn index(v: &Value, n: usize) -> bool {
    v.as_f64()
        .is_some_and(|x| (0.0..n as f64).contains(&x) && x.fract() == 0.0)
}
fn money(v: &Value) -> bool {
    v.as_f64().is_some_and(f64::is_finite)
}
fn strict(v: &Value, fields: &[&str], extra: &[&str]) -> bool {
    shape(v, fields, extra) && extra.iter().all(|f| v.get(f).is_some())
}
fn share_fields(v: &Value) -> bool {
    money(&v["savedUsd"]) && count(&v["decisions"]) && signed(&v["savedTokens"])
}
fn shares(v: &Value, extra: &[&str]) -> bool {
    strict(v, SHARES, extra) && share_fields(v)
}
fn amount(v: &Value, extra: &[&str]) -> bool {
    strict(v, AMOUNTS, extra)
        && share_fields(v)
        && ["baselineUsd", "actualUsd"]
            .iter()
            .all(|key| money(&v[key]) && v[key].as_f64().is_some_and(|n| n >= 0.0))
}
fn month(v: &Value) -> bool {
    date(&format!("{}-01", text(v)))
}
