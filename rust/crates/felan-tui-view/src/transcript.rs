use std::{collections::HashMap, rc::Rc};

use felan_client::{
    message_display::{
        StreamingPart, projected_native_message, projected_streaming_content,
        projected_streaming_message,
    },
    ui::ui_text,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    compaction_presentation::{COMPACTION_MESSAGE_TYPE, parse_compaction_presentation},
    shell_execution::shell_execution_message,
    subagents::types::{
        AgentViewTranscript, NoteLevel, ProjectedTranscriptNote, StreamContent,
        TranscriptCompactionMethod, TranscriptFallback, TranscriptSettings,
    },
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptNote {
    pub text: String,
    pub level: NoteLevel,
    pub after: Option<String>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptEcho {
    pub text: String,
    pub timestamp: f64,
    pub message: Option<String>,
}

pub fn transcript_note_text(text: &str, level: NoteLevel) -> String {
    match level {
        NoteLevel::Info => text.into(),
        NoteLevel::Warning => format!("Warning: {text}"),
        NoteLevel::Error => format!("Error: {text}"),
    }
}

#[derive(Default)]
pub struct TranscriptProjector {
    cache: HashMap<String, (Rc<Value>, CachedMessage)>,
    tools: HashMap<String, Rc<Value>>,
}

#[derive(Clone)]
enum CachedMessage {
    Native(Rc<Value>),
    Compaction(
        Rc<Value>,
        Option<crate::compaction_presentation::CompactionMethod>,
    ),
    Fallback(Rc<str>),
    None,
}

impl TranscriptProjector {
    pub fn clear(&mut self) {
        self.cache.clear();
        self.tools.clear();
    }

    pub fn project(
        &mut self,
        snapshot: &Value,
        history: &[Value],
        settings: TranscriptSettings,
        transcript_notes: &[TranscriptNote],
        prompt_echoes: &[PromptEcho],
    ) -> AgentViewTranscript {
        let mut messages = Vec::new();
        let mut fallbacks = Vec::new();
        let mut compactions = Vec::new();
        let mut notes = Vec::new();
        let confirmed: HashMap<_, _> = prompt_echoes
            .iter()
            .filter_map(|echo| Some((echo.message.as_deref()?, echo)))
            .collect();
        let place_notes = |notes: &mut Vec<_>, before, after: Option<&str>| {
            notes.extend(
                transcript_notes
                    .iter()
                    .filter(|note| note.after.as_deref() == after)
                    .map(|note| ProjectedTranscriptNote {
                        before,
                        text: ui_text(&note.text),
                        level: note.level,
                    }),
            );
        };
        place_notes(&mut notes, 0, None);
        let mut next_cache = HashMap::with_capacity(history.len());
        for item in history {
            let id = string(&item["id"]);
            let echo = confirmed.get(id).filter(|echo| {
                item["role"] == "user"
                    && item["content"].as_array().is_some_and(|parts| {
                        parts.len() == 1
                            && parts[0]["type"] == "text"
                            && parts[0]["text"] == echo.text
                    })
            });
            let cached = if let Some(echo) = echo {
                CachedMessage::Native(echo_message(echo))
            } else if id.is_empty() {
                project_message(item)
            } else {
                let entry = self
                    .cache
                    .remove(id)
                    .filter(|(source, _)| source.as_ref() == item)
                    .unwrap_or_else(|| (Rc::new(item.clone()), project_message(item)));
                let projected = entry.1.clone();
                next_cache.insert(id.to_owned(), entry);
                projected
            };
            match cached {
                CachedMessage::Native(message) => messages.push(message),
                CachedMessage::Compaction(message, method) => {
                    if let Some(method) = method {
                        compactions.push(TranscriptCompactionMethod {
                            message: messages.len(),
                            method,
                        });
                    }
                    messages.push(message);
                }
                CachedMessage::Fallback(text) => fallbacks.push(TranscriptFallback {
                    before: messages.len(),
                    text: text.to_string(),
                }),
                CachedMessage::None => (),
            }
            place_notes(&mut notes, messages.len(), Some(id));
        }
        self.cache = next_cache;
        messages.extend(
            prompt_echoes
                .iter()
                .filter(|echo| echo.message.is_none())
                .map(echo_message),
        );
        let streaming = projected_streaming_message(snapshot)
            .ok()
            .flatten()
            .map(Rc::new);
        let streaming_content = streaming.is_none().then(|| {
            projected_streaming_content(snapshot)
                .into_iter()
                .map(|part| match part {
                    StreamingPart::Text { text } => StreamContent::Text { text: text.into() },
                    StreamingPart::Thinking { thinking } => StreamContent::Thinking {
                        thinking: thinking.into(),
                    },
                })
                .collect()
        });
        let mut running_shells = Vec::new();
        for item in items(&snapshot["presentation"]) {
            if let Some(message) = shell_execution_message(item) {
                let native = json!({"role": "bashExecution", "command": message.command, "output": message.output,
                    "excludeFromContext": message.exclude_from_context, "cancelled": message.cancelled, "truncated": message.truncated, "timestamp": 0});
                running_shells.push(messages.len());
                messages.push(Rc::new(native));
            }
        }
        let mut next_tools = HashMap::new();
        let tools: Vec<_> = items(&snapshot["tools"])
            .map(|tool| {
                let id = string(&tool["id"]);
                let shared = self
                    .tools
                    .remove(id)
                    .filter(|current| current.as_ref() == tool)
                    .unwrap_or_else(|| Rc::new(tool.clone()));
                next_tools.insert(id.into(), shared.clone());
                shared
            })
            .collect();
        self.tools = next_tools;
        let pending_tools = tools
            .iter()
            .filter(|tool| tool["state"] == "running")
            .filter_map(|tool| tool["id"].as_str().map(str::to_owned))
            .collect();
        AgentViewTranscript {
            agent_id: string(&snapshot["session"]).into(),
            cwd: string(&snapshot["cwd"]).into(),
            messages,
            pending_tools,
            settings,
            tools,
            fallbacks,
            compactions,
            running_shells,
            notes,
            streaming,
            streaming_content,
        }
    }
}

fn project_message(item: &Value) -> CachedMessage {
    let fallback = |prefix| {
        CachedMessage::Fallback(
            format!(
                "{prefix}{}:\n\n{}",
                string(&item["role"]),
                message_text(item)
            )
            .into(),
        )
    };
    match projected_native_message(item) {
        Ok(Some(message)) => CachedMessage::Native(Rc::new(message)),
        Ok(None) if item["customType"] == COMPACTION_MESSAGE_TYPE => {
            match parse_compaction_presentation(&item["details"]) {
                Ok(details) => CachedMessage::Compaction(
                    Rc::new(
                        json!({"role": "compactionSummary", "summary": message_text(item),
                "tokensBefore": details.tokens_before, "timestamp": item["timestamp"]}),
                    ),
                    details.method,
                ),
                Err(_) => fallback("[Display metadata unavailable]\n"),
            }
        }
        Ok(None) if matches!(item["role"].as_str(), Some("user" | "assistant" | "tool")) => {
            fallback("")
        }
        Ok(None) => CachedMessage::None,
        Err(_) => fallback("[Display metadata unavailable]\n"),
    }
}

pub(crate) fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
pub(crate) fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn message_text(item: &Value) -> String {
    items(&item["content"])
        .filter_map(|part| match part["type"].as_str() {
            Some("text" | "thinking" | "tool_result") => part["text"].as_str(),
            Some("resource_link") => part["uri"].as_str(),
            Some("image") => Some("[Image]"),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn echo_message(echo: &PromptEcho) -> Rc<Value> {
    Rc::new(
        json!({"role": "user", "timestamp": echo.timestamp, "content": [{"type": "text", "text": echo.text}]}),
    )
}

pub fn projected_compaction_message(
    item: &Value,
) -> Result<Option<(Rc<Value>, crate::compaction_presentation::CompactionMethod)>, &'static str> {
    if item["customType"] != COMPACTION_MESSAGE_TYPE {
        return Ok(None);
    }
    let details = parse_compaction_presentation(&item["details"])?;
    Ok(details.method.map(|method| {
        let summary = crate::completion_text::message_text(&item["content"]);
        (Rc::new(json!({"role": "compactionSummary", "summary": summary, "tokensBefore": details.tokens_before, "timestamp": item["timestamp"]})), method)
    }))
}
