use crate::{SessionEntry, source::millis, text};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedSessionEntry {
    pub source_entry: SessionEntry,
    pub messages: Vec<Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProjection {
    pub entries: Vec<ProjectedSessionEntry>,
    pub messages: Vec<Value>,
    pub thinking_level: String,
    pub model: Option<Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionContext {
    pub messages: Vec<Value>,
    pub thinking_level: String,
    pub model: Option<Value>,
}

impl From<SessionProjection> for SessionContext {
    fn from(p: SessionProjection) -> Self {
        Self {
            messages: p.messages,
            thinking_level: p.thinking_level,
            model: p.model,
        }
    }
}

/// Pi treats an omitted leaf as the last entry and an explicit null as an empty path.
#[derive(Copy, Clone, Debug)]
pub enum Leaf<'a> {
    Last,
    Root,
    Id(&'a str),
}

pub(crate) fn walk<'a>(
    mut entry: Option<&'a Value>,
    lookup: impl Fn(&str) -> Option<&'a Value>,
) -> Vec<&'a Value> {
    let mut path = Vec::new();
    let mut seen = HashSet::new();
    while let Some(e) = entry {
        if !seen.insert(text(e, "id")) {
            break;
        }
        path.push(e);
        entry = e["parentId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .and_then(&lookup);
    }
    path.reverse();
    path
}

fn path<'a>(entries: &'a [SessionEntry], leaf: Leaf<'_>) -> Vec<&'a SessionEntry> {
    let index: HashMap<_, _> = entries.iter().map(|e| (text(e, "id"), e)).collect();
    let selected = match leaf {
        Leaf::Root => None,
        Leaf::Last => entries.last(),
        Leaf::Id(id) => index.get(id).copied().or(entries.last()),
    };
    walk(selected, |id| index.get(id).copied())
}

pub fn get_latest_compaction_entry(entries: &[SessionEntry]) -> Option<&SessionEntry> {
    entries.iter().rev().find(|e| e["type"] == "compaction")
}

pub(crate) fn context_path<'a>(path: &[&'a SessionEntry]) -> Vec<&'a SessionEntry> {
    let Some(i) = path.iter().rposition(|e| e["type"] == "compaction") else {
        return path.to_vec();
    };
    let comp = path[i];
    let mut out = vec![comp];
    out.extend(
        path[..i]
            .iter()
            .copied()
            .skip_while(|e| e["id"] != comp["firstKeptEntryId"])
            .filter(|e| !(e["type"] == "message" && e["message"]["role"] == "system")),
    );
    out.extend_from_slice(&path[i + 1..]);
    out
}

pub fn build_context_entries<'a>(
    entries: &'a [SessionEntry],
    leaf: Leaf<'_>,
) -> Vec<&'a SessionEntry> {
    context_path(&path(entries, leaf))
}

fn copy_field(dst: &mut Value, key: &str, src: &Value, src_key: &str) {
    if let Some(v) = src.get(src_key) {
        dst[key] = v.clone();
    }
}

pub fn session_entry_to_context_messages(e: &SessionEntry) -> Vec<Value> {
    let mut out = Vec::new();
    let mut m = match text(e, "type") {
        "message" => {
            let mut m = e["message"].clone();
            if m["content"].is_null() {
                match text(&m, "role") {
                    "system" => m["content"] = json!(""),
                    "user" | "assistant" | "toolResult" => m["content"] = json!([]),
                    _ => {}
                }
            }
            return vec![m];
        }
        "custom_message" => {
            let mut m = json!({"role":"custom"});
            copy_field(&mut m, "customType", e, "customType");
            m["content"] = if e["content"].is_null() {
                json!([])
            } else {
                e["content"].clone()
            };
            for k in ["display", "details"] {
                copy_field(&mut m, k, e, k);
            }
            m
        }
        "branch_summary" if !text(e, "summary").is_empty() => {
            let mut m = json!({"role":"branchSummary","summary":e["summary"]});
            copy_field(&mut m, "fromId", e, "fromId");
            m
        }
        "compaction" => {
            if e["systemMessage"].is_object() {
                out.push(e["systemMessage"].clone());
            }
            let mut m = json!({"role":"compactionSummary"});
            for k in ["summary", "tokensBefore"] {
                copy_field(&mut m, k, e, k);
            }
            m
        }
        _ => return out,
    };
    m["timestamp"] = json!(millis(text(e, "timestamp")));
    out.push(m);
    out
}

pub(crate) fn edited_content(role: &str, content: &Value) -> Value {
    if matches!(role, "assistant" | "toolResult") && content.is_string() {
        json!([{"type":"text","text":content}])
    } else {
        content.clone()
    }
}

pub fn project_context_entry(e: &SessionEntry, edit: Option<&SessionEntry>) -> Vec<Value> {
    let mut messages = session_entry_to_context_messages(e);
    if let Some(edit) = edit {
        let replacement = &edit["replacement"];
        if replacement.is_null() {
            return Vec::new();
        }
        for m in &mut messages {
            let role = text(m, "role");
            if matches!(role, "user" | "assistant" | "toolResult" | "custom") {
                m["content"] = edited_content(role, &replacement["content"]);
            }
        }
    }
    messages
}

fn selection(path: &[&SessionEntry]) -> (String, Option<Value>) {
    let mut thinking_level = None;
    let mut model = None;
    for &e in path.iter().rev() {
        match text(e, "type") {
            "thinking_level_change" if thinking_level.is_none() => {
                thinking_level = Some(text(e, "thinkingLevel").into());
            }
            "model_change" | "message" if model.is_none() => {
                let (src, key) = if e["type"] == "model_change" {
                    (e, "modelId")
                } else if e["message"]["role"] == "assistant" {
                    (&e["message"], "model")
                } else {
                    continue;
                };
                let mut m = json!({});
                copy_field(&mut m, "provider", src, "provider");
                copy_field(&mut m, "modelId", src, key);
                model = Some(m);
            }
            _ => {}
        }
        if thinking_level.is_some() && model.is_some() {
            break;
        }
    }
    (thinking_level.unwrap_or_else(|| "off".into()), model)
}

fn context_messages<'a>(
    path: &[&'a SessionEntry],
) -> impl Iterator<Item = (&'a SessionEntry, Vec<Value>)> + use<'a> {
    let context = context_path(path);
    let edits: HashMap<_, _> = context
        .iter()
        .copied()
        .filter(|e| e["type"] == "context_edit")
        .map(|e| (text(e, "targetId"), e))
        .collect();
    context.into_iter().enumerate().map(move |(i, e)| {
        let messages = if i > 0 && e["type"] == "compaction" {
            Vec::new()
        } else {
            project_context_entry(e, edits.get(text(e, "id")).copied())
        };
        (e, messages)
    })
}

pub(crate) fn project_context(path: &[&SessionEntry]) -> SessionContext {
    let (thinking_level, model) = selection(path);
    let messages = context_messages(path)
        .flat_map(|(_, messages)| messages)
        .collect();
    SessionContext {
        messages,
        thinking_level,
        model,
    }
}

pub(crate) fn project_path(path: &[&SessionEntry]) -> SessionProjection {
    let (thinking_level, model) = selection(path);
    let entries: Vec<_> = context_messages(path)
        .map(|(e, messages)| ProjectedSessionEntry {
            source_entry: e.clone(),
            messages,
        })
        .collect();
    let messages = entries
        .iter()
        .flat_map(|e| e.messages.iter().cloned())
        .collect();
    SessionProjection {
        entries,
        messages,
        thinking_level,
        model,
    }
}

pub fn build_session_projection(entries: &[SessionEntry], leaf: Leaf<'_>) -> SessionProjection {
    project_path(&path(entries, leaf))
}
pub fn build_session_context(entries: &[SessionEntry], leaf: Leaf<'_>) -> SessionContext {
    project_context(&path(entries, leaf))
}

pub(crate) fn content_text(content: &Value, separator: &str) -> Option<String> {
    if let Some(s) = content.as_str() {
        return Some(s.to_owned());
    }
    Some(
        content
            .as_array()?
            .iter()
            .filter(|b| b["type"] == "text")
            .map(|b| text(b, "text"))
            .collect::<Vec<_>>()
            .join(separator),
    )
}

pub(crate) fn system_checkpoint(messages: &[Value], timestamp: i64) -> Option<Value> {
    let mut content = Vec::new();
    let mut has_timestamp = false;
    let mut sections = Map::new();
    let mut tools = indexmap::IndexMap::new();
    for m in messages.iter().filter(|m| m["role"] == "system") {
        has_timestamp |= m.get("timestamp").is_some();
        if let Some(s) = content_text(&m["content"], "\n").filter(|s| !s.is_empty()) {
            content.push(s);
        }
        if let Some(patches) = m["sections"].as_object() {
            for (k, v) in patches {
                if v.is_null() {
                    sections.shift_remove(k);
                } else {
                    sections.insert(k.clone(), v.clone());
                }
            }
        }
        for t in m["toolsRemoved"].as_array().into_iter().flatten() {
            tools.shift_remove(text(t, "name"));
        }
        for t in m["toolsAdded"].as_array().into_iter().flatten() {
            tools.insert(text(t, "name"), t);
        }
    }
    if !has_timestamp && tools.is_empty() {
        return None;
    }
    let mut out = json!({"role":"system","content":content.join("\n\n")});
    if !sections.is_empty() {
        out["sections"] = Value::Object(sections);
    }
    if !tools.is_empty() {
        out["toolsAdded"] = json!(tools.into_values().collect::<Vec<_>>());
    }
    out["timestamp"] = json!(timestamp);
    Some(out)
}
