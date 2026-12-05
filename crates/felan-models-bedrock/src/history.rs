use base64::{
    Engine as _, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose::STANDARD},
};
use felan_models::Model;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const EMPTY: &str = "<empty>";
const ERROR_IMAGE: &str = "(image attached after the tool results)";
const FORGIVING_BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

pub(crate) fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(crate) fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn blank(text: &str) -> bool {
    text.trim_matches(|c| matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')).is_empty()
}

pub(crate) fn decode_base64(data: &str) -> Result<Vec<u8>, String> {
    let clean: String = data
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\x0c' | '\r' | ' '))
        .collect();
    if clean.contains('=') && !clean.len().is_multiple_of(4) {
        return Err("Invalid character".into());
    }
    FORGIVING_BASE64.decode(clean).map_err(|error| match error {
        base64::DecodeError::InvalidLength(_) => {
            "The string to be decoded is not correctly encoded.".into()
        }
        _ => "Invalid character".into(),
    })
}

fn image(block: &Value) -> Result<Value, String> {
    let mime = s(&block["mimeType"]);
    let format = match mime {
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => return Err(format!("Unknown image type: {mime}")),
    };
    let data = STANDARD.encode(decode_base64(s(&block["data"]))?);
    Ok(json!({"source":{"bytes":data},"format":format}))
}

fn tool_id(id: &str) -> String {
    id.encode_utf16()
        .take(64)
        .map(|c| match c {
            45 | 48..=57 | 65..=90 | 95 | 97..=122 => (c as u8).into(),
            _ => '_',
        })
        .collect()
}

fn replace_images(blocks: &mut Vec<Value>, label: &str) {
    let mut previous = false;
    blocks.retain_mut(|block| {
        if block["type"] == "image" {
            *block = json!({"type":"text","text":label});
            !std::mem::replace(&mut previous, true)
        } else {
            previous = block["text"] == label;
            true
        }
    });
}

fn transform(messages: Vec<Value>, model: &Model) -> Vec<Value> {
    let mut ids = HashMap::new();
    let mut results = HashSet::new();
    let mut pending = Vec::new();
    let mut out = Vec::with_capacity(messages.len());
    let vision = model.input.iter().any(|kind| kind == "image");
    for mut message in messages.into_iter().chain([Value::Null]) {
        let role = s(&message["role"]).to_owned();
        if matches!(role.as_str(), "assistant" | "user" | "") {
            for (id, name) in pending.drain(..) {
                if !results.contains(&id) {
                    out.push(json!({"role":"toolResult","toolCallId":id,"toolName":name,"content":[{"type":"text","text":"No result provided"}],"isError":true}));
                }
            }
            results.clear();
        }
        if message.is_null() {
            break;
        }
        if !vision
            && matches!(role.as_str(), "user" | "toolResult")
            && let Some(content) = message["content"].as_array_mut()
        {
            let label = if role == "user" {
                "(image omitted: model does not support images)"
            } else {
                "(tool image omitted: model does not support images)"
            };
            replace_images(content, label);
        }
        match role.as_str() {
            "assistant" => {
                let same = message["provider"] == model.provider
                    && message["api"] == model.api
                    && message["model"] == model.id;
                let skipped = matches!(s(&message["stopReason"]), "error" | "aborted");
                if let Some(content) = message["content"].as_array_mut() {
                    content.retain(|b| b["type"] != "thinking" || same);
                    for block in content.iter_mut().filter(|b| b["type"] == "toolCall") {
                        if !same {
                            let id = s(&block["id"]);
                            let normalized = tool_id(id);
                            if normalized != id {
                                ids.insert(id.to_owned(), normalized.clone());
                                block["id"] = normalized.into();
                            }
                        }
                        if !skipped {
                            pending
                                .push((s(&block["id"]).to_owned(), s(&block["name"]).to_owned()));
                        }
                    }
                }
                if skipped {
                    continue;
                }
            }
            "toolResult" => {
                if let Some(id) = ids.get(s(&message["toolCallId"])) {
                    message["toolCallId"] = json!(id);
                }
                results.insert(s(&message["toolCallId"]).to_owned());
            }
            _ => {}
        }
        out.push(message);
    }
    out
}

fn text_blocks(blocks: &[Value]) -> Result<Vec<Value>, String> {
    let mut content = Vec::with_capacity(blocks.len());
    for block in blocks {
        match s(&block["type"]) {
            "image" => content.push(json!({"image":image(block)?})),
            "text" if !blank(s(&block["text"])) => content.push(json!({"text":block["text"]})),
            _ => {}
        }
    }
    if content.is_empty() {
        content.push(json!({"text":EMPTY}));
    }
    Ok(content)
}

fn remove_empty_keys(value: &Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.iter().map(remove_empty_keys).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .filter(|(k, _)| !k.is_empty())
                .map(|(k, v)| (k.clone(), remove_empty_keys(v)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn assistant_blocks(content: &[Value], model: &Model, claude: bool) -> Vec<Value> {
    let replay = !model
        .compat
        .as_ref()
        .and_then(|c| c.get("supportsReasoningReplay"))
        .is_some_and(|v| v == false);
    content.iter().filter_map(|b| {
        let signature = s(&b["thinkingSignature"]);
        let thinking = s(&b["thinking"]);
        Some(match s(&b["type"]) {
            "text" if !blank(s(&b["text"])) => json!({"text":b["text"]}),
            "toolCall" => json!({"toolUse":{"toolUseId":b["id"],"name":b["name"],"input":remove_empty_keys(&b["arguments"])}}),
            "thinking" if replay && b["redacted"] == true => {
                let bytes = decode_base64(signature).ok().filter(|v| !v.is_empty())?;
                json!({"reasoningContent":{"redactedContent":STANDARD.encode(bytes)}})
            }
            "thinking" if replay && !blank(thinking) => {
                if !claude { json!({"reasoningContent":{"reasoningText":{"text":thinking}}}) }
                else if blank(signature) { json!({"text":thinking}) }
                else { json!({"reasoningContent":{"reasoningText":{"text":thinking,"signature":signature}}}) }
            }
            _ => return None,
        })
    }).collect()
}

fn tool_result(
    mut message: Value,
    claude: bool,
    trailing: &mut Vec<Value>,
) -> Result<Value, String> {
    let error = message["isError"] == true;
    let id = s(&message["toolCallId"]);
    if error && claude {
        let blocks = arr(&message["content"]);
        if blocks.iter().any(|b| b["type"] == "image") {
            trailing.push(json!({"text":format!("Images from the error result of tool call {id} ({}):", s(&message["toolName"]))}));
            for block in blocks.iter().filter(|b| b["type"] == "image") {
                trailing.push(json!({"image":image(block)?}));
            }
            if let Some(blocks) = message["content"].as_array_mut() {
                replace_images(blocks, ERROR_IMAGE);
            }
        }
    }
    Ok(
        json!({"toolResult":{"toolUseId":message["toolCallId"],"content":text_blocks(arr(&message["content"]))?,"status":if error { "error" } else { "success" }}}),
    )
}

pub(crate) fn convert(
    messages: Vec<Value>,
    model: &Model,
    claude: bool,
    cache: Option<&Value>,
) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    let mut messages = transform(messages, model).into_iter().peekable();
    while let Some(message) = messages.next() {
        match s(&message["role"]) {
            "user" => {
                let content = &message["content"];
                let content = if let Some(text) = content.as_str() {
                    vec![json!({"text":if blank(text) { EMPTY } else { text }})]
                } else {
                    text_blocks(arr(content))?
                };
                out.push(("user", content));
            }
            "assistant" => {
                let content = assistant_blocks(arr(&message["content"]), model, claude);
                if !content.is_empty() {
                    out.push(("assistant", content));
                }
            }
            "toolResult" => {
                let mut trailing = Vec::new();
                let mut content = vec![tool_result(message, claude, &mut trailing)?];
                while let Some(next) = messages.next_if(|m| m["role"] == "toolResult") {
                    content.push(tool_result(next, claude, &mut trailing)?);
                }
                content.extend(trailing);
                out.push(("user", content));
            }
            _ => {}
        }
    }
    if let Some(cache) = cache
        && let Some(("user", content)) = out.last_mut()
    {
        content.push(cache.clone());
    }
    Ok(out
        .into_iter()
        .map(|(role, content)| json!({"role":role,"content":content}))
        .collect())
}
