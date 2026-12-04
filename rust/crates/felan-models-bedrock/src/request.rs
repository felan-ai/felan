use crate::{
    BedrockOptions, auth,
    history::{convert, s},
    select,
};
use felan_models::{Context, Model, transcript};
use serde_json::{Value, json};

struct Family {
    claude: bool,
    adaptive: bool,
    binding: bool,
    cache: bool,
    gpt: bool,
    oss: bool,
}

impl Family {
    fn new(model: &Model) -> Self {
        let candidates = [&model.id, &model.name].map(|name| {
            name.to_lowercase()
                .split(|c: char| c.is_whitespace() || matches!(c, '_' | '.' | ':'))
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("-")
        });
        let has = |parts: &[&str]| {
            candidates
                .iter()
                .any(|name| parts.iter().any(|part| name.contains(part)))
        };
        let claude = candidates
            .iter()
            .any(|name| name.contains("anthropic-claude") || name.contains("anthropic/claude"))
            || model.name.to_lowercase().contains("claude");
        let gen5 = has(&["opus-5", "sonnet-5", "haiku-5", "fable-5"]);
        let binding = gen5 || has(&["opus-4-7", "opus-4-8"]);
        Self {
            claude,
            adaptive: binding || has(&["opus-4-6", "sonnet-4-6"]),
            binding,
            cache: has(&["claude"])
                && (gen5 || has(&["-4-", "claude-3-7-sonnet", "claude-3-5-haiku"])),
            gpt: has(&["gpt-"]),
            oss: has(&["gpt-oss"]),
        }
    }
}

fn budget_level(level: &str) -> &str {
    if matches!(level, "xhigh" | "max") {
        "high"
    } else {
        level
    }
}

fn budget(options: &BedrockOptions, level: &str) -> Option<f64> {
    let level = budget_level(level);
    options
        .common
        .thinking_budgets
        .get(level)
        .copied()
        .or(match level {
            "minimal" => Some(1024.),
            "low" => Some(2048.),
            "medium" => Some(8192.),
            "high" => Some(16384.),
            _ => None,
        })
}

fn mapped<'a>(model: &'a Model, level: &str) -> Option<&'a str> {
    model.thinking_level_map.as_ref()?.get(level)?.as_deref()
}

fn adaptive_effort<'a>(model: &'a Model, family: &Family, level: &str) -> &'a str {
    if level == "xhigh" && family.binding {
        return "xhigh";
    }
    mapped(model, level).unwrap_or(match level {
        "minimal" | "low" => "low",
        "medium" => "medium",
        _ => "high",
    })
}

fn gpt_effort(level: &str, oss: bool) -> Option<&str> {
    match level {
        "minimal" | "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" | "max" if oss => Some("high"),
        "xhigh" | "max" => Some(level),
        _ => None,
    }
}

fn model_fields(model: &Model, family: &Family, options: &BedrockOptions) -> Option<Value> {
    if !model.reasoning {
        return None;
    }
    let level = options
        .common
        .reasoning
        .as_deref()
        .filter(|l| !l.is_empty());
    if !family.claude && !family.gpt {
        return mapped(model, level.unwrap_or("off"))
            .map(|effort| json!({"reasoning_effort":effort}));
    }
    let level = level?;
    if !family.claude {
        return Some(if family.oss {
            gpt_effort(level, true)
                .map_or_else(|| json!({}), |effort| json!({"reasoning_effort":effort}))
        } else {
            mapped(model, level)
                .or_else(|| gpt_effort(level, false))
                .map_or_else(
                    || json!({"reasoning":{}}),
                    |effort| json!({"reasoning":{"effort":effort}}),
                )
        });
    }
    let id = model.id.to_lowercase();
    let gov = id.starts_with("us-gov.")
        || id.starts_with("arn:aws-us-gov:")
        || auth::configured_region(options)
            .is_some_and(|r| r.to_ascii_lowercase().starts_with("us-gov-"));
    let binding = family.binding && !gov;
    let mut thinking = json!({"type":if family.adaptive { "adaptive" } else { "enabled" }});
    if !family.adaptive
        && let Some(budget) = budget(options, level)
    {
        thinking["budget_tokens"] = json!(budget);
    }
    if !gov {
        thinking["display"] = json!(options.thinking_display.as_deref().unwrap_or("summarized"));
    }
    if binding {
        thinking["block_binding"] = json!({"prefix_mismatch_behavior":"drop_block"});
    }
    let mut out = json!({"thinking":thinking});
    if family.adaptive {
        out["output_config"] = json!({"effort":adaptive_effort(model, family, level)});
    }
    if binding {
        out["anthropic_beta"] = json!(["thinking-binding-controls-2026-08-01"]);
    }
    if !family.adaptive && options.interleaved_thinking.unwrap_or(true) {
        out["anthropic_beta"] = json!(["interleaved-thinking-2025-05-14"]);
    }
    Some(out)
}

fn clamp_max(model: &Model, input: f64, max: f64) -> f64 {
    if model.context_window <= 0. {
        return max.max(1.);
    }
    let mut room = model.context_window - input - 4096_f64.max((input * 0.15).ceil());
    if room < 32768. {
        room = 32768_f64.min(model.context_window - input - 4096.);
    }
    max.min(room.max(1.))
}

fn simple_options(
    model: &Model,
    family: &Family,
    options: &mut BedrockOptions,
    messages: &[Value],
) {
    options.bearer_token = None;
    options.profile = None;
    options.region = None;
    options.thinking_display = None;
    options.interleaved_thinking = None;
    options.request_metadata = None;
    let input = transcript::estimate(messages);
    let mut max = clamp_max(
        model,
        input,
        options.common.max_tokens.unwrap_or(model.max_tokens),
    );
    if family.claude
        && !family.adaptive
        && let Some(level) = options.common.reasoning.as_deref()
        && let Some(budget) = budget(options, level)
    {
        max = clamp_max(model, input, (max + budget).min(model.max_tokens));
        options.common.thinking_budgets.insert(
            budget_level(level).into(),
            budget.min((max - 1024.).max(0.)),
        );
    }
    options.common.max_tokens = Some(max);
}

fn tools(
    tools: &[Value],
    model: &Model,
    choice: Option<&Value>,
    disable_preferred: bool,
) -> Result<(Option<Value>, bool), String> {
    if tools.is_empty() || choice.is_some_and(|v| v == "none") {
        return Ok((None, false));
    }
    let supports = model
        .compat
        .as_ref()
        .and_then(|c| c.get("supportsStrictMode"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut specs = Vec::with_capacity(tools.len());
    let mut has_preferred = false;
    for tool in tools {
        let mode = &tool["constrainedSampling"];
        let preferred = mode["strict"] == "prefer";
        let required = mode["strict"] == "require";
        let mut strict_schema = tool["parameters"].clone();
        let mut strict = false;
        if mode["type"] == "json_schema" && !(disable_preferred && preferred) {
            let root_type = "root schema must have type object";
            let result = if !supports {
                Err("strict tools are unsupported".into())
            } else if !strict_schema.is_object() {
                Err(root_type.into())
            } else {
                felan_models::schema::prepare_strict_schema(&mut strict_schema, false).and_then(
                    |()| {
                        if strict_schema["type"] == "object" {
                            Ok(())
                        } else {
                            Err(root_type.into())
                        }
                    },
                )
            };
            match result {
                Ok(()) => {
                    strict = true;
                    has_preferred |= preferred;
                }
                Err(reason) if required => {
                    return Err(format!(
                        "Tool \"{}\" requires JSON-schema constrained sampling, but {reason}.",
                        s(&tool["name"])
                    ));
                }
                Err(_) => {}
            }
        }
        let schema = if strict {
            strict_schema
        } else {
            tool["parameters"].clone()
        };
        let mut spec = json!({"name":tool["name"],"description":tool["description"],"inputSchema":{"json":schema}});
        if strict {
            spec["strict"] = json!(true);
        }
        specs.push(json!({"toolSpec":spec}));
    }
    let mut config = json!({"tools":specs});
    if let Some(choice) = choice {
        if matches!(choice.as_str(), Some("any" | "auto")) {
            config["toolChoice"] = json!({s(choice):{}});
        } else if choice["type"] == "tool" {
            config["toolChoice"] = json!({"tool":{"name":choice["name"]}});
        }
    }
    Ok((Some(config), has_preferred))
}

pub(crate) struct Request {
    fields: Value,
    tools: Vec<Value>,
}
impl Request {
    pub(crate) fn new(
        model: &Model,
        context: &Context,
        options: &mut BedrockOptions,
        simple: bool,
    ) -> Result<Self, String> {
        let family = Family::new(model);
        let messages = transcript::normalized(context)?;
        if simple {
            simple_options(model, &family, options, &messages);
        }
        let (systems, history): (Vec<_>, Vec<_>) =
            messages.into_iter().partition(|m| m["role"] == "system");
        let collapsed = transcript::collapse(&systems);
        let head = collapsed.first();
        let retention = options
            .common
            .cache_retention
            .clone()
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| {
                if auth::env(options, "PI_CACHE_RETENTION").as_deref() == Some("long") {
                    "long".into()
                } else {
                    "short".into()
                }
            });
        let force = ![&model.id, &model.name]
            .iter()
            .any(|v| v.to_lowercase().contains("claude"))
            && auth::env(options, "AWS_BEDROCK_FORCE_CACHE").as_deref() == Some("1");
        let mut cache = None;
        if retention != "none" && (family.cache || force) {
            let mut point = json!({"cachePoint":{"type":"default"}});
            if retention == "long" {
                point["cachePoint"]["ttl"] = json!("1h");
            }
            cache = Some(point);
        }
        let payload_messages = convert(history, model, family.claude, cache.as_ref())?;
        let mut fields = json!({"modelId":model.id,"messages":payload_messages});
        if let Some(system) = head
            .map(|m| transcript::system_text(m, false))
            .filter(|s| !s.is_empty())
        {
            let mut blocks = vec![json!({"text":system})];
            blocks.extend(cache);
            fields["system"] = json!(blocks);
        }
        let mut inference = json!({});
        if let Some(max) = options
            .common
            .max_tokens
            .or(family.claude.then_some(model.max_tokens))
        {
            inference["maxTokens"] = json!(max);
        }
        if let Some(temp) = options.common.temperature {
            inference["temperature"] = json!(temp);
        }
        fields["inferenceConfig"] = inference;
        if let Some(extra) = model_fields(model, &family, options) {
            fields["additionalModelRequestFields"] = extra;
        }
        if let Some(metadata) = &options.request_metadata {
            fields["requestMetadata"] = metadata.clone();
        }
        Ok(Self {
            fields,
            tools: transcript::tools_at(head.into_iter()),
        })
    }

    pub(crate) fn command(
        &mut self,
        model: &Model,
        options: &BedrockOptions,
        disable_preferred: bool,
    ) -> Result<(Value, bool), String> {
        let (tool_config, preferred) = tools(
            &self.tools,
            model,
            options.common.tool_choice.as_ref(),
            disable_preferred,
        )?;
        let mut command = if preferred {
            self.fields.clone()
        } else {
            std::mem::take(&mut self.fields)
        };
        if let Some(tool_config) = tool_config {
            let map = command.as_object_mut().ok_or("Invalid Bedrock command")?;
            let position = map
                .keys()
                .position(|key| key == "inferenceConfig")
                .map_or(map.len(), |i| i + 1);
            map.shift_insert(position, "toolConfig".into(), tool_config);
        }
        Ok((command, preferred))
    }
}

fn edit_array(value: Option<&mut Value>, mut edit: impl FnMut(&mut Value)) {
    if let Some(Value::Array(array)) = value {
        array.iter_mut().for_each(&mut edit);
    }
}

fn wire_block(block: &mut Value) {
    select(
        block,
        &[
            "text",
            "image",
            "document",
            "video",
            "audio",
            "toolUse",
            "toolResult",
            "guardContent",
            "cachePoint",
            "reasoningContent",
            "citationsContent",
            "searchResult",
        ],
    );
    if let Some(image) = block.get_mut("image") {
        select(image, &["format", "source", "error"]);
    }
    if let Some(result) = block.get_mut("toolResult") {
        select(result, &["toolUseId", "content", "status", "type"]);
        edit_array(result.get_mut("content"), wire_block);
    }
    if let Some(tool) = block.get_mut("toolUse") {
        select(tool, &["toolUseId", "name", "input", "type"]);
    }
    if let Some(cache) = block.get_mut("cachePoint") {
        select(cache, &["type", "ttl"]);
    }
}

// The SDK serializes modeled members in schema order before signing.
pub(crate) fn wire(mut command: Value) -> Result<(String, String), String> {
    let id = command
        .get_mut("modelId")
        .map(Value::take)
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or("No value provided for input HTTP label: modelId.")?;
    if id.is_empty() {
        return Err("Empty value provided for input HTTP label: modelId.".into());
    }
    select(
        &mut command,
        &[
            "messages",
            "system",
            "inferenceConfig",
            "toolConfig",
            "guardrailConfig",
            "additionalModelRequestFields",
            "promptVariables",
            "additionalModelResponseFieldPaths",
            "requestMetadata",
            "performanceConfig",
            "serviceTier",
            "outputConfig",
        ],
    );
    edit_array(command.get_mut("system"), wire_block);
    edit_array(command.get_mut("messages"), |m| {
        select(m, &["role", "content"]);
        edit_array(m.get_mut("content"), wire_block);
    });
    if let Some(inference) = command.get_mut("inferenceConfig") {
        select(
            inference,
            &["maxTokens", "temperature", "topP", "stopSequences"],
        );
    }
    if let Some(config) = command.get_mut("toolConfig") {
        select(config, &["tools", "toolChoice"]);
        edit_array(config.get_mut("tools"), |entry| {
            select(entry, &["toolSpec", "systemTool", "cachePoint"]);
            if let Some(spec) = entry.get_mut("toolSpec") {
                select(spec, &["name", "inputSchema", "description", "strict"]);
            }
        });
    }
    Ok((id, felan_json::to_string(&command)))
}
