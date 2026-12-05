use crate::{array, conversation::content_text, text, units};
use felan_session::{SessionEntry, SessionProjection};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;

fn content_chars(content: &Value) -> usize {
    content.as_str().map(units).unwrap_or_else(|| {
        array(content)
            .iter()
            .map(|b| match text(b, "type") {
                "image" => 4800,
                "text" => units(text(b, "text")),
                _ => 0,
            })
            .sum()
    })
}

pub fn estimate_tokens(m: &Value) -> u64 {
    let c = &m["content"];
    let chars = match text(m, "role") {
        "system" => {
            content_chars(c)
                + m["sections"]
                    .as_object()
                    .into_iter()
                    .flat_map(|o| o.values())
                    .filter_map(Value::as_str)
                    .map(units)
                    .sum::<usize>()
                + m.get("toolsAdded")
                    .filter(|v| v.is_array())
                    .map_or(0, |v| units(&felan_json::to_string(v)))
        }
        "user" | "custom" | "toolResult" => content_chars(c),
        "assistant" => array(c)
            .iter()
            .map(|b| match text(b, "type") {
                "text" => units(text(b, "text")),
                "thinking" => units(text(b, "thinking")),
                "toolCall" => {
                    units(text(b, "name")) + units(&felan_json::to_string(&b["arguments"]))
                }
                _ => 0,
            })
            .sum(),
        "bashExecution" if m["excludeFromContext"] != true => {
            units(text(m, "command")) + units(text(m, "output"))
        }
        "branchSummary" | "compactionSummary" => units(text(m, "summary")),
        _ => 0,
    };
    chars.div_ceil(4) as u64
}

pub fn calculate_context_tokens(usage: &Value) -> u64 {
    usage["totalTokens"]
        .as_f64()
        .filter(|n| *n > 0.)
        .map(|n| n as u64)
        .unwrap_or_else(|| {
            ["input", "output", "cacheRead", "cacheWrite"]
                .iter()
                .filter_map(|k| usage[k].as_f64().map(|n| n as u64))
                .fold(0, u64::saturating_add)
        })
}
fn assistant_usage(m: &Value) -> Option<&Value> {
    (m["role"] == "assistant"
        && !matches!(text(m, "stopReason"), "error" | "aborted")
        && calculate_context_tokens(&m["usage"]) > 0)
        .then_some(&m["usage"])
}
pub fn last_assistant_usage<'a>(entries: &[&'a SessionEntry]) -> Option<&'a Value> {
    entries
        .iter()
        .rev()
        .filter(|e| e["type"] == "message")
        .find_map(|e| assistant_usage(&e["message"]))
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenEstimate {
    pub tokens: u64,
    pub usage_tokens: u64,
    pub trailing_tokens: u64,
    pub last_usage_index: Option<usize>,
}

pub fn estimate_context_tokens(messages: &[Value]) -> TokenEstimate {
    let mut trailing_tokens = 0;
    for (i, m) in messages.iter().enumerate().rev() {
        if let Some(usage) = assistant_usage(m) {
            let usage_tokens = calculate_context_tokens(usage);
            return TokenEstimate {
                tokens: usage_tokens.saturating_add(trailing_tokens),
                usage_tokens,
                trailing_tokens,
                last_usage_index: Some(i),
            };
        }
        trailing_tokens += estimate_tokens(m);
    }
    TokenEstimate {
        tokens: trailing_tokens,
        usage_tokens: 0,
        trailing_tokens,
        last_usage_index: None,
    }
}

fn current_system_tokens(messages: &[Value]) -> u64 {
    let mut sections = HashMap::new();
    let mut tools = HashMap::new();
    let mut content = 0;
    for m in messages.iter().filter(|m| m["role"] == "system") {
        let s = content_text(&m["content"], "\n");
        if !s.is_empty() {
            if content > 0 {
                content += 2;
            }
            content += units(&s);
        }
        for (k, v) in m["sections"].as_object().into_iter().flatten() {
            if let Some(value) = v.as_str() {
                sections.insert(k, value);
            } else {
                sections.remove(k);
            }
        }
        for t in array(&m["toolsRemoved"]) {
            tools.remove(text(t, "name"));
        }
        for t in array(&m["toolsAdded"]) {
            tools.insert(text(t, "name"), t);
        }
    }
    let tool_chars = if tools.is_empty() {
        0
    } else {
        tools.len()
            + 1
            + tools
                .values()
                .map(|v| units(&felan_json::to_string(v)))
                .sum::<usize>()
    };
    (content + sections.into_values().map(units).sum::<usize>() + tool_chars).div_ceil(4) as u64
}

pub fn estimate_projected_context_tokens(
    projection: &SessionProjection,
    branch: &[&SessionEntry],
) -> TokenEstimate {
    let estimate = estimate_context_tokens(&projection.messages);
    if let Some(mut i) = estimate.last_usage_index {
        let source = projection.entries.iter().find(|e| {
            if i < e.messages.len() {
                true
            } else {
                i -= e.messages.len();
                false
            }
        });
        if let Some(source) = source {
            for e in branch.iter().rev() {
                if matches!(text(e, "type"), "compaction" | "context_edit") {
                    break;
                }
                if e["id"] == source.source_entry["id"] {
                    return estimate;
                }
            }
        }
    }
    let tokens = current_system_tokens(&projection.messages)
        + projection
            .messages
            .iter()
            .filter(|m| m["role"] != "system")
            .map(estimate_tokens)
            .sum::<u64>();
    TokenEstimate {
        tokens,
        usage_tokens: 0,
        trailing_tokens: tokens,
        last_usage_index: None,
    }
}
