use felan_models::{ContentBlock, Context, InputContent, Message, Model, StopReason};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(crate) fn contents(model: &Model, context: &Context, major: Option<u32>) -> Vec<Value> {
    let image = model.input.iter().any(|s| s == "image");
    let ids = major.is_some_and(|n| n >= 3)
        || model.id.starts_with("claude-")
        || model.id.starts_with("gpt-oss-");
    let multimodal = major.is_none_or(|n| n >= 3);
    let mut history = History {
        contents: vec![],
        ids,
        multimodal,
        image,
    };
    let mut mappings = HashMap::new();
    let mut pending = vec![];
    let mut answered = HashSet::new();
    for message in &context.messages {
        match message {
            Message::System(_) => {}
            Message::User(message) => {
                history.complete(&mut pending, &mut answered);
                let parts = match &message.content {
                    InputContent::Text(text) => vec![json!({"text":text})],
                    InputContent::Blocks(blocks) => image_parts(
                        blocks,
                        image,
                        "(image omitted: model does not support images)",
                    ),
                };
                history.push("user", parts);
            }
            Message::Assistant(message) => {
                history.complete(&mut pending, &mut answered);
                let same = (
                    message.api.as_str(),
                    message.provider.as_str(),
                    message.model.as_str(),
                ) == (
                    model.api.as_str(),
                    model.provider.as_str(),
                    model.id.as_str(),
                );
                let broken = matches!(message.stop_reason, StopReason::Error | StopReason::Aborted);
                let mut parts = vec![];
                for block in &message.content {
                    match block {
                        ContentBlock::ToolCall {
                            id,
                            name,
                            arguments,
                            thought_signature,
                            ..
                        } => {
                            let id = if !same && ids {
                                let normalized = normalize_id(id);
                                if normalized != *id {
                                    mappings.insert(id.as_str(), normalized.clone());
                                }
                                normalized
                            } else {
                                id.clone()
                            };
                            if broken {
                                continue;
                            }
                            let mut value = json!({"name":name,"args":arguments});
                            if ids {
                                value["id"] = json!(id);
                            }
                            pending.push((id, name.as_str()));
                            parts.push(with_signature(
                                json!({"functionCall":value}),
                                same,
                                thought_signature,
                            ));
                        }
                        ContentBlock::Text {
                            text,
                            text_signature,
                        } if !broken => {
                            let part = with_signature(json!({"text":text}), same, text_signature);
                            if !text.trim().is_empty() || part.get("thoughtSignature").is_some() {
                                parts.push(part);
                            }
                        }
                        ContentBlock::Thinking {
                            thinking,
                            thinking_signature,
                            ..
                        } if same && !broken => {
                            let part = with_signature(
                                json!({"thought":true,"text":thinking}),
                                true,
                                thinking_signature,
                            );
                            if !thinking.trim().is_empty() || part.get("thoughtSignature").is_some()
                            {
                                parts.push(part);
                            }
                        }
                        _ => {}
                    }
                }
                history.push("model", parts);
            }
            Message::ToolResult(message) => {
                let id = mappings
                    .get(message.tool_call_id.as_str())
                    .filter(|v| !v.is_empty())
                    .unwrap_or(&message.tool_call_id);
                answered.insert(id.clone());
                let mut last_text = false;
                let mut text = vec![];
                let mut images = vec![];
                let placeholder = "(tool image omitted: model does not support images)";
                for item in &message.content {
                    match item {
                        ContentBlock::Text { text: part, .. } => {
                            text.push(part.as_str());
                            last_text = part == placeholder;
                        }
                        ContentBlock::Image { data, mime_type } if history.image => {
                            images.push(inline(mime_type, data))
                        }
                        ContentBlock::Image { .. } if !last_text => {
                            text.push(placeholder);
                            last_text = true;
                        }
                        _ => {}
                    }
                }
                let text = text.join("\n");
                history.result(id, &message.tool_name, &text, message.is_error, images);
            }
        }
    }
    history.complete(&mut pending, &mut answered);
    history.contents
}

struct History {
    contents: Vec<Value>,
    ids: bool,
    multimodal: bool,
    image: bool,
}

impl History {
    fn push(&mut self, role: &str, parts: Vec<Value>) {
        if !parts.is_empty() {
            self.contents.push(json!({"role":role,"parts":parts}));
        }
    }

    fn complete(&mut self, pending: &mut Vec<(String, &str)>, answered: &mut HashSet<String>) {
        if pending.is_empty() {
            return;
        }
        for (id, name) in pending.drain(..) {
            if !answered.contains(&id) {
                self.result(&id, name, "No result provided", true, vec![]);
            }
        }
        answered.clear();
    }

    fn result(&mut self, id: &str, name: &str, text: &str, error: bool, mut images: Vec<Value>) {
        let output = if !text.trim().is_empty() {
            text
        } else if !images.is_empty() {
            "(see attached image)"
        } else {
            ""
        };
        let mut response =
            json!({"name":name,"response":{(if error { "error" } else { "output" }):output}});
        if self.multimodal && !images.is_empty() {
            response["parts"] = Value::Array(std::mem::take(&mut images));
        }
        if self.ids {
            response["id"] = json!(id);
        }
        let part = json!({"functionResponse":response});
        match self
            .contents
            .last_mut()
            .filter(|v| v["role"] == "user")
            .and_then(|v| v["parts"].as_array_mut())
            .filter(|parts| parts.iter().any(|v| v.get("functionResponse").is_some()))
        {
            Some(parts) => parts.push(part),
            None => self.push("user", vec![part]),
        }
        if !images.is_empty() {
            images.insert(0, json!({"text":"Tool result image:"}));
            self.push("user", images);
        }
    }
}

fn normalize_id(id: &str) -> String {
    id.encode_utf16()
        .take(64)
        .map(|unit| match unit {
            45 | 48..=57 | 65..=90 | 95 | 97..=122 => char::from(unit as u8),
            _ => '_',
        })
        .collect()
}

fn with_signature(mut part: Value, same: bool, signature: &Option<String>) -> Value {
    if same && let Some(s) = signature.as_deref().filter(|s| valid_signature(s)) {
        part["thoughtSignature"] = json!(s);
    }
    part
}

fn valid_signature(s: &str) -> bool {
    let unpadded = s.trim_end_matches('=');
    s.len().is_multiple_of(4)
        && !unpadded.is_empty()
        && s.len() - unpadded.len() <= 2
        && unpadded
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'_' | b'-'))
}

fn inline(mime_type: &str, data: &str) -> Value {
    json!({"inlineData":{"mimeType":mime_type,"data":data}})
}

fn image_parts(blocks: &[ContentBlock], image: bool, placeholder: &str) -> Vec<Value> {
    let mut parts = vec![];
    let mut already = false;
    for block in blocks {
        match block {
            ContentBlock::Text { text, .. } => {
                parts.push(json!({"text":text}));
                already = text == placeholder;
            }
            ContentBlock::Image { data, mime_type } if image => parts.push(inline(mime_type, data)),
            ContentBlock::Image { .. } if !already => {
                parts.push(json!({"text":placeholder}));
                already = true;
            }
            _ => {}
        }
    }
    parts
}

pub(crate) fn system(context: &Context) -> (String, Vec<&felan_models::Tool>) {
    use indexmap::IndexMap;
    let mut prompt = Vec::new();
    let mut sections = IndexMap::new();
    let mut tools = IndexMap::new();
    if let Some(text) = context.system_prompt.as_deref().filter(|s| !s.is_empty()) {
        prompt.push(std::borrow::Cow::Borrowed(text));
    }
    for tool in context.tools.iter().flatten() {
        tools.insert(&tool.name, tool);
    }
    for message in &context.messages {
        let Message::System(message) = message else {
            continue;
        };
        let text = system_content(&message.content);
        if !text.is_empty() {
            prompt.push(text);
        }
        for (key, value) in message.sections.iter().flatten() {
            if let Some(value) = value.as_deref() {
                sections.insert(key, value);
            } else {
                sections.shift_remove(key);
            }
        }
        for removed in message.tools_removed.iter().flatten() {
            tools.shift_remove(&removed.name);
        }
        for tool in message.tools_added.iter().flatten() {
            tools.insert(&tool.name, tool);
        }
    }
    let mut sections: Vec<_> = sections.into_iter().collect();
    sections.sort_by_key(|(name, _)| {
        if (name.starts_with('0') && name.len() > 1) || !name.bytes().all(|n| n.is_ascii_digit()) {
            return u32::MAX;
        }
        name.parse::<u32>().unwrap_or(u32::MAX)
    });
    prompt.extend(
        sections
            .into_iter()
            .map(|(_, text)| text)
            .filter(|text| !text.is_empty())
            .map(std::borrow::Cow::Borrowed),
    );
    (prompt.join("\n\n"), tools.into_values().collect())
}

fn system_content(input: &InputContent) -> std::borrow::Cow<'_, str> {
    match input {
        InputContent::Text(text) => std::borrow::Cow::Borrowed(text),
        InputContent::Blocks(blocks) => blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
            .into(),
    }
}

pub(crate) fn estimate(context: &Context) -> Result<f64, String> {
    fn tokens(chars: usize) -> f64 {
        (chars as f64 / 3.5).ceil()
    }
    fn len(text: &str) -> usize {
        text.encode_utf16().count()
    }
    fn extras<T: serde::Serialize>(entries: Option<&Vec<T>>) -> Result<f64, String> {
        Ok(match entries.filter(|entries| !entries.is_empty()) {
            Some(entries) => tokens(len(
                &felan_json::serialize(entries).map_err(|e| e.to_string())?
            )),
            None => 0.,
        })
    }
    fn blocks(content: &[ContentBlock]) -> usize {
        content
            .iter()
            .map(|part| match part {
                ContentBlock::Text { text, .. } => len(text),
                _ => 4800,
            })
            .sum()
    }

    let initial = context.system_prompt.as_deref().unwrap_or_default();
    let mut latest = if initial.is_empty() && context.tools.as_ref().is_none_or(Vec::is_empty) {
        i64::MIN
    } else {
        0
    };
    let mut usage = None;
    for (index, m) in context.messages.iter().enumerate() {
        let timestamp = match m {
            Message::System(m) => m.timestamp,
            Message::User(m) => m.timestamp,
            Message::ToolResult(m) => m.timestamp,
            Message::Assistant(m) => {
                let u = &m.usage;
                let used = if u.total_tokens != 0. {
                    u.total_tokens
                } else {
                    u.input + u.output + u.cache_read + u.cache_write
                };
                if used > 0.
                    && m.timestamp >= latest
                    && !matches!(m.stop_reason, StopReason::Error | StopReason::Aborted)
                {
                    usage = Some((index + 1, used));
                }
                m.timestamp
            }
        };
        latest = latest.max(timestamp);
    }
    let (start, mut total) = match usage {
        Some(v) => v,
        None => (0, tokens(len(initial)) + extras(context.tools.as_ref())?),
    };
    for m in &context.messages[start..] {
        total += match m {
            Message::System(m) => {
                let prompt = system_content(&m.content);
                let pieces = std::iter::once(prompt.as_ref())
                    .chain(
                        m.sections
                            .iter()
                            .flatten()
                            .filter_map(|(_, text)| text.as_deref()),
                    )
                    .filter(|text| !text.is_empty());
                let chars = pieces
                    .fold((0, false), |(sum, seen), t| {
                        (sum + len(t) + if seen { 2 } else { 0 }, true)
                    })
                    .0;
                tokens(chars) + extras(m.tools_added.as_ref())? + extras(m.tools_removed.as_ref())?
            }
            Message::User(m) => tokens(match &m.content {
                InputContent::Text(text) => len(text),
                InputContent::Blocks(parts) => blocks(parts),
            }),
            Message::ToolResult(m) => tokens(blocks(&m.content)),
            Message::Assistant(m) => {
                let mut chars = 0;
                for part in &m.content {
                    chars += match part {
                        ContentBlock::Text { text, .. } => len(text),
                        ContentBlock::Thinking { thinking, .. } => len(thinking),
                        ContentBlock::ToolCall {
                            name, arguments, ..
                        } => {
                            len(name)
                                + len(&felan_json::serialize(arguments).map_err(|e| e.to_string())?)
                        }
                        ContentBlock::Image { .. } => {
                            return Err(
                                "Cannot read properties of undefined (reading 'length')".into()
                            );
                        }
                    };
                }
                tokens(chars)
            }
        };
    }
    Ok(total)
}
