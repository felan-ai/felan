use crate::{
    PROVIDER_ID,
    contracts::{EFFORTS, js_space},
};
use felan_models::Model;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Row {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Entry {
    pub id: String,
    pub name: String,
    pub tiers: IndexMap<String, String>,
}

pub(crate) fn group(rows: Vec<Row>) -> Vec<Entry> {
    let mut families = HashMap::<_, IndexMap<_, _>>::new();
    let candidates: Vec<_> = rows
        .iter()
        .map(|row| {
            let (family, tier) = row.id.rsplit_once('-')?;
            if !EFFORTS.contains(&tier) {
                return None;
            }
            families
                .entry(family)
                .or_default()
                .insert(tier.into(), row.id.clone());
            Some(family)
        })
        .collect();
    let mut emitted = HashSet::new();
    rows.iter()
        .zip(candidates)
        .filter_map(|(row, family)| {
            if let Some(family) = family
                && families[family].len() >= 2
            {
                if !emitted.insert(family) {
                    return None;
                }
                let stripped = row
                    .name
                    .trim_end_matches(js_space)
                    .strip_suffix(')')
                    .and_then(|name| name.rsplit_once('('))
                    .filter(|(_, tier)| EFFORTS.iter().any(|e| e.eq_ignore_ascii_case(tier)))
                    .map_or(row.name.as_str(), |(name, _)| {
                        name.trim_end_matches(js_space)
                    });
                Some(Entry {
                    id: family.into(),
                    name: stripped.into(),
                    tiers: families[family].clone(),
                })
            } else {
                Some(Entry {
                    id: row.id.clone(),
                    name: row.name.clone(),
                    tiers: IndexMap::new(),
                })
            }
        })
        .collect()
}

pub(crate) fn agy_model_id<'a>(entry: &'a Entry, level: Option<&str>) -> &'a str {
    let requested = EFFORTS.iter().position(|tier| Some(*tier) == level);
    requested
        .and_then(|index| {
            EFFORTS[..=index]
                .iter()
                .rev()
                .find_map(|tier| entry.tiers.get(*tier))
        })
        .or_else(|| EFFORTS.iter().find_map(|tier| entry.tiers.get(*tier)))
        .map_or(&entry.id, String::as_str)
}

pub(crate) fn to_models(entries: &[Entry], context: Option<f64>) -> Vec<Model> {
    entries
        .iter()
        .map(|entry| {
            let highest = EFFORTS
                .iter()
                .rposition(|tier| entry.tiers.contains_key(*tier));
            Model {
                rank: None,
                label: None,
                id: entry.id.clone(),
                name: entry.name.clone(),
                provider: PROVIDER_ID.into(),
                api: PROVIDER_ID.into(),
                base_url: PROVIDER_ID.into(),
                reasoning: highest.is_some(),
                thinking_level_map: highest.map(|highest| {
                    EFFORTS
                        .iter()
                        .enumerate()
                        .filter_map(|(i, tier)| {
                            if entry.tiers.contains_key(*tier) {
                                Some(((*tier).into(), Some((*tier).into())))
                            } else if i > highest {
                                Some(((*tier).into(), None))
                            } else {
                                None
                            }
                        })
                        .collect()
                }),
                input: vec!["text".into()],
                input_limits: None,
                cost: Default::default(),
                prompt_cache: None,
                context_window: context.unwrap_or(if entry.id.starts_with("gemini-") {
                    1_000_000.0
                } else {
                    200_000.0
                }),
                max_tokens: 65_536.0,
                sampling_params: None,
                sampling_params_by_thinking_level: None,
                headers: None,
                compat: None,
                r#type: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::settings;
    use serde_json::{Value, json};

    #[test]
    fn original_settings_and_models() {
        let fixture = felan_json::parse(include_str!("../cases/models.json")).unwrap();
        for case in fixture.as_array().unwrap() {
            let name = &case["name"];
            if let Some(expected) = case.get("settings") {
                let got = match settings(case["input"].as_object().unwrap()) {
                    Ok(s) => {
                        let mut v = json!({"enabled": s.enabled});
                        if let Some(path) = s.path {
                            v["pathToAgyExecutable"] = json!(path);
                        }
                        if let Some(window) = s.context_window {
                            v["contextWindow"] = json!(window);
                        }
                        json!({"value": v})
                    }
                    Err(error) => json!({"error": error}),
                };
                assert_eq!(
                    felan_json::to_string(&got),
                    felan_json::to_string(expected),
                    "{name}"
                );
            } else {
                let entries = group(serde_json::from_value(case["input"].clone()).unwrap());
                assert_eq!(
                    felan_json::to_string(&json!(entries)),
                    felan_json::to_string(&case["entries"]),
                    "{name}"
                );
                let models = to_models(&entries, case["options"]["contextWindow"].as_f64());
                let expected = case["models"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| {
                        let mut m = m.clone();
                        for key in ["provider", "api", "baseUrl"] {
                            m[key] = json!(PROVIDER_ID);
                        }
                        serde_json::from_value::<Model>(m).unwrap()
                    })
                    .collect::<Vec<_>>();
                assert_eq!(models, expected, "{name}");
                let levels = case["levels"].as_array().unwrap();
                let selected: Vec<_> = entries
                    .iter()
                    .map(|entry| {
                        levels
                            .iter()
                            .map(|level| agy_model_id(entry, Value::as_str(level)))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                assert_eq!(json!(selected), case["selected"], "{name}");
            }
        }
    }
}
