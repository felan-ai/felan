use felan_extension::Result;
use serde_json::Value;
use std::collections::HashSet;

const NAMES: &[&str] = &[
    "directory",
    "git",
    "model",
    "session",
    "subscription",
    "savings",
    "context",
    "version",
];
const COLORS: &[&str] = &[
    "status",
    "warning",
    "critical",
    "muted",
    "extensionStatus1",
    "extensionStatus2",
    "extensionStatus3",
    "extensionStatus4",
];
type Rule = fn(&Value) -> bool;
fn shape(v: &Value, fields: &[(&str, Rule)]) -> bool {
    let Some(obj) = v.as_object() else {
        return false;
    };
    obj.keys()
        .all(|k| fields.iter().any(|(f, _)| f.trim_end_matches('?') == k))
        && fields.iter().all(|(f, rule)| {
            obj.get(f.trim_end_matches('?'))
                .map_or(f.ends_with('?'), rule)
        })
}
fn text(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| s.len() <= 8192 && !s.contains(char::is_control))
}
fn number(v: &Value) -> bool {
    v.as_f64()
        .is_some_and(|n| n.abs() <= 9_007_199_254_740_991.)
}
fn count(v: &Value) -> bool {
    number(v) && v.as_f64().is_some_and(|n| n >= 0. && n.fract() == 0.)
}
fn valid(name: &str, v: &Value) -> bool {
    match name {
        "directory" => shape(v, &[("cwd", text)]),
        "version" => shape(v, &[("version", text)]),
        "model" => shape(
            v,
            &[
                ("id", text),
                ("provider", text),
                ("reasoning", Value::is_boolean),
                ("thinkingLevel?", text),
                ("providerCount", count),
            ],
        ),
        "session" => shape(
            v,
            &[
                ("input", count),
                ("output", count),
                ("cacheRead", count),
                ("cacheWrite", count),
                ("cost", number),
            ],
        ),
        "git" => shape(
            v,
            &[
                ("branch?", text),
                ("sha?", text),
                ("dirty?", Value::is_boolean),
                ("changedFiles?", count),
                ("tag?", text),
                ("timeSinceCommit?", text),
                ("stashCount?", count),
                ("repoName?", text),
                ("upstream?", |u| {
                    shape(u, &[("name?", text), ("ahead", count), ("behind", count)])
                }),
            ],
        ),
        "context" => shape(
            v,
            &[
                ("tokens", |v| v.is_null() || count(v)),
                ("percent", |v| v.is_null() || number(v)),
                ("contextWindow", count),
            ],
        ),
        "subscription" => shape(
            v,
            &[
                ("loading", Value::is_boolean),
                ("provider?", |p| {
                    matches!(p.as_str(), Some("openai" | "codex" | "anthropic" | "xai"))
                }),
                ("windows", |w| {
                    w.as_array().is_some_and(|a| {
                        a.len() <= 8
                            && a.iter().all(|w| {
                                shape(
                                    w,
                                    &[
                                        ("label", text),
                                        ("usedPercent", number),
                                        ("resetDescription?", text),
                                        ("resetAt?", text),
                                    ],
                                )
                            })
                    })
                }),
                ("error?", |e| {
                    shape(
                        e,
                        &[
                            ("code", |v| {
                                matches!(
                                    v.as_str(),
                                    Some(
                                        "NO_CREDENTIALS"
                                            | "FETCH_FAILED"
                                            | "HTTP_ERROR"
                                            | "COMPANION_UNAVAILABLE"
                                    )
                                )
                            }),
                            ("httpStatus?", count),
                        ],
                    )
                }),
            ],
        ),
        "savings" => shape(
            v,
            &[
                ("loading", Value::is_boolean),
                ("periodDays", count),
                ("result?", |v| {
                    shape(
                        v,
                        &[
                            ("savedCostUsd", number),
                            ("hasUnpricedMeasurements", Value::is_boolean),
                        ],
                    )
                }),
            ],
        ),
        _ => false,
    }
}
pub(crate) fn validate(data: &Value) -> Result<()> {
    if !shape(
        data,
        &[("segments", |v| v.as_array().is_some_and(|a| a.len() <= 8))],
    ) || felan_json::to_string(data).len() > 65_536
    {
        return Err("Invalid powerline data.".into());
    }
    let mut names = HashSet::new();
    for s in data["segments"].as_array().unwrap() {
        let name = s["name"].as_str().unwrap_or("");
        let color = s["colorKey"].as_str().unwrap_or("");
        let v = &s["values"];
        if !s.as_object().is_some_and(|o| o.len() == 3)
            || !names.insert(name)
            || !NAMES.contains(&name)
            || !(NAMES.contains(&color) || COLORS.contains(&color))
            || felan_json::to_string(v).len() > 8192
            || !valid(name, v)
        {
            return Err("Invalid powerline segment.".into());
        }
    }
    Ok(())
}
