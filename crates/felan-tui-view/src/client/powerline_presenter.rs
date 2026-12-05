use std::collections::HashSet;

use felan_client::ui::status_text;
use felan_protocol::wire::parse_ui_presentation;
use serde::Serialize;
use serde_json::{Value, json};

use crate::transcript::{items, string};

pub fn process_status(processes: &[Value]) -> Option<String> {
    let running = processes
        .iter()
        .filter(|process| process["kind"] != "foreground" && process["state"] == "running")
        .count();
    (running != 0).then(|| {
        format!(
            "● {running} {}",
            if running == 1 { "process" } else { "processes" }
        )
    })
}

pub fn is_powerline_presentation(item: &Value) -> bool {
    matches!(item["kind"].as_str(), Some("status" | "view"))
        && item["hint"]["id"] == "felan.powerline"
        && item["hint"]["version"] == "3.0.0"
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PowerlineSegment {
    pub name: String,
    pub color_key: String,
    pub values: Value,
}

const NAMES: [&str; 8] = [
    "directory",
    "git",
    "model",
    "session",
    "subscription",
    "savings",
    "context",
    "version",
];
const COLORS: [&str; 8] = [
    "status",
    "warning",
    "critical",
    "muted",
    "extensionStatus1",
    "extensionStatus2",
    "extensionStatus3",
    "extensionStatus4",
];

pub fn powerline_view_data(
    presentation: &[Value],
) -> Result<Option<Vec<PowerlineSegment>>, String> {
    let mut segments = Vec::new();
    let mut found = false;
    for view in presentation
        .iter()
        .filter(|item| item["kind"] == "view" && is_powerline_presentation(item))
    {
        found = true;
        let validated = parse_ui_presentation(view).map_err(|error| error.to_string())?;
        for item in items(&validated["items"]) {
            let values = &item["values"];
            let data = values["data"]
                .as_str()
                .ok_or("Invalid Powerline view row.")?;
            let segment = PowerlineSegment {
                name: string(&values["segment"]).into(),
                color_key: string(&values["color"]).into(),
                values: felan_json::parse(data).map_err(|error| error.to_string())?,
            };
            segments.push(segment);
        }
    }
    if !found {
        return Ok(None);
    }
    let encoded =
        felan_json::serialize(&json!({"segments": segments})).map_err(|error| error.to_string())?;
    if segments.len() > 8 || encoded.len() > 65_536 {
        return Err("Invalid powerline data.".into());
    }
    let mut names = HashSet::new();
    for segment in &segments {
        let color = segment.color_key.as_str();
        if !names.insert(&segment.name)
            || !NAMES.contains(&segment.name.as_str())
            || (!NAMES.contains(&color) && !COLORS.contains(&color))
            || felan_json::to_string(&segment.values).len() > 8192
            || !valid(&segment.name, &segment.values)
        {
            return Err("Invalid powerline segment.".into());
        }
    }
    Ok(Some(segments))
}

type Check = fn(&Value) -> bool;
fn shape(value: &Value, required: &[(&str, Check)], optional: &[(&str, Check)]) -> bool {
    let Some(value) = value.as_object() else {
        return false;
    };
    required
        .iter()
        .all(|(key, valid)| value.get(*key).is_some_and(valid))
        && value.iter().all(|(key, value)| {
            required.iter().any(|(required, _)| required == key)
                || optional
                    .iter()
                    .find(|(optional, _)| optional == key)
                    .is_some_and(|(_, valid)| valid(value))
        })
}
fn text(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.len() <= 8192 && !s.chars().any(char::is_control))
}
fn number(value: &Value) -> bool {
    value
        .as_f64()
        .is_some_and(|n| n.is_finite() && n.abs() <= 9_007_199_254_740_991.)
}
fn count(value: &Value) -> bool {
    number(value) && value.as_f64().is_some_and(|n| n.trunc() == n && n >= 0.)
}

fn valid(name: &str, value: &Value) -> bool {
    let bool = Value::is_boolean;
    match name {
        "directory" => shape(value, &[("cwd", text)], &[]),
        "git" => shape(
            value,
            &[],
            &[
                ("branch", text),
                ("sha", text),
                ("dirty", bool),
                ("changedFiles", count),
                ("tag", text),
                ("timeSinceCommit", text),
                ("stashCount", count),
                ("repoName", text),
                ("upstream", |v| {
                    shape(v, &[("ahead", count), ("behind", count)], &[("name", text)])
                }),
            ],
        ),
        "model" => shape(
            value,
            &[
                ("id", text),
                ("provider", text),
                ("reasoning", bool),
                ("providerCount", count),
            ],
            &[("thinkingLevel", text)],
        ),
        "session" => shape(
            value,
            &[
                ("input", count),
                ("output", count),
                ("cacheRead", count),
                ("cacheWrite", count),
                ("cost", number),
            ],
            &[],
        ),
        "subscription" => shape(
            value,
            &[
                ("loading", bool),
                ("windows", |v| {
                    v.as_array().is_some_and(|items| {
                        items.len() <= 8
                            && items.iter().all(|v| {
                                shape(
                                    v,
                                    &[("label", text), ("usedPercent", number)],
                                    &[("resetDescription", text), ("resetAt", text)],
                                )
                            })
                    })
                }),
            ],
            &[
                ("provider", |v| {
                    matches!(v.as_str(), Some("openai" | "codex" | "anthropic" | "xai"))
                }),
                ("error", |v| {
                    shape(
                        v,
                        &[("code", |v| {
                            matches!(
                                v.as_str(),
                                Some(
                                    "NO_CREDENTIALS"
                                        | "COMPANION_UNAVAILABLE"
                                        | "FETCH_FAILED"
                                        | "HTTP_ERROR"
                                )
                            )
                        })],
                        &[("httpStatus", count)],
                    )
                }),
            ],
        ),
        "savings" => shape(
            value,
            &[("loading", bool), ("periodDays", count)],
            &[("result", |v| {
                shape(
                    v,
                    &[
                        ("savedCostUsd", number),
                        ("hasUnpricedMeasurements", Value::is_boolean),
                    ],
                    &[],
                )
            })],
        ),
        "context" => shape(
            value,
            &[
                ("tokens", |v| v.is_null() || count(v)),
                ("percent", |v| v.is_null() || number(v)),
                ("contextWindow", count),
            ],
            &[],
        ),
        "version" => shape(value, &[("version", text)], &[]),
        _ => false,
    }
}

pub struct PowerlineInputs {
    pub segments: Vec<PowerlineSegment>,
    pub statuses: Vec<String>,
}

pub fn powerline_inputs(
    presentation: &[Value],
    processes: &[Value],
    version: &str,
) -> Result<Option<PowerlineInputs>, String> {
    let Some(mut segments) = powerline_view_data(presentation)? else {
        return Ok(None);
    };
    let mut status: Vec<_> = presentation
        .iter()
        .filter(|item| {
            item["kind"] == "status" && item["id"] != "working" && !is_powerline_presentation(item)
        })
        .collect();
    let collator = icu_collator::Collator::try_new(Default::default(), Default::default()).ok();
    status.sort_by(|left, right| {
        let left = string(&left["key"]);
        let right = string(&right["key"]);
        collator
            .as_ref()
            .map_or_else(|| left.cmp(right), |collator| collator.compare(left, right))
    });
    let mut statuses: Vec<_> = status.into_iter().map(status_text).collect();
    statuses.extend(process_status(processes));
    segments.retain(|segment| segment.name != "version");
    segments.push(PowerlineSegment {
        name: "version".into(),
        color_key: "version".into(),
        values: json!({"version": version}),
    });
    Ok(Some(PowerlineInputs { segments, statuses }))
}
