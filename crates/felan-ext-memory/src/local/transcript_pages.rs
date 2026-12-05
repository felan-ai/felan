use serde::Serialize;
use serde_json::{Map, Value, json};

use super::history::{MemoryHistorySnapshot, clip_utf16, safe_memory_text, utf16_len};

const PAGE_BYTES: usize = 96 * 1024;
const TEXT_LIMITS: [usize; 2] = [8 * 1024, 1024];
const FALLBACK_TEXT_LIMIT: usize = 2 * 1024;

#[derive(Serialize)]
pub struct MemoryTranscriptPage {
    pub markdown: String,
    pub data: Value,
}

pub fn memory_transcript_pages(snapshot: MemoryHistorySnapshot) -> Vec<MemoryTranscriptPage> {
    let details = memory_run_details(&snapshot);
    let mut groups = Vec::<Vec<(Value, usize)>>::new();
    for message in snapshot.messages {
        let message = display_message(message);
        let bytes = json_bytes(&message);
        if message["role"] == "toolResult"
            && let Some(group) = groups.last_mut()
        {
            group.push((message, bytes));
        } else {
            groups.push(vec![(message, bytes)]);
        }
    }
    let mut pages = Vec::new();
    let mut page = Vec::new();
    let mut bytes = 0;
    let mut add = |group: Vec<(Value, usize)>, size| {
        if !page.is_empty() && bytes + size > PAGE_BYTES {
            pages.push(std::mem::take(&mut page));
            bytes = 0;
        }
        page.extend(group.into_iter().map(|(message, _)| message));
        bytes += size;
    };
    for group in groups {
        let total = group.iter().map(|(_, size)| size).sum();
        if total <= PAGE_BYTES {
            add(group, total);
        } else {
            for (message, size) in group {
                add(vec![(message, size)], size);
            }
        }
    }
    if !page.is_empty() || pages.is_empty() {
        pages.push(page);
    }
    let count = pages.len();
    let cwd = &snapshot.session.session.cwd;
    pages.into_iter().enumerate().map(|(index, messages)| MemoryTranscriptPage {
        markdown: page_markdown(&details, &messages, index + 1, count),
        data: json!({"transcript": {"cwd": cwd, "page": index + 1, "pages": count, "details": details, "messages": messages}}),
    }).collect()
}

fn memory_run_details(snapshot: &MemoryHistorySnapshot) -> Vec<String> {
    let cwd = safe_memory_text(&snapshot.session.session.cwd);
    let status = snapshot.metadata.as_ref().map_or_else(
        || "unknown".into(),
        |m| format!("{} · Phase: {}", text(&m["status"]), text(&m["phase"])),
    );
    let mut details = vec![format!("Project: {cwd}"), format!("Status: {status}")];
    if let Some(metadata) = &snapshot.metadata {
        let mut started = format!(
            "Started: {}",
            safe_memory_text(text(&metadata["startedAt"]))
        );
        if let Some(finished) = metadata["finishedAt"].as_str().filter(|s| !s.is_empty()) {
            started.push_str(&format!(" · Finished: {}", safe_memory_text(finished)));
        }
        details.push(started);
        if let Some(model) = metadata.get("model") {
            let name = format!("{}/{}", text(&model["provider"]), text(&model["id"]));
            details.push(format!("Model: {}", safe_memory_text(&name)));
        }
        if let Some(error) = metadata["error"].as_str().filter(|s| !s.is_empty()) {
            details.push(format!("Error: {}", safe_memory_text(error)));
        }
    }
    details.extend(
        snapshot
            .diagnostics
            .iter()
            .map(|line| safe_memory_text(line)),
    );
    if snapshot.messages.is_empty() {
        details.push(
            "No messages were retained. The run may have stopped before the worker started.".into(),
        );
    } else if !snapshot
        .messages
        .iter()
        .any(|message| message["role"] == "assistant")
    {
        details.push("No assistant response was retained.".into());
    }
    details
}

fn display_message(mut message: Value) -> Value {
    if let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut) {
        for block in blocks {
            if block["type"] == "image" {
                *block = json!({"type":"text","text":"[image omitted]"});
            }
        }
    }
    for limit in TEXT_LIMITS {
        let clipped = clip(&message, limit);
        if json_bytes(&clipped) <= PAGE_BYTES {
            return clipped;
        }
    }
    let mut fallback = Map::new();
    for key in [
        "role",
        "timestamp",
        "toolCallId",
        "toolName",
        "isError",
        "stopReason",
    ] {
        if let Some(value) = message.get(key) {
            fallback.insert(key.into(), value.clone());
        }
    }
    fallback.insert(
        "role".into(),
        json!(message["role"].as_str().unwrap_or("undefined")),
    );
    fallback.insert("content".into(), json!([{"type":"text","text":"This message is too large to display. The retained transcript is unchanged."}]));
    let fallback = Value::Object(fallback);
    if json_bytes(&fallback) <= PAGE_BYTES {
        fallback
    } else {
        json!({"role": clip_utf16(text(&fallback["role"]), 1024), "content": fallback["content"]})
    }
}

fn clip(value: &Value, limit: usize) -> Value {
    match value {
        Value::String(s) => {
            let length = utf16_len(s);
            if length > limit {
                json!(format!(
                    "{}\n… [{} characters truncated for display]",
                    clip_utf16(s, limit),
                    length - limit
                ))
            } else {
                value.clone()
            }
        }
        Value::Array(values) => {
            Value::Array(values.iter().map(|value| clip(value, limit)).collect())
        }
        Value::Object(values) => Value::Object(
            values
                .iter()
                .map(|(key, value)| (key.clone(), clip(value, limit)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn page_markdown(details: &[String], messages: &[Value], page: usize, count: usize) -> String {
    let mut markdown = format!(
        "Page {page} of {count}\n\n{}",
        details
            .iter()
            .map(|line| format!("- {}", escape_markdown(line)))
            .collect::<Vec<_>>()
            .join("\n")
    );
    for message in messages {
        let content = &message["content"];
        let blocks = content
            .as_array()
            .map_or_else(|| std::slice::from_ref(content), Vec::as_slice);
        let mut body = Vec::new();
        for block in blocks {
            if let Some(s) = block.as_str().or_else(|| {
                if block["type"] == "text" {
                    block["text"].as_str()
                } else {
                    None
                }
            }) {
                body.push(fallback_text(s));
            } else if block["type"] == "toolCall"
                && let Some(name) = block["name"].as_str()
            {
                body.push(format!("Tool call: {}", escape_markdown(name)));
            }
        }
        let heading = match message["role"].as_str() {
            Some("toolResult") => {
                let mut heading = "Tool result".to_owned();
                if let Some(name) = message["toolName"].as_str() {
                    heading.push_str(": ");
                    heading.push_str(name);
                }
                if message["isError"] == true {
                    heading.push_str(" (error)")
                }
                heading
            }
            Some("user") => "User".into(),
            Some("assistant") => "Assistant".into(),
            Some(role) => role.into(),
            None => "undefined".into(),
        };
        let body = body.join("\n\n");
        markdown.push_str(&format!(
            "\n\n### {}\n\n{}",
            escape_markdown(&heading),
            if body.is_empty() { "(no text)" } else { &body }
        ));
    }
    if messages.is_empty() {
        markdown.push_str("\n\nNo retained messages.");
    }
    markdown
}

fn fallback_text(value: &str) -> String {
    let clipped = clip_utf16(value, FALLBACK_TEXT_LIMIT);
    let mut text = escape_markdown(clipped);
    if clipped.len() < value.len() {
        text.push_str(" …");
    }
    text
}

fn escape_markdown(value: &str) -> String {
    let mut result = String::new();
    for c in value.chars() {
        match c {
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '&' => result.push_str("&amp;"),
            '\\' | '`' | '*' | '_' | '{' | '}' | '[' | ']' | '(' | ')' | '!' | '#' | '|' => {
                result.push('\\');
                result.push(c);
            }
            _ => result.push(c),
        }
    }
    result
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn json_bytes(value: &Value) -> usize {
    felan_json::to_string(value).len()
}
