use std::rc::Rc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{compaction_presentation::CompactionMethod, tool_activity::LocalToolDisplayMode};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MermaidMode {
    Off,
    Final,
    #[default]
    Streaming,
}

impl MermaidMode {
    pub fn active(self, streaming: bool) -> bool {
        self == Self::Streaming || (self == Self::Final && !streaming)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptSettings {
    pub hide_thinking: bool,
    pub show_images: bool,
    pub image_width_cells: usize,
    pub output_pad: usize,
    pub tool_mode: LocalToolDisplayMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mermaid: Option<MermaidMode>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentViewTranscript {
    pub agent_id: String,
    pub cwd: String,
    pub messages: Vec<Rc<Value>>,
    pub pending_tools: Vec<String>,
    pub settings: TranscriptSettings,
    #[serde(default)]
    pub tools: Vec<Rc<Value>>,
    #[serde(default)]
    pub fallbacks: Vec<TranscriptFallback>,
    #[serde(default)]
    pub compactions: Vec<TranscriptCompactionMethod>,
    #[serde(default)]
    pub running_shells: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ProjectedTranscriptNote>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming: Option<Rc<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming_content: Option<Vec<StreamContent>>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
pub struct TranscriptFallback {
    pub before: usize,
    pub text: String,
}
#[derive(Debug, PartialEq, Deserialize, Serialize)]
pub struct TranscriptCompactionMethod {
    pub message: usize,
    pub method: CompactionMethod,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteLevel {
    Info,
    Warning,
    Error,
}
#[derive(Debug, PartialEq, Deserialize, Serialize)]
pub struct ProjectedTranscriptNote {
    pub before: usize,
    pub text: String,
    pub level: NoteLevel,
}
#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum StreamContent {
    Text { text: String },
    Thinking { thinking: String },
}
