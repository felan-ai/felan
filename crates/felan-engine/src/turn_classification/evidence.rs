use super::tool_value;
use felan_extension::automation::{
    ConversationEvidence, EvidenceRole, SessionEvidence, ToolEvidence, ToolOutcome,
};
use felan_session::Transcript;
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::LazyLock};

pub(super) fn collect(transcript: &Transcript) -> SessionEvidence {
    let path = transcript.build_context_entries();
    let edits: HashMap<_, _> = path
        .iter()
        .filter(|e| e["type"] == "context_edit")
        .filter_map(|e| Some((e["targetId"].as_str()?, &e["replacement"])))
        .collect();
    let mut conversation = Vec::new();
    let mut tools: Vec<ToolEvidence> = Vec::new();
    let mut calls = HashMap::new();
    for &entry in &path[path.len().saturating_sub(4096)..] {
        if matches!(
            entry["type"].as_str(),
            Some("compaction" | "branch_summary")
        ) {
            add_text(
                &mut conversation,
                EvidenceRole::Summary,
                entry["summary"].as_str().unwrap_or_default(),
            );
            continue;
        }
        if entry["type"] != "message" {
            continue;
        }
        let message = &entry["message"];
        let edit = entry["id"].as_str().and_then(|id| edits.get(id));
        if edit.is_some_and(|v| v.is_null()) {
            continue;
        }
        let content = edit.map_or(&message["content"], |v| &v["content"]);
        match message["role"].as_str() {
            Some("user") => add_text(&mut conversation, EvidenceRole::User, &text(content)),
            Some("assistant") => {
                add_text(&mut conversation, EvidenceRole::Assistant, &text(content));
                for part in content
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["type"] == "toolCall")
                {
                    let tool = sanitize(part["name"].as_str().unwrap_or_default(), 80);
                    if tool.is_empty() {
                        continue;
                    }
                    let input = [
                        "path",
                        "file_path",
                        "command",
                        "pattern",
                        "query",
                        "description",
                        "title",
                    ]
                    .into_iter()
                    .find_map(|k| part["arguments"][k].as_str())
                    .map_or_else(String::new, |s| sanitize(s, 160));
                    if let Some(id) = part["id"].as_str() {
                        calls.insert(id, tools.len());
                    }
                    tools.push(ToolEvidence {
                        tool,
                        input,
                        result: None,
                        exit_code: None,
                        task_status: None,
                    });
                }
            }
            Some("toolResult") => {
                if let Some(&i) = message["toolCallId"].as_str().and_then(|id| calls.get(id)) {
                    static EXIT: LazyLock<Regex> =
                        LazyLock::new(|| Regex::new(r"(?i)Exit(?: code)?:\s*([0-9]+)").unwrap());
                    let code = message["details"]["exitCode"]
                        .as_i64()
                        .and_then(|n| i32::try_from(n).ok())
                        .or_else(|| {
                            EXIT.captures(&sanitize(&text(content), 256))
                                .and_then(|m| m[1].parse().ok())
                        });
                    tools[i].exit_code = code;
                    tools[i].result = Some(
                        if message["isError"] == true || code.is_some_and(|n| n != 0) {
                            ToolOutcome::Failed
                        } else {
                            ToolOutcome::Ok
                        },
                    );
                    tools[i].task_status = message["details"]["task"]["status"]
                        .as_str()
                        .map(|s| sanitize(s, 48));
                }
            }
            _ => {}
        }
    }
    let mut remaining = 16384 - 44;
    let mut result = SessionEvidence {
        conversation: fit(conversation, 24, &mut remaining, conv),
        tool_activity: fit(tools, 40, &mut remaining, tool_value),
    };
    while felan_json::to_string(&json(&result)).len() > 16384 {
        if !result.tool_activity.is_empty() {
            result.tool_activity.remove(0);
        } else if !result.conversation.is_empty() {
            result.conversation.remove(0);
        } else {
            break;
        }
    }
    result
}

fn text(content: &Value) -> std::borrow::Cow<'_, str> {
    if let Some(s) = content.as_str() {
        return s.into();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .into()
}

fn add_text(items: &mut Vec<ConversationEvidence>, role: EvidenceRole, text: &str) {
    let text = sanitize(text, 1200);
    if !text.is_empty() {
        items.push(ConversationEvidence { role, text });
    }
}

fn fit<T>(items: Vec<T>, max: usize, budget: &mut usize, to_json: impl Fn(&T) -> Value) -> Vec<T> {
    let mut kept = items
        .into_iter()
        .rev()
        .filter(|item| {
            let len = felan_json::to_string(&to_json(item)).len();
            if len <= *budget {
                *budget -= len;
                true
            } else {
                false
            }
        })
        .take(max)
        .collect::<Vec<_>>();
    kept.reverse();
    kept
}

fn conv(item: &ConversationEvidence) -> Value {
    json!({"role":match item.role { EvidenceRole::User => "user", EvidenceRole::Assistant => "assistant", EvidenceRole::Summary => "summary" }, "text":item.text})
}

pub(super) fn json(evidence: &SessionEvidence) -> Value {
    json!({"conversation":evidence.conversation.iter().map(conv).collect::<Vec<_>>(),
        "tool_activity":evidence.tool_activity.iter().map(tool_value).collect::<Vec<_>>()})
}

pub(super) fn sanitize(input: &str, max: usize) -> String {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*?(?:-----END [^-]*PRIVATE KEY-----|$)")
            .unwrap()
    });
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u:\b)(?:sk-[A-Za-z0-9_-]+|ghp_[A-Za-z0-9]+|github_pat_[A-Za-z0-9_]+|xox[baprs]-[A-Za-z0-9-]+)(?-u:\b)").unwrap()
    });
    static BEARER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]+").unwrap());
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(["']?(?:api[_-]?key|access[_-]?token|refresh[_-]?token|password|secret|authorization)["']?\s*[:=]\s*["']?)[^"'\s,}]+"#).unwrap()
    });
    let max = max.min(16384);
    if max == 0 {
        return String::new();
    }
    let mut units = 0;
    let end = input
        .char_indices()
        .find_map(|(i, c)| {
            units += c.len_utf16();
            (units > (max * 8).max(512)).then_some(i)
        })
        .unwrap_or(input.len());
    let text: String = input[..end].replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| {
        !matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }).collect();
    let text = KEY.replace_all(&text, "[REDACTED_PRIVATE_KEY]");
    let text = TOKEN.replace_all(&text, "[REDACTED_TOKEN]");
    let text = BEARER.replace_all(&text, "${1}[REDACTED_TOKEN]");
    let text = SECRET.replace_all(&text, "${1}[REDACTED_SECRET]");
    let text = crate::prompt::trim(&text);
    let end = text.floor_char_boundary(text.len().min(max));
    text[..end]
        .trim_end_matches(|c: char| c == '\u{feff}' || c != '\u{85}' && c.is_whitespace())
        .to_owned()
}
