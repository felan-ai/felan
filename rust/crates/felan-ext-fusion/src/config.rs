use crate::review::string;
use felan_extension::config::*;
use serde_json::Value;
use std::{collections::HashSet, sync::Arc};
pub(super) fn validate(k: &str, v: &Value) -> Option<String> {
    let reference = |s: &str| {
        s.trim().split_once('/').is_some_and(|(p, id)| {
            !p.is_empty()
                && !p.chars().any(char::is_whitespace)
                && !id.is_empty()
                && !id.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
        })
    };
    if k == "participants" {
        let Some(a) = v
            .as_array()
            .filter(|a| a.len() <= 8 && a.iter().all(Value::is_string))
        else {
            return Some(
                "Participant models must be an array of at most eight provider/model references."
                    .into(),
            );
        };
        if a.iter().map(string).collect::<HashSet<_>>().len() != a.len() {
            return Some("Participant models must be unique.".into());
        }
        return (!a.iter().all(|v| reference(string(v))))
            .then(|| "Each participant must use provider/model format.".into());
    }
    if k == "fusionModel" {
        return (v != "inherit" && !reference(string(v)))
            .then(|| "Fusion model must be inherit or use provider/model format.".into());
    }
    let (a, b) = match k {
        "concurrency" => (1, 8),
        "timeoutSeconds" => (10, 600),
        "maxOutputChars" => (1000, 50000),
        _ => return None,
    };
    (!v.as_f64()
        .is_some_and(|n| n.fract() == 0. && n >= a as f64 && n <= b as f64))
    .then(|| format!("Value must be an integer between {a} and {b}."))
}
pub(super) fn definition() -> ConfigDefinition {
    let s = felan_json::parse(include_str!("config.json")).expect("Fusion schema");
    ConfigDefinition {
        id: string(&s["id"]).into(),
        title: string(&s["title"]).into(),
        fields: s["fields"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, f)| {
                let kind = match string(&f["type"]) {
                    "json" => FieldType::Json,
                    "number" => FieldType::Number,
                    _ => FieldType::String,
                };
                let mut field =
                    ConfigField::new(kind, f["default"].clone(), string(&f["description"]));
                field.label = f["label"].as_str().map(String::from);
                field.values = f["values"]
                    .as_array()
                    .map(|a| a.iter().map(|v| string(v).into()).collect());
                let key = k.clone();
                field.validate = Some(Arc::new(move |v| validate(&key, v)));
                (k.clone(), field)
            })
            .collect(),
    }
}
