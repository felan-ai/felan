use felan_extension::{
    ExecutionContribution, Result,
    config::{Config, ConfigDefinition, ConfigField, FieldType},
};
use felan_models::Model;
use felan_models_responses::ResponsesOptions;
use serde_json::{Value, json};
use std::sync::LazyLock;

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("config.json")).expect("recorded Codex configuration")
});

pub(crate) fn definition() -> ConfigDefinition {
    ConfigDefinition {
        id: string(&SCHEMA["id"]).into(),
        title: string(&SCHEMA["title"]).into(),
        fields: SCHEMA["fields"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, spec)| {
                let kind = match string(&spec["type"]) {
                    "boolean" => FieldType::Boolean,
                    "string" => FieldType::String,
                    _ => unreachable!("invalid Codex field type"),
                };
                let mut field =
                    ConfigField::new(kind, spec["default"].clone(), string(&spec["description"]));
                field.default = spec.get("default").cloned();
                field.optional = spec["optional"] == true;
                field.deprecated = spec["deprecated"].as_str().map(String::from);
                field.values = spec["values"]
                    .as_array()
                    .map(|items| items.iter().map(|v| string(v).into()).collect());
                (key.clone(), field)
            })
            .collect(),
    }
}
fn string(v: &Value) -> &str {
    v.as_str().expect("string in recorded Codex schema")
}

pub(crate) fn validate(value: &Value, source: &str) -> Result<Config> {
    let input = value
        .as_object()
        .ok_or_else(|| format!("{source} must contain a JSON object"))?;
    for (name, error) in [
        ("fast", "must be a boolean"),
        ("priority", "must be normal, fast, or ultrafast"),
        ("forceCachedWebSockets", "must be a boolean"),
        ("postAgentRunCompaction", "must be a boolean"),
        ("imageGeneration", "must be a boolean"),
        ("verbosity", "must be low, medium, or high"),
    ] {
        if let Some(v) = input.get(name) {
            let valid = match SCHEMA["fields"][name]["values"].as_array() {
                Some(values) => values.contains(v),
                None => v.is_boolean(),
            };
            if !valid {
                return Err(format!("{source}.{name} {error}"));
            }
        }
    }
    Ok(SCHEMA["fields"]
        .as_object()
        .unwrap()
        .iter()
        .filter_map(|(name, spec)| {
            input
                .get(name)
                .or_else(|| spec.get("default"))
                .map(|v| (name.clone(), v.clone()))
        })
        .collect())
}

pub(crate) fn eligible(m: Option<&Model>) -> bool {
    m.is_some_and(|m| {
        matches!(m.provider.as_str(), "openai" | "openai-codex")
            && m.id.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("gpt"))
            && matches!(m.id.as_bytes().get(3), None | Some(b'-'))
    })
}
fn responses(m: &Model) -> bool {
    eligible(Some(m))
        && matches!(
            m.api.as_str(),
            "openai-responses" | "openai-codex-responses"
        )
}

fn supports_ultrafast(id: &str) -> bool {
    let Some((version, family)) = id.strip_prefix("gpt-").and_then(|id| id.rsplit_once('-')) else {
        return false;
    };
    if !matches!(family, "astra" | "sol") {
        return false;
    }
    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
    let canonical = |part: &str| {
        part == "0"
            || (matches!(part.as_bytes().first(), Some(b'1'..=b'9'))
                && part.bytes().all(|b| b.is_ascii_digit()))
    };
    if major == "0" || !canonical(major) || !canonical(minor) {
        return false;
    }
    major.len() > 1 || major > "6" || (major == "6" && (family == "astra" || minor != "0"))
}

pub(crate) struct Policy {
    priority: Option<String>,
    verbosity: String,
    cache_websocket: bool,
}
impl Policy {
    pub(crate) fn new(config: &Config) -> Self {
        Self {
            priority: config
                .get("priority")
                .and_then(Value::as_str)
                .or_else(|| (config.get("fast") == Some(&Value::Bool(true))).then_some("fast"))
                .map(String::from),
            verbosity: config
                .get("verbosity")
                .and_then(Value::as_str)
                .unwrap_or("low")
                .into(),
            cache_websocket: config.get("forceCachedWebSockets") != Some(&Value::Bool(false)),
        }
    }
    fn tier(&self, m: &Model) -> Option<&'static str> {
        Some(match self.priority.as_deref()? {
            "normal" => "default",
            "ultrafast" if supports_ultrafast(&m.id) => "ultrafast",
            _ => "priority",
        })
    }
    pub(crate) fn request(&self, payload: &mut Value, m: Option<&Model>) -> Option<Value> {
        let m = m.filter(|m| responses(m))?;
        let body = payload.as_object_mut()?;
        if let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut) {
            for t in tools {
                if t["type"] == "function" && t.get("strict") == Some(&Value::Null) {
                    t["strict"] = false.into()
                }
            }
        }
        if let Some(tier) = self.tier(m) {
            body.insert("service_tier".into(), tier.into());
        }
        let text = body.entry("text").or_insert_with(|| json!({}));
        if !text.is_object() {
            *text = json!({})
        }
        text["verbosity"] = self.verbosity.clone().into();
        Some(payload.take())
    }
    pub(crate) fn stream_options(&self, m: &Model, options: &mut ResponsesOptions) {
        if !responses(m) {
            return;
        }
        if let Some(tier) = self.tier(m) {
            options.service_tier = Some(tier.into());
        }
        if m.api == "openai-codex-responses" {
            options.text_verbosity = Some(self.verbosity.clone());
            if self.cache_websocket
                && m.provider == "openai-codex"
                && options.transport.as_deref() == Some("websocket")
            {
                options.transport = Some("websocket-cached".into());
            }
        }
    }
}
impl ExecutionContribution for Policy {
    fn supports_native_thinking_updates(&self, m: &Model) -> bool {
        responses(m)
    }
}
