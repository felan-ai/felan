use crate::discovery::{comparison_path, js_whitespace, observed_path};
use felan_extension::hooks::{ContextMessage, ContextMessages};
use felan_runtime::{AgentRuntime, FileReadOptions};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};

const CUSTOM_TYPE: &str = "pi-progressive-context";
const PREAMBLE: &str = "# Progressive Project Context\n\nThe following nested AGENTS.md / CLAUDE.md files became relevant because files under their directories were read or attached. Follow these instructions for work in the corresponding paths.\n";
const CANDIDATES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];

#[derive(Default)]
pub(crate) struct State {
    files: Vec<String>,
    processed_dirs: HashSet<String>,
    loaded_files: HashSet<String>,
    instructions: String,
    anchor: Option<Anchor>,
}

struct Anchor {
    after: Option<Key>,
    fallback: usize,
    timestamp: i64,
}

struct Key {
    role: String,
    timestamp: Value,
    tool_call_id: String,
    custom_type: String,
    response_id: String,
}

impl Key {
    fn of(message: &Value) -> Option<Self> {
        let timestamp = message.get("timestamp")?;
        (timestamp.is_number() || timestamp.is_string()).then_some(())?;
        Some(Self {
            role: message.get("role")?.as_str()?.into(),
            timestamp: timestamp.clone(),
            tool_call_id: field(message, "toolCallId").into(),
            custom_type: field(message, "customType").into(),
            response_id: field(message, "responseId").into(),
        })
    }

    fn matches(&self, message: &Value) -> bool {
        message["role"].as_str() == Some(&self.role)
            && (message["timestamp"] == self.timestamp
                || self
                    .timestamp
                    .as_f64()
                    .is_some_and(|timestamp| message["timestamp"].as_f64() == Some(timestamp)))
            && field(message, "toolCallId") == self.tool_call_id
            && field(message, "customType") == self.custom_type
            && field(message, "responseId") == self.response_id
    }
}

fn is_progressive(message: &ContextMessage) -> bool {
    message.edit(|m| m["role"] == "custom" && m["customType"] == CUSTOM_TYPE)
}

fn field<'a>(message: &'a Value, key: &str) -> &'a str {
    message[key].as_str().unwrap_or_default()
}

impl State {
    pub(crate) async fn discover(
        &mut self,
        runtime: &dyn AgentRuntime,
        cwd: &str,
        observed: &str,
    ) -> Option<String> {
        let (file, cwd) = observed_path(observed, Path::new(cwd))?;
        let options = FileReadOptions::default();
        runtime.read_file(&file, &options).await.ok()?;

        let before = self.files.len();
        let root = comparison_path(&cwd);
        if comparison_path(&file) == root {
            return None;
        }
        let dirs: Vec<_> = file
            .ancestors()
            .skip(1)
            .take_while(|dir| comparison_path(dir) != root)
            .collect();
        for dir in dirs.into_iter().rev() {
            if !self
                .processed_dirs
                .insert(comparison_path(dir).into_owned())
            {
                continue;
            }
            for candidate in CANDIDATES {
                let path = dir.join(candidate);
                if let Ok(bytes) = runtime.read_file(&path, &options).await {
                    if self
                        .loaded_files
                        .insert(comparison_path(&path).into_owned())
                    {
                        let content = String::from_utf8_lossy(
                            bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
                        );
                        let path = path.to_string_lossy();
                        if self.files.is_empty() {
                            self.instructions.push_str(PREAMBLE);
                        }
                        self.instructions.push_str("\n## ");
                        self.instructions.push_str(&path);
                        self.instructions.push_str("\n\n");
                        self.instructions
                            .push_str(content.trim_end_matches(js_whitespace));
                        self.files.push(path.into_owned());
                    }
                    break;
                }
            }
        }
        if self.files.len() == before {
            return None;
        }
        self.anchor = None;
        Some(self.count())
    }

    pub(crate) fn context(
        &mut self,
        messages: &[ContextMessage],
        now_ms: impl FnOnce() -> i64,
    ) -> Option<ContextMessages> {
        let has_instructions = !self.files.is_empty();
        if !has_instructions {
            self.anchor = None;
            if !messages.iter().any(is_progressive) {
                return None;
            }
        }
        let mut clean: Vec<_> = messages
            .iter()
            .filter(|m| !is_progressive(m))
            .cloned()
            .collect();
        if !has_instructions {
            return Some(clean);
        }
        let (index, timestamp) = self.resolve_anchor(&clean, now_ms);
        clean.insert(
            index,
            json!({
                "role": "custom",
                "customType": CUSTOM_TYPE,
                "content": self.instructions,
                "display": false,
                "timestamp": timestamp,
            })
            .into(),
        );
        Some(clean)
    }

    fn resolve_anchor(
        &mut self,
        messages: &[ContextMessage],
        now_ms: impl FnOnce() -> i64,
    ) -> (usize, i64) {
        if let Some(anchor) = &self.anchor {
            if let Some(key) = &anchor.after {
                if let Some(index) = messages
                    .iter()
                    .position(|message| message.edit(|m| key.matches(m)))
                {
                    return (index + 1, anchor.timestamp);
                }
            } else if anchor.fallback <= messages.len() {
                return (anchor.fallback, anchor.timestamp);
            }
        }

        let timestamp = now_ms();
        self.anchor = Some(Anchor {
            after: messages
                .last()
                .and_then(|message| message.edit(|m| Key::of(m))),
            fallback: messages.len(),
            timestamp,
        });
        (messages.len(), timestamp)
    }

    pub(crate) fn loaded_files(&self) -> String {
        if self.files.is_empty() {
            return "No progressive context files loaded.".into();
        }
        let mut output = format!("Progressive Context\nLoaded {}:", self.count());
        for path in &self.files {
            output.push_str("\n- ");
            output.push_str(path);
        }
        output
    }

    fn count(&self) -> String {
        let count = self.files.len();
        let plural = if count == 1 { "" } else { "s" };
        format!("{count} nested context file{plural}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handles(messages: &[Value]) -> Vec<ContextMessage> {
        messages.iter().cloned().map(ContextMessage::from).collect()
    }

    #[test]
    fn anchor_key_uses_ids_and_the_first_equal_message() {
        let mut state = State::default();
        let base = json!({
            "role": "toolResult", "timestamp": 1, "toolCallId": "call", "responseId": "response",
        });
        assert_eq!(
            state.resolve_anchor(&handles(std::slice::from_ref(&base)), || 20),
            (1, 20)
        );
        let messages = handles(&[
            json!({"role": "toolResult", "timestamp": "1", "toolCallId": "call", "responseId": "response"}),
            json!({"role": "toolResult", "timestamp": 1, "toolCallId": "other", "responseId": "response"}),
            json!({"role": "toolResult", "timestamp": 1, "toolCallId": "call", "responseId": "other"}),
            json!({"role": "toolResult", "timestamp": 1, "toolCallId": "call", "responseId": "response", "customType": "other"}),
            json!({"role": "toolResult", "timestamp": 1.0, "toolCallId": "call", "responseId": "response"}),
            base,
        ]);
        assert_eq!(state.resolve_anchor(&messages, || 21), (5, 20));
    }

    #[test]
    fn missing_anchor_allocates_a_new_timestamp() {
        let mut state = State::default();
        let initial = handles(&[json!({"role": "user", "timestamp": 1})]);
        assert_eq!(state.resolve_anchor(&initial, || 20), (1, 20));
        let summary = handles(&[json!({"role": "user", "timestamp": 2})]);
        assert_eq!(state.resolve_anchor(&summary, || 21), (1, 21));
        assert_eq!(state.resolve_anchor(&summary, || 22), (1, 21));
    }
}
