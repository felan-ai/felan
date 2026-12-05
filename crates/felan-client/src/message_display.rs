use felan_protocol::{MESSAGE_DISPLAY_ID, wire};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    Result,
    reducer::{items, string},
};

pub fn projected_native_message(message: &Value) -> Result<Option<Value>> {
    let parts = items(&message["content"]);
    let timestamp = &message["timestamp"];
    if message["role"] == "custom" {
        let detail = &message["details"];
        let text_parts = || parts.iter().filter(|p| p["type"] == "text");
        match string(&message["customType"]) {
            kind @ ("felan-execution-completion" | "felan-background-bash-completion") => {
                let content = text_parts()
                    .map(|p| json!({"type": "text", "text": p["text"]}))
                    .collect::<Vec<_>>();
                let mut projected = json!({"role": "custom", "customType": kind, "timestamp": timestamp, "display": true, "details": detail, "content": content});
                if message.get("details").is_none()
                    && let Some(map) = projected.as_object_mut()
                {
                    map.shift_remove("details");
                }
                return Ok(Some(projected));
            }
            "bashExecution" => {
                let exit = detail.get("exitCode");
                if !detail["command"].is_string()
                    || !exit.is_some_and(|n| {
                        n.is_null()
                            || n.as_f64().is_some_and(|n| {
                                n.fract() == 0. && n.abs() <= 9_007_199_254_740_991.
                            })
                    })
                    || ["cancelled", "truncated", "excludeFromContext"]
                        .iter()
                        .any(|key| !detail[key].is_boolean())
                    || detail.get("fullOutputPath").is_some_and(|v| !v.is_string())
                {
                    return Ok(None);
                }
                let output = text_parts()
                    .map(|p| string(&p["text"]))
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut projected = json!({"role": "bashExecution", "timestamp": timestamp, "command": detail["command"], "output": output});
                if let Some(exit) = exit.filter(|v| !v.is_null()) {
                    projected["exitCode"] = exit.clone();
                }
                for key in ["cancelled", "truncated", "excludeFromContext"] {
                    projected[key] = detail[key].clone();
                }
                if !string(&detail["fullOutputPath"]).is_empty() {
                    projected["fullOutputPath"] = detail["fullOutputPath"].clone();
                }
                return Ok(Some(projected));
            }
            _ => {}
        }
    }
    let role = string(&message["role"]);
    let display = if role == "user" {
        None
    } else {
        wire::read_message_display(&message["details"])?
    };
    let mut result = match (role, display) {
        ("user", _) => json!({"role": "user", "timestamp": timestamp}),
        ("assistant", Some(display)) if display["kind"] == "assistant" => assistant(display),
        ("tool", Some(display)) if display["kind"] == "tool" => {
            let mut matching = parts.iter().filter(|p| p["type"] == "tool_result");
            let Some(result) = matching.next().filter(|_| matching.next().is_none()) else {
                return Ok(None);
            };
            json!({"role": "toolResult", "toolCallId": result["id"], "toolName": display["name"], "timestamp": display["timestamp"]})
        }
        _ => return Ok(None),
    };
    let mut content = Vec::new();
    for part in parts {
        content.push(match (role, string(&part["type"])) {
            ("user" | "assistant", "text") | ("tool", "tool_result") => json!({"type": "text", "text": part["text"]}),
            ("user", "image") => json!({"type": "image", "data": part["data"], "mimeType": part["mimeType"]}),
            ("tool", "image") => json!({"type": "image", "mimeType": part["mimeType"], "data": part["data"]}),
            ("assistant", "thinking") => json!({"type": "thinking", "thinking": part["text"]}),
            ("assistant", "tool_call") if part["arguments"].is_object() => json!({"type": "toolCall", "id": part["id"], "name": part["name"], "arguments": part["arguments"]}),
            _ => return Ok(None),
        });
    }
    result["content"] = Value::Array(content);
    if let Some(part) = parts.iter().find(|p| p["type"] == "tool_result") {
        result["isError"] = part["isError"].clone();
        if let Some(details) = part.get("details") {
            result["details"] = details.clone();
        }
    }
    Ok(Some(result))
}

fn assistant(display: Value) -> Value {
    let mut result = json!({"role": "assistant"});
    if let Value::Object(map) = display {
        for (key, value) in map {
            if key != "kind" {
                result[key] = value;
            }
        }
    }
    result
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamingPart<'a> {
    Text { text: &'a str },
    Thinking { thinking: &'a str },
}

fn stream_part(stream: &Value) -> StreamingPart<'_> {
    let text = string(&stream["text"]);
    if stream["kind"] == "thinking" {
        StreamingPart::Thinking { thinking: text }
    } else {
        StreamingPart::Text { text }
    }
}

fn is_completed(snapshot: &Value, id: &Value) -> bool {
    items(&snapshot["history"]["entries"])
        .iter()
        .any(|m| m["id"] == *id)
}

fn suffix(id: &str, message: &str) -> String {
    let start = message.encode_utf16().count() + 1;
    if id.is_ascii() {
        return id.get(start..).unwrap_or_default().into();
    }
    String::from_utf16_lossy(&id.encode_utf16().skip(start).collect::<Vec<_>>())
}

pub fn projected_streaming_content(snapshot: &Value) -> Vec<StreamingPart<'_>> {
    let mut groups = IndexMap::<&str, Vec<(f64, &Value)>>::new();
    for stream in items(&snapshot["activeStreams"]) {
        if is_completed(snapshot, &stream["message"]) {
            continue;
        }
        let message = string(&stream["message"]);
        let suffix = suffix(string(&stream["id"]), message);
        let n = suffix.trim();
        let index = if n.is_empty() {
            0.
        } else {
            n.parse().unwrap_or(f64::NAN)
        };
        groups.entry(message).or_default().push((index, stream));
    }
    groups
        .into_values()
        .flat_map(|mut group| {
            for i in 1..group.len() {
                let mut at = i;
                while at > 0 && group[at].0 < group[at - 1].0 {
                    group.swap(at, at - 1);
                    at -= 1;
                }
            }
            group.into_iter().map(|(_, v)| stream_part(v))
        })
        .collect()
}

pub fn projected_streaming_message(snapshot: &Value) -> Result<Option<Value>> {
    let Some(item) = items(&snapshot["presentation"])
        .iter()
        .find(|v| v["id"] == MESSAGE_DISPLAY_ID && v["kind"] == "message_display")
    else {
        return Ok(None);
    };
    let mut active = wire::parse_active_message_display(&item["data"])?;
    if is_completed(snapshot, &active["message"]) {
        return Ok(None);
    }
    let message = string(&active["message"]);
    let mut parts = Vec::new();
    for stream in items(&snapshot["activeStreams"])
        .iter()
        .filter(|v| v["message"] == message)
    {
        let id = string(&stream["id"]);
        let Some(index) = id
            .strip_prefix(message)
            .and_then(|id| id.strip_prefix(':'))
            .and_then(|n| n.parse::<u64>().ok())
        else {
            return Ok(None);
        };
        if index > 9_007_199_254_740_991
            || id != format!("{message}:{index}")
            || parts.iter().any(|(i, _)| *i == index)
        {
            return Ok(None);
        }
        parts.push((index, stream_part(stream)));
    }
    parts.sort_unstable_by_key(|(index, _)| *index);
    let mut result = assistant(active["display"].take());
    result["content"] =
        serde_json::to_value(parts.into_iter().map(|(_, part)| part).collect::<Vec<_>>())?;
    Ok(Some(result))
}
