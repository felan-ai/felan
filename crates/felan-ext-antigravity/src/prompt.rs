use felan_models::{ContentBlock, Context, InputContent, Message, ToolResultMessage};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::borrow::Cow;

const HISTORY_START: &str = "<conversation_history>\nFelan replayed the conversation so far as a record of what already happened.";
const HISTORY_END: &str = "\n</conversation_history>";
const CONTINUE: &str = "Continue from the conversation above.";

fn text_parts(blocks: &[ContentBlock]) -> impl Iterator<Item = &str> {
    blocks.iter().map(|block| match block {
        ContentBlock::Text { text, .. } => text.as_str(),
        _ => "[image omitted]",
    })
}
fn join<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut result = String::new();
    for (i, part) in parts.enumerate() {
        if i > 0 {
            result.push('\n');
        }
        result.push_str(part);
    }
    result
}
fn user_text(content: &InputContent) -> Cow<'_, str> {
    match content {
        InputContent::Text(s) => Cow::Borrowed(s),
        InputContent::Blocks(blocks) => Cow::Owned(join(text_parts(blocks))),
    }
}
fn tool_output(message: &ToolResultMessage) -> String {
    if text_parts(&message.content).any(|s| !s.is_empty()) {
        join(text_parts(&message.content))
    } else {
        "(no output)".into()
    }
}

pub(crate) fn truncated(text: &str, limit: usize) -> Cow<'_, str> {
    let len = text.encode_utf16().count();
    if len <= limit {
        return Cow::Borrowed(text);
    }
    let mut omitted = len - limit;
    loop {
        let marker = format!("\n[{omitted} characters omitted]\n");
        let retained = limit - marker.len();
        let head = retained.div_ceil(2);
        if len - retained == omitted {
            let start: Vec<_> = text.encode_utf16().take(head).collect();
            let end: Vec<_> = text.encode_utf16().skip(len - (retained - head)).collect();
            return Cow::Owned(format!(
                "{}{marker}{}",
                String::from_utf16_lossy(&start),
                String::from_utf16_lossy(&end)
            ));
        }
        omitted = len - retained;
    }
}

fn render_entry(message: &Message) -> Option<String> {
    match message {
        Message::System(_) => None,
        Message::User(m) => Some(format!("[user]\n{}", user_text(&m.content))),
        Message::Assistant(m) => {
            let items = m
                .content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text, .. } if !text.is_empty() => {
                        Some(format!("[assistant]\n{text}"))
                    }
                    ContentBlock::ToolCall {
                        name, arguments, ..
                    } => {
                        let mut arguments = json!(arguments);
                        felan_json::order_keys(&mut arguments);
                        Some(format!(
                            "[assistant called tool {name}]\n{}",
                            felan_json::to_string(&arguments)
                        ))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            (!items.is_empty()).then(|| items.join("\n"))
        }
        Message::ToolResult(m) => Some(format!(
            "[tool {} {}]\n{}",
            if m.is_error { "error" } else { "result" },
            m.tool_name,
            tool_output(m)
        )),
    }
}

pub(crate) fn render(messages: &[Message], replay: bool) -> String {
    let last = messages
        .iter()
        .rposition(|m| !matches!(m, Message::System(_)));
    let current = last.and_then(|i| match &messages[i] {
        Message::User(m) => Some(user_text(&m.content)),
        _ => None,
    });
    let history = if current.is_some()
        && let Some(i) = last
    {
        &messages[..i]
    } else {
        messages
    };
    if history.iter().all(|m| matches!(m, Message::System(_))) {
        if let Some(current) = current {
            return current.into_owned();
        }
        if !replay {
            return "Continue.".into();
        }
    }
    let entries = history
        .iter()
        .filter_map(render_entry)
        .map(|s| match truncated(&s, 50_000) {
            Cow::Borrowed(_) => s,
            Cow::Owned(s) => s,
        })
        .collect::<Vec<_>>();
    let current = current.map_or_else(
        || CONTINUE.into(),
        |s| format!("<user_message>\n{s}\n</user_message>"),
    );
    if !replay {
        let mut output = entries.join("\n");
        if !entries.is_empty() {
            output.push('\n');
        }
        output.push_str(&current);
        return output;
    }
    let lengths = entries
        .iter()
        .map(|s| s.encode_utf16().count() + 1)
        .collect::<Vec<_>>();
    let mut len = HISTORY_START.len() + HISTORY_END.len() + lengths.iter().sum::<usize>();
    let mut omit = 0;
    let mut notice = String::new();
    while len + notice.len() > 600_000 && omit < lengths.len() {
        len -= lengths[omit];
        omit += 1;
        notice = format!("\n[{omit} earlier messages omitted]");
    }
    let mut output = String::from(HISTORY_START);
    output.push_str(&notice);
    for entry in &entries[omit..] {
        output.push('\n');
        output.push_str(entry);
    }
    output.push_str(HISTORY_END);
    output.push_str("\n\n");
    output.push_str(&current);
    output
}

pub(crate) fn tool_result(message: &ToolResultMessage) -> String {
    truncated(&tool_output(message), 200_000).into_owned()
}

fn sort_keys(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(sort_keys),
        Value::Object(object) => {
            let mut keys = std::mem::take(object)
                .into_iter()
                .map(|(key, value)| (key.encode_utf16().collect::<Vec<_>>(), key, value))
                .collect::<Vec<_>>();
            keys.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            for (_, key, mut value) in keys {
                sort_keys(&mut value);
                object.insert(key, value);
            }
        }
        _ => (),
    }
}

pub(crate) fn fingerprint(messages: &[Message]) -> String {
    let mut hash = Sha256::new();
    for message in messages {
        let entry = match message {
            Message::System(_) => continue,
            Message::User(m) => json!(["user", user_text(&m.content)]),
            Message::Assistant(m) => {
                let content = m
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text, .. } => Some(json!(["text", text])),
                        ContentBlock::ToolCall {
                            id,
                            name,
                            arguments,
                            ..
                        } => {
                            let mut v = json!(arguments);
                            sort_keys(&mut v);
                            felan_json::order_keys(&mut v);
                            Some(json!(["toolCall", id, name, v]))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                json!(["assistant", content])
            }
            Message::ToolResult(m) => json!([
                "toolResult",
                m.tool_call_id,
                m.tool_name,
                m.is_error,
                join(text_parts(&m.content))
            ]),
        };
        hash.update(felan_json::to_string(&entry));
        hash.update(b"\n");
    }
    hex::encode(hash.finalize())
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Change {
    Same,
    Update { text: String },
    Rebuild,
}

pub(crate) fn system_change(previous: &str, current: &str) -> Change {
    if previous == current {
        return Change::Same;
    }
    let old = if previous.is_empty() {
        vec![]
    } else {
        previous.split('\n').collect::<Vec<_>>()
    };
    let new = if current.is_empty() {
        vec![]
    } else {
        current.split('\n').collect::<Vec<_>>()
    };
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let shared_tail = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old_end, new_end) = (old.len() - shared_tail, new.len() - shared_tail);
    let context = start.saturating_sub(2);
    let old_region = old[context..(old_end + 2).min(old.len())].join("\n");
    let new_region = new[context..(new_end + 2).min(new.len())].join("\n");
    if old_region.encode_utf16().count() > 4000 || new_region.encode_utf16().count() > 4000 {
        return Change::Rebuild;
    }
    let intro = "Felan changed part of your system instructions.";
    let text = if new_end > start {
        format!(
            "{intro}\nThe following text replaces the earlier version of this section.\n<system_instructions_update>\n{new_region}\n</system_instructions_update>"
        )
    } else {
        let mut lines = vec![
            intro,
            "The following section was removed.",
            "<removed_system_instructions>",
        ];
        lines.extend(&old[start..old_end]);
        lines.push("</removed_system_instructions>");
        if context < start {
            lines.push("Unchanged lines before the removed section:");
            lines.extend(&old[context..start]);
        }
        if old_end < old.len() {
            lines.push("Unchanged lines after the removed section:");
            lines.extend(&old[old_end..(old_end + 2).min(old.len())]);
        }
        lines.join("\n")
    };
    Change::Update { text }
}

pub(crate) fn transcript(context: &mut Context) {
    let mut parts = Vec::new();
    let mut sections = IndexMap::new();
    let mut tools = IndexMap::new();
    let mut seen = false;
    context.messages.retain_mut(|m| {
        let Message::System(s) = m else {
            return true;
        };
        seen = true;
        let text = match &mut s.content {
            InputContent::Text(s) => std::mem::take(s),
            InputContent::Blocks(blocks) => join(blocks.iter().filter_map(|b| match b {
                ContentBlock::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })),
        };
        if !text.is_empty() {
            parts.push(text);
        }
        for (name, value) in s.sections.take().into_iter().flatten() {
            if let Some(value) = value {
                sections.insert(name, value);
            } else {
                sections.shift_remove(&name);
            }
        }
        for tool in s.tools_removed.take().into_iter().flatten() {
            tools.shift_remove(&tool.name);
        }
        for tool in s.tools_added.take().into_iter().flatten() {
            tools.insert(tool.name.clone(), tool);
        }
        false
    });
    if !seen {
        return;
    }
    let content = parts.join("\n\n");
    parts = vec![content];
    for name in [
        "preamble",
        "tools",
        "rules",
        "docs",
        "addendum",
        "project_context",
        "skills",
        "cwd",
    ] {
        if let Some(section) = sections.shift_remove(name) {
            parts.push(section);
        }
    }
    parts.extend(sections.into_values());
    context.system_prompt = Some(parts.join("\n\n"));
    context.tools = Some(tools.into_values().collect());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_prompt_cases() {
        let rows = felan_json::parse(include_str!("../cases/prompt.json")).unwrap();
        for row in rows.as_array().unwrap() {
            let name = row["name"].as_str().unwrap();
            let lines = |key| {
                row[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            if row.get("change").is_some() {
                assert_eq!(
                    json!(system_change(&lines("before"), &lines("input"))),
                    row["change"],
                    "{name}"
                );
            } else if name == "limits" {
                let messages = (0..14)
                    .map(|i| user(format!("{i} {}", "🙂".repeat(26_000))))
                    .chain([user("current".into())])
                    .collect::<Vec<_>>();
                let digest = |s: &str| json!({"length":s.encode_utf16().count(), "sha256":hex::encode(Sha256::digest(s))});
                assert_eq!(digest(&render(&messages, true)), row["replay"]);
                assert_eq!(digest(&render(&messages, false)), row["delta"]);
                let tool = serde_json::from_value(json!({"role":"toolResult", "toolName":"test", "toolCallId":"id",
                    "content":[{"type":"text", "text":"x".repeat(220_000)}], "timestamp":0, "isError":false})).unwrap();
                assert_eq!(digest(&tool_result(&tool)), row["reply"]);
            } else {
                let messages: Vec<Message> =
                    serde_json::from_value(row["messages"].clone()).unwrap();
                assert_eq!(render(&messages, true), row["replay"], "{name}");
                assert_eq!(render(&messages, false), row["delta"], "{name}");
                assert_eq!(fingerprint(&messages), row["fingerprint"], "{name}");
                assert_eq!(
                    json!(
                        messages
                            .iter()
                            .filter_map(|m| match m {
                                Message::ToolResult(m) => Some(tool_result(m)),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                    ),
                    row["replies"],
                    "{name}"
                );
            }
        }
    }

    fn user(text: String) -> Message {
        Message::User(felan_models::UserMessage {
            role: Default::default(),
            timestamp: 0,
            content: InputContent::Text(text),
        })
    }
}
