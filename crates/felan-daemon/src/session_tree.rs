use crate::{
    Result,
    commands::reject,
    projection::{bounded_text, timestamp},
    registry::Registry,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use felan_session::{SessionTreeNode, Transcript};
use serde_json::{Value, json};
use std::collections::HashMap;

pub(crate) fn text_content(v: &Value) -> String {
    if let Some(text) = v.as_str() {
        return text.into();
    }
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect()
}
fn abbreviated(text: &str, max: usize, ellipsis: bool) -> String {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return format!("{}{}", &text[..i], if ellipsis { "..." } else { "" });
        }
    }
    text.into()
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64() != Some(0.0),
        Value::String(v) => !v.is_empty(),
        _ => true,
    }
}
fn argument_text(value: &Value) -> String {
    match value {
        Value::String(v) => v.clone(),
        Value::Array(values) => values
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    argument_text(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
        _ => felan_json::to_string(value),
    }
}
fn argument_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(v) => u8::from(*v).into(),
        Value::Number(v) => v.as_f64().unwrap_or(f64::NAN),
        _ => {
            let text = argument_text(value);
            let text = text.trim();
            if text.is_empty() {
                0.0
            } else {
                text.parse().unwrap_or(f64::NAN)
            }
        }
    }
}
fn tool_title(call: &Value, home: &str) -> String {
    let a = &call["arguments"];
    let name = call["name"].as_str().unwrap_or("tool");
    let path = |fallback| {
        let p = if truthy(&a["path"]) {
            argument_text(&a["path"])
        } else {
            fallback
        };
        if home.is_empty() {
            p
        } else if let Some(s) = p.strip_prefix(home) {
            format!("~{s}")
        } else {
            p
        }
    };
    match name {
        "read" | "write" | "edit" => {
            let mut p = path(if truthy(&a["file_path"]) {
                argument_text(&a["file_path"])
            } else {
                String::new()
            });
            if name == "read" && (a.get("offset").is_some() || a.get("limit").is_some()) {
                let default_start = Value::from(1);
                let start = a
                    .get("offset")
                    .filter(|v| !v.is_null())
                    .unwrap_or(&default_start);
                p.push_str(&format!(":{}", argument_text(start)));
                if let Some(limit) = a.get("limit") {
                    let sum = if start.is_string()
                        || limit.is_string()
                        || start.is_array()
                        || limit.is_array()
                        || start.is_object()
                        || limit.is_object()
                    {
                        argument_number(&Value::String(format!(
                            "{}{}",
                            argument_text(start),
                            argument_text(limit)
                        )))
                    } else {
                        argument_number(start) + argument_number(limit)
                    };
                    let end = sum - 1.0;
                    if end != 0.0 && !end.is_nan() {
                        let end = if end.is_infinite() {
                            if end.is_sign_negative() {
                                "-Infinity".into()
                            } else {
                                "Infinity".into()
                            }
                        } else {
                            felan_json::number_to_string(end)
                        };
                        p.push_str(&format!("-{end}"));
                    }
                }
            }
            format!("{name}: {p}")
        }
        "bash" => {
            let cmd = if truthy(&a["command"]) {
                argument_text(&a["command"])
            } else {
                String::new()
            };
            let flat = cmd.replace(['\n', '\t'], " ");
            format!(
                "bash: {}{}",
                abbreviated(flat.trim(), 50, false),
                if cmd.encode_utf16().count() > 50 {
                    "..."
                } else {
                    ""
                }
            )
        }
        "grep" | "find" => format!(
            "{name}: {} in {}",
            if name == "grep" {
                format!(
                    "/{}/",
                    if truthy(&a["pattern"]) {
                        argument_text(&a["pattern"])
                    } else {
                        String::new()
                    }
                )
            } else {
                if truthy(&a["pattern"]) {
                    argument_text(&a["pattern"])
                } else {
                    String::new()
                }
            },
            path(".".into())
        ),
        "ls" => format!("ls: {}", path(".".into())),
        _ => format!(
            "{name}: {}",
            abbreviated(&felan_json::to_string(a), 40, true)
        ),
    }
}

fn entry(
    t: &Transcript,
    node: &SessionTreeNode,
    calls: &HashMap<&str, &Value>,
    home: &str,
) -> Value {
    let e = &node.entry;
    let m = &e["message"];
    let kind = e["type"].as_str().unwrap_or_default();
    let mut out = json!({"id":e["id"]});
    if let Some(p) = e["parentId"]
        .as_str()
        .filter(|p| e["id"] != *p && t.entry(p).is_some())
    {
        out["parent"] = json!(p);
    }
    out["kind"] = json!(kind);
    let role = m["role"].as_str().unwrap_or_default();
    if kind == "message" && !role.is_empty() {
        out["role"] = json!(role);
    }
    if let Some(label) = &node.label {
        out["label"] = json!(label);
    }
    if let Some(ms) = node.label_timestamp.as_deref().and_then(timestamp) {
        out["labelTimestamp"] = json!(ms.max(0));
    }
    let field = |key: &str| e[key].as_str().unwrap_or("undefined");
    let title = match kind {
        "message" if role == "toolResult" => calls
            .get(m["toolCallId"].as_str().unwrap_or(""))
            .map_or_else(
                || {
                    m["toolName"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("tool")
                        .into()
                },
                |call| tool_title(call, home),
            ),
        "custom_message" => field("customType").into(),
        "compaction" => format!(
            "compaction: {}k tokens",
            (e["tokensBefore"].as_f64().unwrap_or_default() / 1000.).round()
        ),
        "model_change" => format!("model: {}", field("modelId")),
        "thinking_level_change" => format!("thinking: {}", field("thinkingLevel")),
        "custom" => format!("custom: {}", field("customType")),
        "context_edit" => format!(
            "context {}: {}",
            if e["replacement"].is_null() {
                "omit"
            } else {
                "replace"
            },
            field("targetId")
        ),
        "label" => format!("label: {}", e["label"].as_str().unwrap_or("(cleared)")),
        "session_info" => format!(
            "title: {}",
            e["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("empty")
        ),
        _ => String::new(),
    };
    if !title.is_empty() {
        out["title"] = json!(bounded_text(&title, 16384));
    }
    let summary = match kind {
        "message" if role == "bashExecution" => m["command"].as_str().unwrap_or("").into(),
        "message" => text_content(&m["content"]),
        "custom_message" => text_content(&e["content"]),
        "compaction" | "branch_summary" => field("summary").into(),
        _ => String::new(),
    };
    out["summary"] = json!(bounded_text(&summary, 16384));
    out["timestamp"] = json!(
        e["timestamp"]
            .as_str()
            .and_then(timestamp)
            .unwrap_or_default()
            .max(0)
    );
    if role == "assistant" {
        if matches!(
            m["stopReason"].as_str(),
            Some("stop" | "length" | "toolUse" | "error" | "aborted")
        ) {
            out["stopReason"] = m["stopReason"].clone();
        }
        if let Some(s) = m["errorMessage"].as_str().filter(|s| !s.is_empty()) {
            out["errorMessage"] = json!(bounded_text(s, 16384));
        }
    }
    out
}
impl Registry {
    pub(crate) fn tree(&self, req: &Value) -> Result<Value> {
        let id = req["session"].as_str().unwrap();
        let e = self.entry(id)?;
        let params = &req["params"];
        let revision = e.projection.with_state(|p, v, s| {
            p.refresh(v, s)?;
            Ok(s.session_metadata(id)?["revision"].as_i64().unwrap())
        })?;
        let home = std::env::var("HOME").unwrap_or_default();
        e.engine.read_transcript(|t| {
            let branch = t.leaf_id().unwrap_or(id);
            let scope = format!("tree:{id}:{revision}:{branch}");
            let start = match params["cursor"].as_str() {
                None => 0,
                Some(s) => URL_SAFE_NO_PAD
                    .decode(s)
                    .ok()
                    .and_then(|v| felan_json::parse(std::str::from_utf8(&v).ok()?).ok())
                    .filter(|v| v.as_array().is_some_and(|a| a.len() == 2) && v[0] == scope)
                    .and_then(|v| v[1].as_u64())
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| reject("resync_required"))?,
            };
            let calls = t
                .entries()
                .filter(|e| e["type"] == "message" && e["message"]["role"] == "assistant")
                .flat_map(|e| e["message"]["content"].as_array().into_iter().flatten())
                .filter(|b| b["type"] == "toolCall")
                .filter_map(|b| Some((b["id"].as_str()?, b)))
                .collect();
            let roots = t.get_tree();
            let mut stack: Vec<_> = roots.iter().rev().collect();
            let mut entries = Vec::new();
            let mut size = 0;
            let mut index = 0;
            let limit = params["limit"]
                .as_u64()
                .unwrap_or(felan_protocol::limits::PAGE_ENTRIES as u64);
            while let Some(node) = stack.pop() {
                if index >= start {
                    if entries.len() as u64 >= limit {
                        break;
                    }
                    let item = entry(t, node, &calls, &home);
                    size += felan_json::to_string(&item).len();
                    if size > felan_protocol::limits::PAGE_BYTES / 2 {
                        if entries.is_empty() {
                            return Err(reject("unavailable"));
                        }
                        break;
                    }
                    entries.push(item);
                }
                index += 1;
                stack.extend(node.children.iter().rev());
            }
            if index < start {
                return Err(reject("resync_required"));
            }
            let mut result = json!({"revision":revision,"branch":branch,"entries":entries});
            if index < t.entry_count() {
                result["cursor"] =
                    json!(URL_SAFE_NO_PAD.encode(felan_json::to_string(&json!([scope, index]))));
            }
            Ok(result)
        })
    }
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn recorded_tool_titles() {
        let cases = felan_json::parse(include_str!("../tests/fixtures/tool-titles.json")).unwrap();
        for case in cases.as_array().unwrap() {
            assert_eq!(
                tool_title(&case["call"], "/home/fixture"),
                case["title"],
                "{}",
                case["id"]
            );
        }
    }
}
