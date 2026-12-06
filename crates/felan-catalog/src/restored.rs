use std::borrow::Cow;

use indexmap::IndexMap;
use serde_json::Value;

/// Applies a decoded models-store entry without contacting the provider.
pub fn restored_models<'a>(
    provider: &str,
    baseline: &'a [Value],
    stored: Option<&'a Value>,
    local_generated_at: Option<u64>,
) -> Vec<Cow<'a, Value>> {
    let Some(entry) = stored else {
        return baseline.iter().map(Cow::Borrowed).collect();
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
            .map(Cow::Borrowed)
            .collect(),
        "openrouter" => {
            let personal: Vec<_> = stored_models.collect();
            if personal.is_empty() {
                baseline.iter().map(Cow::Borrowed).collect()
            } else {
                let migrate = needs_openrouter_image_migration(personal.iter().copied());
                personal
                    .into_iter()
                    .map(|model| {
                        if migrate && model["api"] == "openrouter-images" {
                            let mut model = model.clone();
                            relabel_openrouter_image(&mut model);
                            Cow::Owned(model)
                        } else {
                            Cow::Borrowed(model)
                        }
                    })
                    .collect()
            }
        }
        _ => {
            if local_generated_at.is_some_and(|local| {
                entry["lastModified"]
                    .as_f64()
                    .is_none_or(|t| t <= local as f64)
            }) {
                return baseline.iter().map(Cow::Borrowed).collect();
            }
            let mut merged = IndexMap::new();
            for model in baseline.iter().chain(stored_models) {
                merged.insert((kind(model), model["id"].as_str()), model);
            }
            merged.into_values().map(Cow::Borrowed).collect()
        }
    }
}

pub(crate) fn needs_openrouter_image_migration<'a>(
    models: impl IntoIterator<Item = &'a Value>,
) -> bool {
    let mut has_old_api = false;
    for model in models {
        match model["api"].as_str() {
            Some("openrouter-chat-images") => return false,
            Some("openrouter-images") => has_old_api = true,
            _ => {}
        }
    }
    has_old_api
}

pub(crate) fn relabel_openrouter_image(model: &mut Value) {
    if model["api"] == "openrouter-images" {
        model["api"] = "openrouter-chat-images".into();
    }
}
