use felan_models::{Context, InputContent, Message, Model, StreamOptions};
use serde_json::{Value, json};
use url::Url;

pub(crate) fn endpoint(model: &Model, debug: bool) -> Result<Url, String> {
    let mut url = Url::parse(&format!(
        "{}/messages",
        model.base_url.trim_end_matches('/')
    ))
    .map_err(|_| "Invalid URL")?;
    if debug {
        let mut found = false;
        let mut pairs = Vec::new();
        for (key, value) in url.query_pairs() {
            if key != "debug" {
                pairs.push((key.into_owned(), value.into_owned()));
            } else if !std::mem::replace(&mut found, true) {
                pairs.push((key.into_owned(), "1".into()));
            }
        }
        if !found {
            pairs.push(("debug".into(), "1".into()));
        }
        url.query_pairs_mut().clear().extend_pairs(pairs);
    }
    Ok(url)
}

pub(crate) fn payload(
    model: &Model,
    context: &Context,
    options: &StreamOptions,
) -> Result<Value, String> {
    let prompt = context.system_prompt.as_deref().unwrap_or_default();
    let tools = context.tools.as_deref().filter(|tools| !tools.is_empty());
    let has_head = !prompt.is_empty() || tools.is_some();
    let mut messages = Vec::with_capacity(context.messages.len() + usize::from(has_head));
    if has_head {
        let mut head = json!({"role":"system", "content":prompt});
        if let Some(tools) = tools {
            head["toolsAdded"] = json!(tools);
        }
        head["timestamp"] = json!(0);
        messages.push(head);
    }
    for message in &context.messages {
        let mut wire = serde_json::to_value(message).map_err(|err| err.to_string())?;
        if let Some(fields) = wire.as_object_mut() {
            // The context wire order follows the objects the agent appends to the transcript.
            match message {
                Message::System(system)
                    if system.timestamp != 0
                        && matches!(&system.content, InputContent::Text(text) if text.is_empty()) =>
                {
                    for name in ["toolsAdded", "toolsRemoved"] {
                        if let Some(tools) = fields.shift_remove(name) {
                            fields.insert(name.into(), tools);
                        }
                    }
                }
                Message::Assistant(assistant) if assistant.thinking_level.is_some() => {
                    if let Some(level) = fields.shift_remove("thinkingLevel") {
                        fields.insert("thinkingLevel".into(), level);
                    }
                }
                Message::ToolResult(_) => {
                    if let Some(timestamp) = fields.shift_remove("timestamp") {
                        fields.insert("timestamp".into(), timestamp);
                    }
                }
                _ => {}
            }
        }
        messages.push(wire);
    }
    let retention = options
        .cache_retention
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            let env = options
                .env
                .get("PI_CACHE_RETENTION")
                .filter(|value| !value.is_empty())
                .map(String::as_str);
            let ambient;
            let value = match env {
                Some(value) => Some(value),
                None => {
                    ambient = std::env::var("PI_CACHE_RETENTION").ok();
                    ambient.as_deref()
                }
            };
            (value == Some("long")).then_some("long")
        });
    let mut wire_options = json!({});
    if let Some(value) = options.temperature {
        wire_options["temperature"] = json!(value);
    }
    if let Some(value) = options.max_tokens {
        wire_options["maxTokens"] = json!(value);
    }
    if let Some(value) = &options.reasoning {
        wire_options["reasoning"] = json!(value);
    }
    if let Some(value) = retention {
        wire_options["cacheRetention"] = json!(value);
    }
    if let Some(value) = &options.session_id {
        wire_options["sessionId"] = json!(value);
    }
    if let Some(value) = &options.tool_choice {
        wire_options["toolChoice"] = value.clone();
    }
    let mut payload =
        json!({"model":model.id, "context":{"messages":messages}, "options":wire_options});
    felan_json::order_keys(&mut payload);
    Ok(payload)
}
