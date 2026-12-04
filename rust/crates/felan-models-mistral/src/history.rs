use crate::trim;
use felan_models::{Model, transcript};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const IMAGE_OMITTED: &str = "(image omitted: model does not support images)";
const TOOL_IMAGE_OMITTED: &str = "(tool image omitted: model does not support images)";

pub(crate) fn messages(history: &[Value], model: &Model) -> Vec<Value> {
    let mut result = Vec::with_capacity(history.len());
    let mut ids = ToolIds::default();
    let mut pending = Vec::new();
    let mut answered = HashSet::new();
    let mut held = Vec::new();
    let vision = model.input.iter().any(|v| v == "image");
    let flush = |result: &mut Vec<Value>,
                 pending: &mut Vec<(String, String)>,
                 answered: &mut HashSet<String>,
                 held: &mut Vec<Value>| {
        for (id, name) in pending.drain(..) {
            if !answered.contains(&id) {
                result.push(tool_result(
                    &id,
                    &name,
                    "[tool error] No result provided".into(),
                    [],
                ));
            }
        }
        answered.clear();
        result.append(held);
    };
    let mut leading = true;
    for msg in history {
        let content = &msg["content"];
        match msg["role"].as_str() {
            Some("system") => {
                let text = transcript::system_text(msg, !leading);
                leading = false;
                if !text.is_empty() {
                    let system = json!({"role":"system", "content":text});
                    if pending.is_empty() {
                        result.push(system);
                    } else {
                        held.push(system);
                    }
                }
            }
            Some("user") => {
                flush(&mut result, &mut pending, &mut answered, &mut held);
                leading = false;
                if let Some(text) = content.as_str() {
                    result.push(json!({"role":"user", "content":text}));
                    continue;
                }
                let parts: Vec<_> = image_aware(content, vision, IMAGE_OMITTED)
                    .filter_map(|b| match b["type"].as_str() {
                        Some("text") => Some(text_block(s(&b["text"]))),
                        Some("image") if vision => Some(image(&b)),
                        _ => None,
                    })
                    .collect();
                if !parts.is_empty() {
                    result.push(json!({"role":"user", "content":parts}));
                }
            }
            Some("assistant") => {
                flush(&mut result, &mut pending, &mut answered, &mut held);
                let same = msg["api"] == model.api
                    && msg["provider"] == model.provider
                    && msg["model"] == model.id;
                let errored = matches!(s(&msg["stopReason"]), "error" | "aborted");
                leading &= errored;
                let mut parts = vec![];
                let mut calls = vec![];
                for block in blocks(content) {
                    match s(&block["type"]) {
                        "text" => {
                            let text = s(&block["text"]);
                            if !trim(text).is_empty() {
                                parts.push(text_block(text));
                            }
                        }
                        "thinking" => {
                            let text = s(&block["thinking"]);
                            if same && !trim(text).is_empty() {
                                parts.push(
                                    json!({"type":"thinking", "thinking":[text_block(text)]}),
                                );
                            }
                        }
                        "toolCall" => {
                            let original = s(&block["id"]);
                            let id = if same {
                                original
                            } else {
                                ids.normalize(original)
                            };
                            if !errored {
                                let name = s(&block["name"]);
                                pending.push((id.into(), name.into()));
                                calls.push(json!({"id":id,"type":"function","function":{
                                    "name":name,"arguments":felan_json::to_string(&block["arguments"]),
                                },"index":0}));
                            }
                        }
                        _ => calls.push(
                            json!({"type":"function","function":{"arguments":"{}"},"index":0}),
                        ),
                    }
                }
                if !errored && (!parts.is_empty() || !calls.is_empty()) {
                    let mut message = json!({"role":"assistant","prefix":false});
                    if !parts.is_empty() {
                        message["content"] = json!(parts);
                    }
                    if !calls.is_empty() {
                        message["toolCalls"] = json!(calls);
                    }
                    result.push(message);
                }
            }
            Some("toolResult") => {
                leading = false;
                let original = s(&msg["toolCallId"]);
                let id = ids.forward.get(original).map_or(original, String::as_str);
                answered.insert(id.into());
                let mut text = String::new();
                for (i, part) in image_aware(content, vision, TOOL_IMAGE_OMITTED)
                    .filter(|b| b["type"] == "text")
                    .enumerate()
                {
                    if i != 0 {
                        text.push('\n');
                    }
                    text.push_str(s(&part["text"]));
                }
                let images = blocks(content).filter(|b| vision && b["type"] == "image");
                let prefix = if msg["isError"] == true {
                    "[tool error] "
                } else {
                    ""
                };
                let text = trim(&text);
                let body = if !text.is_empty() {
                    text
                } else if images.clone().next().is_some() {
                    "(see attached image)"
                } else {
                    "(no tool output)"
                };
                result.push(tool_result(
                    id,
                    s(&msg["toolName"]),
                    format!("{prefix}{body}"),
                    images,
                ));
            }
            _ => {}
        }
    }
    flush(&mut result, &mut pending, &mut answered, &mut held);
    result
}

fn blocks(value: &Value) -> impl Iterator<Item = &Value> + Clone {
    value.as_array().into_iter().flatten()
}

fn image_aware<'a>(
    content: &'a Value,
    vision: bool,
    label: &'static str,
) -> impl Iterator<Item = std::borrow::Cow<'a, Value>> {
    let mut previous = false;
    blocks(content).filter_map(move |block| {
        if !vision && block["type"] == "image" {
            (!std::mem::replace(&mut previous, true))
                .then(|| std::borrow::Cow::Owned(text_block(label)))
        } else {
            previous = block["text"] == label;
            Some(std::borrow::Cow::Borrowed(block))
        }
    })
}

fn tool_result<'a>(
    id: &str,
    name: &str,
    text: String,
    images: impl IntoIterator<Item = &'a Value>,
) -> Value {
    let content: Vec<_> = std::iter::once(text_block(text))
        .chain(images.into_iter().map(image))
        .collect();
    json!({"role":"tool","toolCallId":id,"name":name,"content":content})
}

fn text_block(text: impl Into<String>) -> Value {
    json!({"type":"text","text":text.into()})
}

fn image(block: &Value) -> Value {
    json!({"type":"image_url","imageUrl":format!("data:{};base64,{}", s(&block["mimeType"]), s(&block["data"]))})
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

#[derive(Default)]
struct ToolIds {
    forward: HashMap<String, String>,
    reverse: HashSet<String>,
}

impl ToolIds {
    fn normalize(&mut self, id: &str) -> &str {
        self.forward.entry(id.into()).or_insert_with(|| {
            let mut attempt = 0;
            loop {
                let candidate = derive_id(id, attempt);
                if self.reverse.insert(candidate.clone()) {
                    break candidate;
                }
                attempt += 1;
            }
        })
    }
}

pub(crate) fn derive_id(id: &str, attempt: usize) -> String {
    let normalized: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
    if attempt == 0 && normalized.len() == 9 {
        return normalized;
    }
    let seed = if normalized.is_empty() {
        id
    } else {
        &normalized
    };
    let mut h1 = 0xdead_beef_u32;
    let mut h2 = 0x41c6_ce57_u32;
    let suffix = (attempt != 0).then(|| format!(":{attempt}"));
    for c in seed
        .encode_utf16()
        .chain(suffix.iter().flat_map(|s| s.encode_utf16()))
    {
        h1 = (h1 ^ u32::from(c)).wrapping_mul(2654435761);
        h2 = (h2 ^ u32::from(c)).wrapping_mul(1597334677);
    }
    h1 = (h1 ^ (h1 >> 16)).wrapping_mul(2246822507) ^ (h2 ^ (h2 >> 13)).wrapping_mul(3266489909);
    h2 = (h2 ^ (h2 >> 16)).wrapping_mul(2246822507) ^ (h1 ^ (h1 >> 13)).wrapping_mul(3266489909);
    let mut text = base36(h2);
    text.push_str(&base36(h1));
    text.truncate(9.min(text.len()));
    text
}

fn base36(mut n: u32) -> String {
    let mut digits = Vec::with_capacity(7);
    loop {
        digits.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize] as char);
        n /= 36;
        if n == 0 {
            return digits.into_iter().rev().collect();
        }
    }
}
