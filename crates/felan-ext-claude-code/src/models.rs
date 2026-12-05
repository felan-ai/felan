use felan_extension::config::Config;
use felan_models::Model;
use serde_json::Value;
use std::{
    collections::HashSet,
    sync::{LazyLock, Mutex},
};

struct Catalog {
    models: Vec<Model>,
    native: HashSet<String>,
}
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let v = felan_json::parse(include_str!("catalog.json")).expect("built-in Claude catalog");
    Catalog {
        models: serde_json::from_value(v["models"].clone()).expect("typed Claude models"),
        native: serde_json::from_value(v["midEffort"].clone()).expect("catalog effort ids"),
    }
});
static INACTIVE: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
pub fn report_effort(id: &str, active: bool) {
    let mut set = INACTIVE.lock().unwrap();
    if active {
        set.remove(id);
    } else {
        set.insert(id.into());
    }
}
pub fn native(model: &Model) -> bool {
    model.provider == "claude-code"
        && model.reasoning
        && CATALOG.native.contains(&model.id)
        && !INACTIVE.lock().unwrap().contains(&model.id)
}
fn one_m(id: &str, c: &Config) -> bool {
    if c.get("forceTwoHundredK")
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.iter().any(|v| v == id))
    {
        return false;
    }
    let extra = c.get("longContextExtraUsage") == Some(&Value::Bool(true));
    match id {
        "claude-fable-5" | "claude-fable-5-1" | "claude-fable-5-2" | "claude-opus-5-5"
        | "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-sonnet-5"
        | "claude-sonnet-5-5" | "claude-haiku-5-5" => true,
        "claude-opus-4-6" => extra || c.get("plan").and_then(Value::as_str) == Some("max"),
        "claude-sonnet-4-6" => extra,
        _ => false,
    }
}
pub fn cli_id(id: &str, c: &Config) -> String {
    if one_m(id, c) {
        format!("{id}[1m]")
    } else {
        id.into()
    }
}
pub fn selected(c: &Config, offered: Option<&[Value]>) -> Vec<Model> {
    let ids: Option<HashSet<&str>> = offered.map(|rows| {
        rows.iter()
            .filter_map(|row| row["resolvedModel"].as_str().or(row["value"].as_str()))
            .map(|id| {
                let id = id
                    .strip_suffix("[1m]")
                    .or_else(|| id.strip_suffix("[1M]"))
                    .unwrap_or(id);
                id.rsplit_once('-')
                    .filter(|(_, date)| {
                        date.len() == 8
                            && date.starts_with("20")
                            && date.bytes().all(|c| c.is_ascii_digit())
                    })
                    .map(|(id, _)| id)
                    .unwrap_or(id)
            })
            .collect()
    });
    CATALOG
        .models
        .iter()
        .filter(|m| ids.as_ref().is_none_or(|ids| ids.contains(m.id.as_str())))
        .cloned()
        .map(|mut m| {
            if one_m(&m.id, c) {
                m.context_window = 1_000_000.;
                if !m
                    .name
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .any(|w| w.eq_ignore_ascii_case("1m"))
                {
                    m.name.push_str(" 1M");
                }
            } else {
                m.context_window = 200_000.;
            }
            m
        })
        .collect()
}
pub fn effort<'a>(model: &'a Model, reasoning: Option<&'a str>) -> Option<&'a str> {
    let level = reasoning?;
    if let Some(mapped) = model.thinking_level_map.as_ref().and_then(|m| m.get(level)) {
        return mapped
            .as_deref()
            .filter(|v| matches!(*v, "low" | "medium" | "high" | "xhigh" | "max"));
    }
    match level {
        "low" | "minimal" => Some("low"),
        "medium" | "high" => Some(level),
        "max" | "xhigh" => Some("max"),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_model_policy() {
        let policy = felan_json::parse(include_str!("../tests/model-policy.json")).unwrap();
        for row in policy["cli"].as_array().unwrap() {
            assert_eq!(
                cli_id(
                    row["id"].as_str().unwrap(),
                    row["settings"].as_object().unwrap()
                ),
                row["result"]
            );
        }
        for row in policy["levels"].as_array().unwrap() {
            let model = CATALOG.models.iter().find(|m| row["id"] == m.id).unwrap();
            assert_eq!(
                serde_json::json!(effort(model, row["level"].as_str())),
                row["effort"],
                "{row}"
            );
            assert_eq!(native(model), row["native"], "{row}");
        }
    }
    #[test]
    fn offered_models_and_plan_policy() {
        for row in felan_json::parse(include_str!("../tests/provider-cases.json"))
            .unwrap()
            .as_array()
            .unwrap()
        {
            let actual = selected(
                row["settings"].as_object().unwrap(),
                Some(row["offered"].as_array().unwrap()),
            );
            let expected: Vec<Model> = serde_json::from_value(row["models"].clone()).unwrap();
            assert_eq!(actual, expected);
        }
    }
}
