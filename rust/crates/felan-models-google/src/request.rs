use crate::{GoogleOptions, GoogleThinking, endpoint::Target, history};
use felan_models::{
    Context, Model, StreamOptions, clamp_thinking_level, schema::prepare_strict_schema,
};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use url::Url;

fn major(model: &Model) -> Option<u32> {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)gemini(?:-live)?-([0-9]+)").expect("valid Gemini pattern")
    });
    PATTERN.captures(&model.id)?.get(1)?.as_str().parse().ok()
}

fn discrete(model: &Model) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"gemini-3(?:\.[0-9]+)?-(?:pro|flash)|gemma-?4").expect("valid Gemini pattern")
    });
    let id = model.id.to_ascii_lowercase();
    matches!(
        id.as_str(),
        "gemini-flash-latest" | "gemini-flash-lite-latest"
    ) || major(model).is_some_and(|n| n >= 4)
        || PATTERN.is_match(&id)
}

fn level(model: &Model, reason: &str) -> Result<String, String> {
    let mapping = model
        .thinking_level_map
        .as_ref()
        .and_then(|m| m.get(reason));
    let mapped = mapping.and_then(|m| m.as_deref());
    let value = mapped.unwrap_or(reason).to_ascii_lowercase();
    if matches!(
        value.as_str(),
        "minimal" | "low" | "medium" | "high" | "xhigh"
    ) {
        return Ok(value);
    }
    let mapping = mapped.unwrap_or(if mapping.is_some() {
        "null"
    } else {
        "undefined"
    });
    Err(format!(
        "Unsupported Google thinking level mapping for {}/{}: {reason} -> {mapping}",
        model.provider, model.id
    ))
}

pub(crate) fn simple_thinking(model: &Model, o: &StreamOptions) -> Result<GoogleThinking, String> {
    let Some(reason) = o.reasoning.as_deref().filter(|s| !s.is_empty()) else {
        return Ok(GoogleThinking::default());
    };
    let reason = clamp_thinking_level(model, reason);
    if reason == "off" {
        return Ok(GoogleThinking::default());
    }
    let resolved = level(model, reason)?;
    if discrete(model) {
        return Ok(GoogleThinking {
            enabled: true,
            level: Some(resolved.to_ascii_uppercase()),
            budget_tokens: None,
        });
    }
    let id = model.id.as_str();
    let reason = if resolved == "xhigh" {
        "high"
    } else {
        &resolved
    };
    let index = match reason {
        "minimal" => 0,
        "low" => 1,
        "medium" => 2,
        _ => 3,
    };
    let budget = if id.contains("2.5-pro") {
        [128., 2048., 8192., 32768.][index]
    } else if id.contains("2.5-flash-lite") {
        [512., 2048., 8192., 24576.][index]
    } else if id.contains("2.5-flash") {
        [128., 2048., 8192., 24576.][index]
    } else {
        -1.
    };
    Ok(GoogleThinking {
        enabled: true,
        level: None,
        budget_tokens: Some(o.thinking_budgets.get(reason).copied().unwrap_or(budget)),
    })
}

fn thinking(model: &Model, o: &GoogleOptions) -> Result<Option<Value>, String> {
    let Some(t) = o.thinking.as_ref().filter(|_| model.reasoning) else {
        return Ok(None);
    };
    if !t.enabled {
        if discrete(model) {
            let fallback = clamp_thinking_level(model, "off");
            if fallback != "off" {
                return Ok(Some(
                    json!({"thinkingLevel":level(model, fallback)?.to_ascii_uppercase()}),
                ));
            }
        }
        return Ok(Some(json!({"thinkingBudget":0})));
    }
    let mut config = json!({"includeThoughts":true});
    if let Some(level) = t.level.as_deref() {
        if matches!(
            level,
            "THINKING_LEVEL_UNSPECIFIED" | "MINIMAL" | "LOW" | "MEDIUM" | "HIGH" | "XHIGH"
        ) {
            config["thinkingLevel"] = json!(level);
        }
    } else if let Some(budget) = t.budget_tokens {
        config["thinkingBudget"] = json!(budget);
    }
    Ok(Some(config))
}

pub(crate) fn params(model: &Model, context: &Context, o: &GoogleOptions) -> Result<Value, String> {
    let mut config = Map::new();
    if let Some(value) = o.common.temperature {
        config.insert("temperature".into(), json!(value));
    }
    if let Some(max) = o.common.max_tokens {
        config.insert("maxOutputTokens".into(), json!(max));
    }
    let (prompt, tools) = history::system(context);
    if !prompt.is_empty() {
        config.insert("systemInstruction".into(), Value::String(prompt));
    }
    let major = major(model);
    if !tools.is_empty() {
        let supports = model
            .compat
            .as_ref()
            .and_then(|c| c.get("supportsStrictMode"))
            .and_then(Value::as_bool)
            .unwrap_or_else(|| major.is_some_and(|n| n >= 3));
        let (tools, strict) = declarations(tools, supports)?;
        config.insert("tools".into(), json!([{"functionDeclarations": tools}]));
        let mode = match o.common.tool_choice.as_ref().and_then(Value::as_str) {
            Some("none") => Some("NONE"),
            Some("any") => Some("ANY"),
            _ if strict => Some("VALIDATED"),
            _ if o.common.tool_choice.as_ref().is_some_and(truthy) => Some("AUTO"),
            _ => None,
        };
        if let Some(mode) = mode {
            config.insert(
                "toolConfig".into(),
                json!({"functionCallingConfig":{"mode":mode}}),
            );
        }
    }
    config.insert("automaticContinuation".into(), json!(false));
    if let Some(thinking) = thinking(model, o)? {
        config.insert("thinkingConfig".into(), thinking);
    }
    if o.common.signal.is_cancelled() {
        return Err("Request aborted".into());
    }
    Ok(
        json!({"model":model.id,"contents":history::contents(model, context, major),"config":config}),
    )
}

pub(crate) fn max_tokens(model: &Model, context: &Context, max: f64) -> Result<f64, String> {
    if model.context_window <= 0. {
        return Ok(max.max(1.));
    }
    let input = history::estimate(context)?;
    let mut room = model.context_window - input - 4096_f64.max((input * 0.15).ceil());
    if room < 32768. {
        room = 32768_f64.min(model.context_window - input - 4096.);
    }
    Ok(max.min(room.max(1.)))
}

fn truthy(v: &Value) -> bool {
    !v.is_null() && v.as_bool() != Some(false) && v.as_str() != Some("") && v.as_f64() != Some(0.)
}

fn declarations(
    tools: Vec<&felan_models::Tool>,
    supports: bool,
) -> Result<(Vec<Value>, bool), String> {
    let mut strict = false;
    let mut declarations = vec![];
    for tool in tools {
        let config = tool.constrained_sampling.as_ref();
        let constrained = config.is_some_and(|c| c["type"] == "json_schema");
        let required = constrained && config.is_some_and(|c| c["strict"] == "require");
        let mut schema = tool.parameters.clone();
        felan_json::order_keys(&mut schema);
        if constrained && supports {
            let mut candidate = schema.clone();
            let strict_result = if !candidate.is_object() {
                Err("root schema must have type object".into())
            } else {
                prepare_strict_schema(&mut candidate, false).and_then(|()| {
                    if candidate["type"] == "object" {
                        Ok(())
                    } else {
                        Err("root schema must have type object".into())
                    }
                })
            };
            match strict_result {
                Ok(()) => {
                    strict = true;
                    schema = candidate;
                }
                Err(e) if required => return Err(strict_error(tool, &e)),
                Err(_) => {}
            }
        } else if required {
            return Err(strict_error(tool, "strict tools are unsupported"));
        }
        rewrite_const(&mut schema, false);
        declarations.push(
            json!({"name":tool.name,"description":tool.description,"parametersJsonSchema":schema}),
        );
    }
    Ok((declarations, strict))
}

fn strict_error(tool: &felan_models::Tool, message: &str) -> String {
    format!(
        "Tool \"{}\" requires JSON-schema constrained sampling, but {message}.",
        tool.name
    )
}

fn rewrite_const(value: &mut Value, name_map: bool) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(|v| rewrite_const(v, false)),
        Value::Object(object) => {
            for (k, v) in object.iter_mut() {
                match k.as_str() {
                    _ if name_map => rewrite_const(v, false),
                    "properties" | "patternProperties" | "$defs" | "definitions"
                    | "dependentSchemas" | "dependencies" => rewrite_const(v, true),
                    "additionalProperties"
                    | "unevaluatedProperties"
                    | "propertyNames"
                    | "items"
                    | "prefixItems"
                    | "additionalItems"
                    | "unevaluatedItems"
                    | "contains"
                    | "allOf"
                    | "anyOf"
                    | "oneOf"
                    | "not"
                    | "if"
                    | "then"
                    | "else"
                    | "contentSchema" => rewrite_const(v, false),
                    _ => {}
                }
            }
            if !name_map
                && !object.contains_key("enum")
                && object
                    .get("const")
                    .is_some_and(|v| v.is_string() || v.is_number())
                && let Some(v) = object.shift_remove("const")
            {
                object.insert("enum".into(), json!([v]));
            }
        }
        _ => {}
    }
}

pub(crate) fn wire(target: &Target, mut params: Value) -> Result<(Url, String), String> {
    let url = target.url(params["model"].as_str().unwrap_or_default())?;
    let mut body = Map::new();
    if let Some(contents) = params
        .get_mut("contents")
        .map(Value::take)
        .filter(|v| !v.is_null())
    {
        let contents = match contents {
            Value::Array(parts) if parts.is_empty() => return Err("contents are required".into()),
            Value::Array(parts) => parts
                .into_iter()
                .map(|p| content(p, target.vertex))
                .collect(),
            other => vec![content(other, target.vertex)],
        };
        body.insert("contents".into(), Value::Array(contents));
    }
    if let Some(mut config) = params
        .get_mut("config")
        .and_then(Value::as_object_mut)
        .map(std::mem::take)
    {
        let mut generation = Map::new();
        for name in [
            "serviceTier",
            "systemInstruction",
            "temperature",
            "topP",
            "topK",
            "candidateCount",
            "maxOutputTokens",
            "stopSequences",
            "responseLogprobs",
            "logprobs",
            "presencePenalty",
            "frequencyPenalty",
            "seed",
            "responseMimeType",
            "responseSchema",
            "responseJsonSchema",
            "routingConfig",
            "modelSelectionConfig",
            "safetySettings",
            "tools",
            "toolConfig",
            "labels",
            "cachedContent",
            "responseModalities",
            "mediaResolution",
            "speechConfig",
            "audioTimestamp",
            "thinkingConfig",
            "audioTranscriptionConfig",
            "imageConfig",
            "enableEnhancedCivicAnswers",
            "modelArmorConfig",
            "continuationToken",
            "generationOutputConfig",
            "store",
        ] {
            let Some(mut value) = config.shift_remove(name).filter(|v| !v.is_null()) else {
                continue;
            };
            let key = match (name, target.vertex) {
                (
                    "routingConfig"
                    | "modelSelectionConfig"
                    | "audioTimestamp"
                    | "modelArmorConfig"
                    | "generationOutputConfig",
                    false,
                ) => {
                    return Err(format!(
                        "{name} parameter is only supported in Gemini Enterprise Agent Platform mode, not in Gemini Developer API mode."
                    ));
                }
                ("store" | "enableEnhancedCivicAnswers", true) => {
                    return Err(format!(
                        "{name} parameter is only supported in Gemini Developer API mode, not in Gemini Enterprise Agent Platform mode."
                    ));
                }
                ("modelSelectionConfig", true) => "modelConfig",
                ("generationOutputConfig", true) => "outputConfig",
                _ => name,
            };
            let destination = match name {
                "systemInstruction" => {
                    value = content(value, target.vertex);
                    &mut body
                }
                "cachedContent" => {
                    value = json!(
                        target.cached_content(value.as_str().ok_or("name must be a string")?)
                    );
                    &mut body
                }
                "serviceTier"
                | "safetySettings"
                | "tools"
                | "toolConfig"
                | "labels"
                | "modelArmorConfig"
                | "continuationToken"
                | "generationOutputConfig"
                | "store" => &mut body,
                _ => &mut generation,
            };
            destination.insert(key.into(), value);
        }
        body.insert("generationConfig".into(), Value::Object(generation));
    }
    let mut body = Value::Object(body);
    felan_json::order_keys(&mut body);
    Ok((url, felan_json::to_string(&body)))
}

fn content(value: Value, vertex: bool) -> Value {
    let mut obj = match value {
        Value::String(s) => json!({"parts":[{"text":s}],"role":"user"}),
        Value::Array(parts) => json!({"parts":parts,"role":"user"}),
        value => value,
    };
    if let Some(parts) = obj.get_mut("parts").and_then(Value::as_array_mut) {
        for part in parts {
            if !vertex && let Some(call) = part.get_mut("functionCall") {
                *call = fields(call, &["args", "id", "name", "partialArgs", "willContinue"]);
            }
            if vertex && let Some(result) = part.get_mut("functionResponse") {
                *result = fields(result, &["id", "name", "parts", "response", "scheduling"]);
            }
            *part = fields(
                part,
                &[
                    "mediaResolution",
                    "toolCall",
                    "toolResponse",
                    "audioTranscription",
                    "codeExecutionResult",
                    "executableCode",
                    "fileData",
                    "functionCall",
                    "functionResponse",
                    "inlineData",
                    "text",
                    "thought",
                    "thoughtSignature",
                    "videoMetadata",
                    "partMetadata",
                    "mediaProcessing",
                    "speechMetadata",
                    "documentMetadata",
                    "spreadsheetMetadata",
                    "audioMetadata",
                ],
            );
        }
    }
    fields(&mut obj, &["parts", "role"])
}

pub(crate) fn fields(value: &mut Value, keys: &[&str]) -> Value {
    let mut map = Map::new();
    if let Some(fields) = value.as_object_mut() {
        for key in keys {
            if let Some(v) = fields.swap_remove(*key).filter(|v| !v.is_null()) {
                map.insert((*key).to_owned(), v);
            }
        }
    }
    Value::Object(map)
}
