use crate::{MistralOptions, history, truthy};
use felan_models::{Context, Model, StreamOptions, clamp_thinking_level, schema, transcript};
use serde_json::{Map, Value, json};

pub(crate) fn session(options: &StreamOptions) -> Option<&str> {
    options
        .session_id
        .as_deref()
        .filter(|id| !id.is_empty() && options.cache_retention.as_deref() != Some("none"))
}

fn flag(model: &Model, name: &str) -> bool {
    model.compat.as_ref().and_then(|c| c.get(name)) == Some(&Value::Bool(true))
}

pub(crate) fn build(
    model: &Model,
    context: &Context,
    options: &StreamOptions,
    full: Option<MistralOptions>,
) -> Result<Value, String> {
    let messages = transcript::normalized(context)?;
    let (max, native) = match full {
        Some(native) => (options.max_tokens, native),
        None => (
            Some(max_tokens(model, options, &messages)),
            simple_reasoning(model, options),
        ),
    };
    let messages = if !flag(model, "supportsMidConvoSystemMessages")
        && messages.iter().skip(1).any(|msg| msg["role"] == "system")
    {
        transcript::collapse(&messages)
    } else {
        messages
    };
    let mut payload =
        json!({"model":model.id,"stream":true,"messages":history::messages(&messages, model)});
    let tools: Vec<_> = transcript::tools_at(messages.iter().filter(|m| m["role"] == "system"))
        .into_iter()
        .map(|tool| function_tool(tool, flag(model, "supportsStrictMode")))
        .collect::<Result<_, _>>()?;
    if !tools.is_empty() {
        payload["tools"] = json!(tools);
    }
    if let Some(temperature) = options.temperature {
        payload["temperature"] = json!(temperature);
    }
    if let Some(max) = max {
        payload["maxTokens"] = json!(max);
    }
    if let Some(choice) = options.tool_choice.as_ref().filter(|v| truthy(v)) {
        payload["toolChoice"] = if matches!(
            choice.as_str(),
            Some("auto" | "none" | "any" | "required")
        ) {
            choice.clone()
        } else {
            let name = choice
                .get("function")
                .ok_or("Cannot read properties of undefined (reading 'name')")?;
            if name.is_null() {
                return Err("Cannot read properties of null (reading 'name')".into());
            }
            json!({"type":"function", "function": name.get("name").map_or_else(|| json!({}), |n| json!({"name":n}))})
        };
    }
    for (name, value) in [
        ("promptMode", native.prompt_mode.as_deref()),
        ("reasoningEffort", native.reasoning_effort.as_deref()),
        ("promptCacheKey", session(options)),
    ] {
        if let Some(value) = value.filter(|s| !s.is_empty()) {
            payload[name] = json!(value);
        }
    }
    Ok(payload)
}

fn simple_reasoning(model: &Model, options: &StreamOptions) -> MistralOptions {
    if !model.reasoning {
        return MistralOptions::default();
    }
    let level = options
        .reasoning
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| clamp_thinking_level(model, s))
        .filter(|s| *s != "off");
    match &model.thinking_level_map {
        Some(map) => {
            let effort = |level: &str| map.get(level).and_then(Option::as_deref);
            let mapped = match level {
                Some(level) => Some(effort(level).unwrap_or("high")),
                None => effort("off"),
            };
            MistralOptions {
                reasoning_effort: mapped.map(str::to_owned),
                ..Default::default()
            }
        }
        None => MistralOptions {
            prompt_mode: level.map(|_| "reasoning".into()),
            ..Default::default()
        },
    }
}

fn max_tokens(model: &Model, options: &StreamOptions, messages: &[Value]) -> f64 {
    let max = options.max_tokens.unwrap_or(model.max_tokens);
    if model.context_window <= 0. {
        return max.max(1.);
    }
    let input = transcript::estimate(messages);
    let mut room = model.context_window - input - 4096_f64.max((input * 0.15).ceil());
    if room < 32768. {
        room = 32768_f64.min(model.context_window - input - 4096.);
    }
    max.min(room.max(1.))
}

fn function_tool(mut tool: Value, supports_strict: bool) -> Result<Value, String> {
    let mut parameters = tool["parameters"].take();
    let config = &tool["constrainedSampling"];
    let mut strict = false;
    if config["type"] == "json_schema" {
        let error = if supports_strict {
            let mut candidate = parameters.clone();
            let result = if !candidate.is_object() {
                Err("root schema must have type object".into())
            } else {
                schema::prepare_strict_schema(&mut candidate, false).and_then(|()| {
                    if candidate["type"] == "object" {
                        Ok(())
                    } else {
                        Err("root schema must have type object".into())
                    }
                })
            };
            match result {
                Ok(()) => {
                    parameters = candidate;
                    strict = true;
                    None
                }
                Err(e) => Some(e),
            }
        } else {
            Some("strict tools are unsupported".into())
        };
        if let Some(error) = error.filter(|_| config["strict"] == "require") {
            let name = tool["name"].as_str().unwrap_or_default();
            return Err(format!(
                "Tool \"{name}\" requires JSON-schema constrained sampling, but {error}."
            ));
        }
    }
    Ok(
        json!({"type":"function","function":{"name":tool["name"],"description":tool["description"],"parameters":parameters,"strict":strict}}),
    )
}

pub(crate) fn wire(mut payload: Value) -> Result<String, String> {
    let object = payload
        .as_object_mut()
        .ok_or("Cannot read properties of null (reading 'messages')")?;
    remap(
        object,
        &[
            ("topP", "top_p"),
            ("maxTokens", "max_tokens"),
            ("randomSeed", "random_seed"),
            ("responseFormat", "response_format"),
            ("toolChoice", "tool_choice"),
            ("presencePenalty", "presence_penalty"),
            ("frequencyPenalty", "frequency_penalty"),
            ("parallelToolCalls", "parallel_tool_calls"),
            ("reasoningEffort", "reasoning_effort"),
            ("promptMode", "prompt_mode"),
            ("promptCacheKey", "prompt_cache_key"),
            ("safePrompt", "safe_prompt"),
        ],
    );
    let messages = object
        .get_mut("messages")
        .ok_or("Cannot read properties of undefined (reading 'map')")?;
    if messages.is_null() {
        return Err("Cannot read properties of null (reading 'map')".into());
    }
    for message in messages
        .as_array_mut()
        .ok_or("payload.messages.map is not a function")?
    {
        let Some(message) = message.as_object_mut() else {
            continue;
        };
        remap(
            message,
            &[("toolCalls", "tool_calls"), ("toolCallId", "tool_call_id")],
        );
        if let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) {
            for part in parts.iter_mut().filter_map(Value::as_object_mut) {
                remap(
                    part,
                    &[
                        ("imageUrl", "image_url"),
                        ("documentUrl", "document_url"),
                        ("documentName", "document_name"),
                        ("fileId", "file_id"),
                        ("referenceIds", "reference_ids"),
                        ("inputAudio", "input_audio"),
                    ],
                );
            }
        }
    }
    if let Some(format) = object
        .get_mut("response_format")
        .and_then(Value::as_object_mut)
    {
        remap(format, &[("jsonSchema", "json_schema")]);
        if let Some(schema) = format.get_mut("json_schema").and_then(Value::as_object_mut) {
            remap(schema, &[("schemaDefinition", "schema")]);
        }
    }
    Ok(felan_json::to_string(&payload))
}

fn remap(object: &mut Map<String, Value>, fields: &[(&str, &str)]) {
    for (source, target) in fields {
        if let Some(value) = object.shift_remove(*source) {
            object.insert((*target).into(), value);
        }
    }
}
