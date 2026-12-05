use indexmap::IndexMap;
use serde_json::Value;

/// Applies a decoded models-store entry without contacting the provider.
pub fn restored_models<'a>(
    provider: &str,
    baseline: &'a [Value],
    stored: Option<&'a Value>,
    local_generated_at: Option<u64>,
) -> Vec<&'a Value> {
    let Some(entry) = stored else {
        return baseline.iter().collect();
    };
    let kind = |model: &'a Value| model["type"].as_str().unwrap_or("chat");
    let stored_models = entry["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["provider"] == provider);
    match provider {
        "radius" => stored_models
            .filter(|m| matches!(kind(m), "chat" | "image" | "classifier"))
            .collect(),
        "openrouter" => {
            let personal: Vec<_> = stored_models.collect();
            if personal.is_empty() {
                baseline.iter().collect()
            } else {
                personal
            }
        }
        _ => {
            if local_generated_at.is_some_and(|local| {
                entry["lastModified"]
                    .as_f64()
                    .is_none_or(|t| t <= local as f64)
            }) {
                return baseline.iter().collect();
            }
            let mut merged = IndexMap::new();
            for model in baseline.iter().chain(stored_models) {
                merged.insert((kind(model), model["id"].as_str()), model);
            }
            merged.into_values().collect()
        }
    }
}
