use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, PoisonError},
    time::Duration,
};

use felan_extension::{
    Registration, Result,
    hooks::{ToolCall, ToolResult, ToolResultReply},
};
use felan_models::ContentBlock;
use felan_runtime::CancellationToken;
use regex::Regex;
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout_at};

use crate::{auto_index_paths::js_whitespace, services::Services};

const TIMEOUT_MS: u64 = 1_500;
const JS_WHITESPACE: &str =
    r"\x09-\x0d\x20\x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}";
const AUGMENTATION_PREFIX: &str =
    "Codebase Memory augmentation (possibly stale; grep remains authoritative):\n";

struct Pending {
    pattern: String,
    tool: String,
}

pub(crate) fn register(reg: &Registration, services: Arc<Services>) -> Result<()> {
    let pending = Arc::new(Mutex::new(HashMap::new()));
    let inflight = pending.clone();
    reg.on::<ToolCall>(move |event, _| {
        if let Some(pattern) = pattern_for_tool(&event.tool.tool_name, &event.input) {
            inflight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    event.tool.tool_call_id.clone(),
                    Pending {
                        pattern: pattern.to_owned(),
                        tool: event.tool.tool_name.clone(),
                    },
                );
        }
        Box::pin(async { Ok(None) })
    })?;
    reg.on::<ToolResult>(move |event, _| {
        let pending = pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&event.tool.tool_call_id);
        let services = services.clone();
        Box::pin(async move {
            if let Some(pending) = pending
                && !event.is_error
            {
                Ok(augment(&services, pending, event).await)
            } else {
                Ok(None)
            }
        })
    })?;
    Ok(())
}

async fn augment(
    services: &Services,
    pending: Pending,
    event: &ToolResult,
) -> Option<ToolResultReply> {
    if !needs_augmentation(&event.content, event.details.as_ref()) {
        services.telemetry(
            "grep_augmentation",
            json!({
                "tool": pending.tool, "hit": false, "skipped": true, "reason": "focused-result",
                "durationMs": 0, "deadlineMs": TIMEOUT_MS,
            }),
        );
        return None;
    }
    let start = Instant::now();
    let deadline = start + Duration::from_millis(TIMEOUT_MS);
    let remaining_ms = || {
        deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .max(1) as u64
    };
    let signal = CancellationToken::new();
    let _cancel = signal.clone().drop_guard();
    let search = async {
        if services
            .auto_index_rejection_reason_with_timeout(signal.clone(), Some(remaining_ms()))
            .await?
            .is_some()
        {
            return Ok(None);
        }
        let project = services
            .project_with_timeout(signal.clone(), Some(remaining_ms()))
            .await?;
        let data = services.client.call_with_timeout("search_code", json!({
            "project": project, "pattern": pending.pattern, "context": 2, "limit": 20, "max_symbol_lines": 220,
        }), signal.clone(), remaining_ms()).await?;
        Ok::<_, String>(Some(data))
    };
    let data = match timeout_at(deadline, search).await {
        Ok(Ok(Some(data))) => data,
        Ok(Ok(None)) => return None,
        _ => {
            services.telemetry(
                "grep_augmentation",
                json!({
                    "tool": pending.tool, "hit": false, "error": true,
                    "durationMs": start.elapsed().as_millis() as u64, "deadlineMs": TIMEOUT_MS,
                }),
            );
            return None;
        }
    };
    let text = augmentation_text(&data);
    services.telemetry(
        "grep_augmentation",
        json!({
            "tool": pending.tool, "hit": text.is_some(),
            "durationMs": start.elapsed().as_millis() as u64, "deadlineMs": TIMEOUT_MS,
        }),
    );
    text.map(|text| {
        let mut content = event.content.clone();
        content.push(ContentBlock::Text {
            text,
            text_signature: None,
        });
        ToolResultReply {
            content: Some(content),
            ..ToolResultReply::default()
        }
    })
}

fn pattern_for_tool<'a>(tool: &str, input: &'a Map<String, Value>) -> Option<&'a str> {
    let command = match tool {
        "bash"
            if !["background", "tty"]
                .iter()
                .any(|key| input.get(*key) == Some(&Value::Bool(true))) =>
        {
            input.get("command")
        }
        "exec_command" => input.get("cmd"),
        _ => None,
    }?
    .as_str()?;
    grep_pattern(command).filter(|pattern| !pattern.is_empty())
}

fn grep_pattern(command: &str) -> Option<&str> {
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r#"(?:[^{JS_WHITESPACE}"']+|"[^"]*"|'[^']*')+"#))
            .expect("valid token regex")
    });
    let segment = command
        .split(';')
        .flat_map(|part| part.split("&&"))
        .flat_map(|part| part.split("||"))
        .find(|part| {
            part.split(js_whitespace)
                .any(|word| matches!(word, "grep" | "rg"))
        })?;
    let tokens = || TOKENS.find_iter(segment).map(|token| token.as_str());
    let mut args = tokens();
    if !args.any(|token| matches!(token, "grep" | "rg")) {
        // A quoted group can contain the word matched by the segment check.
        args = tokens();
    }
    while let Some(token) = args.next() {
        if matches!(token, "-e" | "--regexp") {
            return args.next().map(unquote);
        }
        if let Some(flags) = token.strip_prefix('-') {
            if flags.is_empty() || !flags.bytes().all(|flag| b"RrInFiEsvHx".contains(&flag)) {
                return None;
            }
        } else {
            return Some(unquote(token));
        }
    }
    None
}

fn unquote(token: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = token
            .strip_prefix(quote)
            .and_then(|token| token.strip_suffix(quote))
            && !inner.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
        {
            return inner;
        }
    }
    token
}

fn needs_augmentation(content: &[ContentBlock], details: Option<&Value>) -> bool {
    if details.is_some_and(|details| details["truncated"] == true) {
        return true;
    }
    let output = content
        .iter()
        .filter_map(|block| {
            if let ContentBlock::Text { text, .. } = block {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    static TRUNCATED_OUTPUT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            "(?i:(?:output|result)[{JS_WHITESPACE}]+(?:was[{JS_WHITESPACE}]+)?truncated)"
        ))
        .expect("valid truncation regex")
    });
    output.is_empty()
        || output.trim_end_matches(js_whitespace).ends_with("...")
        || output
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | 'ſ' | 'K')))
            .any(|word| word.eq_ignore_ascii_case("truncated"))
        || TRUNCATED_OUTPUT.is_match(&output)
}

fn augmentation_text(data: &Value) -> Option<String> {
    match data {
        Value::String(text) if !text.trim_matches(js_whitespace).is_empty() => {
            Some(format!("{AUGMENTATION_PREFIX}{text}"))
        }
        Value::Object(_) | Value::Array(_)
            if data["results"]
                .as_array()
                .is_none_or(|results| !results.is_empty()) =>
        {
            Some(format!(
                "{AUGMENTATION_PREFIX}{}",
                felan_json::to_string_pretty(data)
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_reference_grep_arguments() {
        for (command, pattern) in [
            ("ls; rg -n 'Widget Type' src", Some("Widget Type")),
            ("grep -r --regexp 'needle' .", Some("needle")),
            ("rg -e \"p q\"", Some("p q")),
            ("grep --ignore-case needle", None),
            ("rg -g '*.rs' needle .", None),
            ("ls || ls && grep -Rni needle .", Some("needle")),
            ("printf grepword", None),
        ] {
            assert_eq!(grep_pattern(command), pattern, "{command}");
        }
        let background = json!({"command":"rg needle","background":true});
        assert_eq!(
            background
                .as_object()
                .and_then(|input| pattern_for_tool("bash", input)),
            None
        );
        let exec = json!({"cmd":"grep -r --regexp 'needle' ."});
        assert_eq!(
            exec.as_object()
                .and_then(|input| pattern_for_tool("exec_command", input)),
            Some("needle")
        );
    }

    #[test]
    fn skips_focused_text_and_detects_truncation() {
        for (text, augment) in [
            ("", true),
            ("needle: focused", false),
            ("output was truncated", true),
            ("OUTPUT TRUNCATEDNESS", true),
            ("ſtruncatedſ", false),
            ("notes...\u{feff}", true),
        ] {
            let content = [ContentBlock::Text {
                text: text.into(),
                text_signature: None,
            }];
            assert_eq!(needs_augmentation(&content, None), augment, "{text}");
            assert!(needs_augmentation(
                &content,
                Some(&json!({"truncated": true}))
            ));
        }
    }

    #[test]
    fn appends_reference_text_only_for_a_hit() {
        assert_eq!(augmentation_text(&json!({"results": []})), None);
        assert_eq!(augmentation_text(&json!(" \u{feff}")), None);
        assert_eq!(
            augmentation_text(&json!("result text")).as_deref(),
            Some(
                "Codebase Memory augmentation (possibly stale; grep remains authoritative):\nresult text"
            )
        );
        assert_eq!(
            augmentation_text(&json!({"results": [{"name": "Widget Type"}]})).as_deref(),
            Some(
                "Codebase Memory augmentation (possibly stale; grep remains authoritative):\n{\n  \"results\": [\n    {\n      \"name\": \"Widget Type\"\n    }\n  ]\n}"
            ),
        );
    }
}
