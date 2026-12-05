use std::borrow::Cow;

use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value, json};

use super::Provider;

const LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const COMPAT_OBJECTS: &[&str] = &[
    "openRouterRouting",
    "vercelGatewayRouting",
    "chatTemplateKwargs",
    "chatTemplateArgs",
];

pub(super) fn kind(model: &Value) -> &str {
    match model.get("type") {
        None | Some(Value::Null) => "chat",
        Some(value) => value.as_str().unwrap_or(""),
    }
}

pub(super) fn known_kind(model: &Value) -> bool {
    model.is_object() && matches!(kind(model), "chat" | "image" | "classifier")
}

pub(super) fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn spread(base: &Value, extra: &Value) -> Value {
    Value::Object(
        entries(base)
            .chain(entries(extra))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

fn merge_compat(base: &Value, extra: &Value) -> Value {
    let mut out = spread(base, extra);
    for &key in COMPAT_OBJECTS {
        if base[key].is_object() || extra[key].is_object() {
            out[key] = spread(&base[key], &extra[key]);
        }
    }
    out
}

fn merge_limits(base: &Value, extra: &Value) -> Value {
    let mut out = spread(base, extra);
    if let Some(images) = extra.get("images") {
        let mut merged = spread(&base["images"], images);
        if let Some(resize) = images.get("resize") {
            merged["resize"] = spread(&base["images"]["resize"], resize);
        }
        out["images"] = merged;
    }
    out
}

fn apply_override(model: &mut Value, patch: &Value) {
    for key in [
        "name",
        "reasoning",
        "thinkingLevelMap",
        "input",
        "inputLimits",
        "cost",
        "promptCache",
        "contextWindow",
        "maxTokens",
        "samplingParams",
        "samplingParamsByThinkingLevel",
        "compat",
    ] {
        let Some(extra) = patch.get(key) else {
            continue;
        };
        let base = &model[key];
        model[key] = match key {
            "compat" => merge_compat(base, extra),
            "inputLimits" => merge_limits(base, extra),
            "cost" => Value::Object(
                [
                    "input",
                    "output",
                    "cacheRead",
                    "cacheWrite",
                    "imageOutput",
                    "tiers",
                ]
                .into_iter()
                .filter_map(|k| Some((k.into(), extra.get(k).or_else(|| base.get(k))?.clone())))
                .collect(),
            ),
            "samplingParamsByThinkingLevel" => {
                let mut merged = spread(base, &Value::Null);
                for &level in LEVELS {
                    if let Some(params) = extra.get(level) {
                        merged[level] = spread(&base[level], params);
                    }
                }
                merged
            }
            "thinkingLevelMap" | "promptCache" | "samplingParams" => spread(base, extra),
            _ => extra.clone(),
        };
    }
}

fn model_from_config(
    id: &str,
    config: &Value,
    def: &Value,
    models: &[Value],
) -> Result<Value, String> {
    let chat = || models.iter().filter(|model| kind(model) == "chat");
    let model_id = def["id"].as_str().unwrap_or_default();
    let api = def["api"].as_str().or(config["api"].as_str());
    let defaults = chat()
        .find(|m| m["id"] == model_id)
        .or_else(|| api.and_then(|api| chat().find(|m| m["api"] == api)))
        .or_else(|| chat().find(|m| m["api"] == "openai-completions"))
        .or_else(|| chat().next());
    let api = api.or_else(|| defaults.and_then(|m| m["api"].as_str()))
        .filter(|s| !s.is_empty()).ok_or_else(|| format!(
            "Provider {id}, model {model_id}: no \"api\" specified. Set at provider or model level."
        ))?;
    let base_url = def["baseUrl"]
        .as_str()
        .or(config["baseUrl"].as_str())
        .or_else(|| defaults.and_then(|model| model["baseUrl"].as_str()))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            format!("Provider {id}: \"baseUrl\" is required when defining custom models.")
        })?;
    let mut model = json!({
        "id": model_id, "name": def["name"].as_str().unwrap_or(model_id), "api": api,
        "provider": id, "baseUrl": base_url,
    });
    for (key, fallback) in [
        ("reasoning", json!(false)),
        ("thinkingLevelMap", Value::Null),
        ("input", json!(["text"])),
        ("inputLimits", Value::Null),
        (
            "cost",
            json!({"input":0,"output":0,"cacheRead":0,"cacheWrite":0}),
        ),
        ("promptCache", Value::Null),
        ("contextWindow", json!(128000)),
        ("maxTokens", json!(16384)),
        ("samplingParams", Value::Null),
        ("samplingParamsByThinkingLevel", Value::Null),
    ] {
        model[key] = def.get(key).cloned().unwrap_or(fallback);
    }
    model["compat"] = def.get("compat").map_or_else(
        || config["compat"].clone(),
        |extra| merge_compat(&config["compat"], extra),
    );
    Ok(model)
}

pub(super) fn models(
    id: &str,
    mut models: Vec<Value>,
    config: &Value,
) -> Result<Vec<Value>, String> {
    if config.get("oauth").is_some() && config.get("baseUrl").is_none() {
        return Err(format!(
            "Provider {id}: \"baseUrl\" is required when \"oauth\" is set."
        ));
    }
    if ![
        "baseUrl",
        "headers",
        "compat",
        "apiKey",
        "oauth",
        "authHeader",
    ]
    .iter()
    .any(|key| config.get(key).is_some())
        && config["models"].as_array().is_none_or(Vec::is_empty)
        && config["modelOverrides"]
            .as_object()
            .is_none_or(Map::is_empty)
    {
        return Err(format!(
            "Provider {id}: must specify \"baseUrl\", \"headers\", \"compat\", \"modelOverrides\", or \"models\"."
        ));
    }
    for model in &mut models {
        if config["oauth"] != "radius"
            && let Some(base_url) = config.get("baseUrl")
        {
            model["baseUrl"] = base_url.clone();
        }
        if let Some(extra) = config.get("compat") {
            match kind(model) {
                "chat" => model["compat"] = merge_compat(&model["compat"], extra),
                "classifier" => model["compat"] = spread(&model["compat"], extra),
                _ => {}
            }
        }
    }
    let mut custom_ids = IndexSet::new();
    for def in config["models"].as_array().into_iter().flatten() {
        if let Some(id) = def["id"].as_str() {
            custom_ids.insert(id);
        }
        let replacement = model_from_config(id, config, def, &models)?;
        if let Some(current) = models
            .iter_mut()
            .find(|m| kind(m) == "chat" && m["id"] == def["id"])
        {
            *current = replacement;
        } else {
            models.push(replacement);
        }
    }
    for model in models.iter_mut().filter(|m| kind(m) == "chat") {
        let model_id = model["id"].as_str().unwrap_or_default();
        let custom = custom_ids.contains(model_id);
        if let Some(override_) = config["modelOverrides"].get(model_id) {
            if model.get("compat").is_none() && override_.get("compat").is_some() {
                model["compat"] = Value::Null;
            }
            apply_override(model, override_);
        }
        // Pi assigns optional properties before applying overrides and leaves undefined values out of the JSON.
        if custom && let Some(fields) = model.as_object_mut() {
            fields.retain(|_, value| !value.is_null());
        }
        felan_json::order_keys(model);
    }
    Ok(models)
}

pub(super) fn provider(
    id: &str,
    base: Option<&Provider>,
    config: &Value,
) -> Result<Provider, String> {
    let models = models(
        id,
        base.map_or_else(Vec::new, |p| p.models.to_vec()),
        config,
    )?;
    let inherited = base.map_or(&Value::Null, |p| p.definition.as_ref());
    let mut definition = json!({
        "id": id, "name": config["name"].as_str().or(inherited["name"].as_str()).unwrap_or(id),
    });
    if let Some(base_url) = config.get("baseUrl").or_else(|| inherited.get("baseUrl")) {
        definition["baseUrl"] = base_url.clone();
    }
    if let Some(headers) = inherited.get("headers") {
        definition["headers"] = headers.clone();
    }
    let mut auth = Map::new();
    if let Some(method) = inherited["auth"].get("apiKey") {
        auth.insert("apiKey".into(), method.clone());
    } else if config.get("apiKey").is_some() || inherited["auth"].get("oauth").is_none() {
        auth.insert("apiKey".into(), json!({"name":"API key"}));
    }
    if let Some(method) = inherited["auth"].get("oauth") {
        auth.insert("oauth".into(), method.clone());
    }
    definition["auth"] = Value::Object(auth);
    Ok(Provider {
        definition: Cow::Owned(definition),
        models: Cow::Owned(models),
        ambient_auth_provider: base.and_then(|base| base.ambient_auth_provider),
        composed: true,
        chat: IndexMap::new(),
    })
}
