use felan_protocol::JsonValue;
use felan_voice_protocol::VoiceSpeaker;
use serde::{Deserialize, Serialize};
use serde_json::Map;

pub const DELEGATION_TEXT_BYTES: usize = 4_096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ProviderEvent {
    #[serde(rename = "delegation")]
    Delegation { id: String, text: String },
    #[serde(rename = "delta")]
    Delta {
        speaker: VoiceSpeaker,
        text: String,
        #[serde(rename = "turnId", skip_serializing_if = "Option::is_none")]
        turn_id: Option<String>,
    },
    #[serde(rename = "turn.done")]
    TurnDone {
        speaker: VoiceSpeaker,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(rename = "turnId", skip_serializing_if = "Option::is_none")]
        turn_id: Option<String>,
    },
    #[serde(rename = "speech.started")]
    SpeechStarted { speaker: VoiceSpeaker },
    #[serde(rename = "error")]
    Error { message: String },
}

pub fn record(value: &JsonValue) -> Option<&Map<String, JsonValue>> {
    value.as_object()
}

pub fn identifier(value: &JsonValue) -> Option<&str> {
    value.as_str().filter(|value| {
        !value.is_empty()
            && value.encode_utf16().count() <= 256
            && !value.chars().any(|ch| js_whitespace(ch) || ch.is_control())
    })
}

pub fn safe_line(value: &str, limit: usize) -> String {
    js_trim(&display_text(&utf16_prefix(value, limit))).to_owned()
}

pub fn utf8_prefix(value: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

pub(crate) fn utf16_prefix(value: &str, limit: usize) -> String {
    if value.encode_utf16().count() <= limit {
        return value.to_owned();
    }
    String::from_utf16_lossy(&value.encode_utf16().take(limit).collect::<Vec<_>>())
}

pub(crate) fn js_whitespace(ch: char) -> bool {
    matches!(ch, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}
pub(crate) fn js_trim(value: &str) -> &str {
    value.trim_matches(js_whitespace)
}
fn display_text(value: &str) -> String {
    value.chars().map(|ch| if ch.is_control() || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}') { ' ' } else { ch }).collect()
}
fn transcript(value: &JsonValue) -> Option<String> {
    value
        .as_str()
        .filter(|value| !value.is_empty())
        .map(|value| display_text(&utf16_prefix(value, 2_000)))
}
fn speaker(role: &JsonValue) -> Option<VoiceSpeaker> {
    match role.as_str()? {
        "assistant" => Some(VoiceSpeaker::Felan),
        "user" => Some(VoiceSpeaker::User),
        _ => None,
    }
}

pub fn provider_event(raw: &JsonValue) -> Option<ProviderEvent> {
    record(raw)?;
    match raw["type"].as_str()? {
        kind @ ("input_transcript.added" | "output_transcript.added") => {
            let item = &raw["item"];
            let text = transcript(&item["text"])?;
            let turn = if item["turn_id"].is_null() {
                &item["user_bidi_turn_id"]
            } else {
                &item["turn_id"]
            };
            Some(ProviderEvent::Delta {
                speaker: if kind == "input_transcript.added" {
                    VoiceSpeaker::User
                } else {
                    VoiceSpeaker::Felan
                },
                text,
                turn_id: identifier(turn).map(str::to_owned),
            })
        }
        "turn.done" => Some(ProviderEvent::TurnDone {
            speaker: speaker(&raw["turn"]["role"])?,
            text: transcript(&raw["turn"]["transcript"]),
            turn_id: identifier(&raw["turn"]["id"]).map(str::to_owned),
        }),
        "turn.created" => Some(ProviderEvent::SpeechStarted {
            speaker: speaker(&raw["turn"]["role"])?,
        }),
        "delegation.created" => {
            let item = &raw["item"];
            let id = identifier(&item["id"])?;
            if item["type"] != "delegation" || item["target"] != "client" {
                return None;
            }
            let mut text = String::new();
            let mut remaining = DELEGATION_TEXT_BYTES;
            for part in item["content"].as_array()? {
                if part["type"] != "input_text" {
                    continue;
                }
                let Some(value) = part["text"].as_str() else {
                    continue;
                };
                let chunk = utf8_prefix(value, remaining);
                text.push_str(chunk);
                remaining -= chunk.len();
                if remaining == 0 || chunk.len() < value.len() {
                    break;
                }
            }
            let text = js_trim(&text).to_owned();
            (!text.is_empty()).then(|| ProviderEvent::Delegation {
                id: id.to_owned(),
                text,
            })
        }
        "session.closed" => Some(ProviderEvent::Error {
            message: "Voice connection dropped".into(),
        }),
        "error" => {
            let message = if raw["error"]["message"].is_null() {
                &raw["message"]
            } else {
                &raw["error"]["message"]
            };
            let message = message
                .as_str()
                .map(|message| safe_line(message, 400))
                .filter(|message| !message.is_empty())
                .unwrap_or_else(|| "Voice service error".into());
            Some(ProviderEvent::Error { message })
        }
        _ => None,
    }
}
