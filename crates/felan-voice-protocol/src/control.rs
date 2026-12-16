use crate::{limits::*, types::*};
use felan_protocol::JsonValue;
use serde::{Deserialize, Serialize};

pub const HELLO: &[u8] = b"{\"type\":\"hello\",\"protocol\":1}\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ControlError {
    #[error("Invalid voice control frame.")]
    InvalidFrame,
    #[error("Voice control frame exceeds 256 KiB.")]
    FrameTooLarge,
    #[error("Invalid voice control command.")]
    InvalidCommand,
    #[error("Invalid voice control status.")]
    InvalidStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceHello {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "hello_build"
    )]
    pub build: Option<String>,
}
fn hello_build<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

fn fields(value: &JsonValue, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())))
}
fn frame<'a>(value: &'a JsonValue, kind: &str, body: &str) -> Option<&'a JsonValue> {
    (fields(value, &["type", body]) && value["type"].as_str() == Some(kind))
        .then(|| value.get(body))
        .flatten()
}

pub fn read_hello(value: &JsonValue) -> Option<VoiceHello> {
    if !fields(value, &["type", "protocol", "build"])
        || value["type"].as_str() != Some("hello")
        || value["protocol"].as_f64() != Some(1.0)
    {
        return None;
    }
    let build = match value.get("build") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .filter(|s| s.encode_utf16().count() <= MAX_BUILD_UTF16)?
                .into(),
        ),
    };
    Some(VoiceHello { build })
}
pub fn supports_window_commands(build: Option<&str>) -> bool {
    build.is_some_and(|s| s.ends_with("-window"))
}
pub fn engine_hello(build: &str) -> Result<Vec<u8>, ControlError> {
    #[derive(Serialize)]
    struct Hello<'a> {
        r#type: &'static str,
        protocol: u8,
        build: &'a str,
    }
    encode_serialized(&Hello {
        r#type: "hello",
        protocol: PROTOCOL_VERSION,
        build,
    })
}

fn optional_string(value: Option<&JsonValue>) -> bool {
    value.is_none_or(JsonValue::is_string)
}
fn one_of(value: &JsonValue, choices: &[&str]) -> bool {
    value.as_str().is_some_and(|s| choices.contains(&s))
}
fn language(value: &JsonValue) -> bool {
    VoiceLanguage::deserialize(value).is_ok()
}
fn updates(value: &JsonValue) -> bool {
    one_of(value, &["immediate", "after-you-speak"])
}
fn list(value: &JsonValue, predicate: impl Fn(&JsonValue) -> bool) -> bool {
    value.as_array().is_some_and(|v| v.iter().all(predicate))
}
fn settings_update(value: &JsonValue) -> bool {
    fields(value, &["model", "voice", "language", "updates"])
        && value.as_object().is_some_and(|v| !v.is_empty())
        && optional_string(value.get("model"))
        && value
            .get("voice")
            .is_none_or(|v| v.is_null() || v.is_string())
        && value
            .get("language")
            .is_none_or(|v| v.is_null() || language(v))
        && value.get("updates").is_none_or(updates)
}
fn valid_command(value: &JsonValue) -> bool {
    match value["type"].as_str() {
        Some("key") => {
            fields(value, &["type", "action"])
                && one_of(&value["action"], &["down", "up", "tap", "cancel"])
        }
        Some("focus") => {
            fields(value, &["type", "session"]) && optional_string(value.get("session"))
        }
        Some("window") => fields(value, &["type", "focused"]) && value["focused"].is_boolean(),
        Some("settings") => {
            fields(value, &["type", "settings"]) && settings_update(&value["settings"])
        }
        Some("call.start" | "call.end" | "shutdown") => fields(value, &["type"]),
        _ => false,
    }
}
fn valid_status(value: &JsonValue) -> bool {
    fields(
        value,
        &[
            "phase", "mode", "micMuted", "settings", "choices", "focus", "sessions", "captions",
            "notice", "error",
        ],
    ) && one_of(
        &value["phase"],
        &["off", "connecting", "listening", "speaking"],
    ) && one_of(&value["mode"], &["idle", "push-to-talk", "call"])
        && value["micMuted"].is_boolean()
        && ["focus", "notice", "error"]
            .iter()
            .all(|k| optional_string(value.get(k)))
        && value.get("settings").is_none_or(|s| {
            fields(
                s,
                &["provider", "model", "key", "voice", "language", "updates"],
            ) && ["provider", "model", "key"]
                .iter()
                .all(|k| s[k].is_string())
                && optional_string(s.get("voice"))
                && s.get("language").is_none_or(language)
                && s.get("updates").is_none_or(updates)
        })
        && value.get("choices").is_none_or(|c| {
            fields(c, &["models", "languages"])
                && list(&c["models"], |m| {
                    fields(
                        m,
                        &[
                            "model",
                            "label",
                            "available",
                            "reason",
                            "voices",
                            "defaultVoice",
                        ],
                    ) && m["model"].is_string()
                        && m["label"].is_string()
                        && m["available"].is_boolean()
                        && optional_string(m.get("reason"))
                        && list(&m["voices"], JsonValue::is_string)
                        && optional_string(m.get("defaultVoice"))
                })
                && list(&c["languages"], |l| {
                    fields(l, &["id", "label"]) && language(&l["id"]) && l["label"].is_string()
                })
        })
        && list(&value["sessions"], |s| {
            fields(s, &["session", "title", "state", "detail"])
                && s["session"].is_string()
                && s["title"].is_string()
                && optional_string(s.get("detail"))
                && one_of(&s["state"], &["idle", "working", "waiting"])
        })
        && list(&value["captions"], |c| {
            fields(c, &["id", "speaker", "text", "final"])
                && c["id"].is_string()
                && c["text"].is_string()
                && c["final"].is_boolean()
                && one_of(&c["speaker"], &["user", "felan", "action"])
        })
}
pub fn validate_command(value: &JsonValue) -> Result<VoiceCommand, ControlError> {
    if !valid_command(value) {
        return Err(ControlError::InvalidCommand);
    }
    VoiceCommand::deserialize(value).map_err(|_| ControlError::InvalidCommand)
}
pub fn read_command(value: &JsonValue) -> Option<VoiceCommand> {
    validate_command(frame(value, "command", "command")?).ok()
}
pub fn read_status(value: &JsonValue) -> Option<VoiceStatus> {
    VoiceStatus::deserialize(frame(value, "status", "status")?).ok()
}

pub fn command_frame_value(command: &JsonValue) -> Result<Vec<u8>, ControlError> {
    if !valid_command(command) {
        return Err(ControlError::InvalidCommand);
    }
    encode_envelope(b"{\"type\":\"command\",\"command\":", command)
}
pub fn status_frame_value(status: &JsonValue) -> Result<Vec<u8>, ControlError> {
    if !valid_status(status) {
        return Err(ControlError::InvalidStatus);
    }
    encode_envelope(b"{\"type\":\"status\",\"status\":", status)
}
fn encode_envelope(prefix: &[u8], body: &JsonValue) -> Result<Vec<u8>, ControlError> {
    if prefix.len() + felan_json::encoded_len(body) + 1 >= MAX_FRAME {
        return Err(ControlError::FrameTooLarge);
    }
    let body = felan_protocol::to_string(body);
    let mut out = Vec::with_capacity(prefix.len() + body.len() + 2);
    out.extend_from_slice(prefix);
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(b"}\n");
    Ok(out)
}
pub fn command_frame(command: &VoiceCommand) -> Result<Vec<u8>, ControlError> {
    if let VoiceCommand::Settings { settings } = command
        && settings.model.is_none()
        && settings.voice.is_unchanged()
        && settings.language.is_unchanged()
        && settings.updates.is_none()
    {
        return Err(ControlError::InvalidCommand);
    }
    #[derive(Serialize)]
    struct Frame<'a> {
        r#type: &'static str,
        command: &'a VoiceCommand,
    }
    encode_serialized(&Frame {
        r#type: "command",
        command,
    })
}
pub fn status_frame(status: &VoiceStatus) -> Result<Vec<u8>, ControlError> {
    #[derive(Serialize)]
    struct Frame<'a> {
        r#type: &'static str,
        status: &'a VoiceStatus,
    }
    encode_serialized(&Frame {
        r#type: "status",
        status,
    })
}
fn encode_serialized(value: &impl Serialize) -> Result<Vec<u8>, ControlError> {
    let mut text = felan_protocol::serialize(value).map_err(|_| ControlError::InvalidFrame)?;
    if text.len() >= MAX_FRAME {
        return Err(ControlError::FrameTooLarge);
    }
    text.push('\n');
    Ok(text.into_bytes())
}

pub fn encode_frame(value: &JsonValue) -> Result<Vec<u8>, ControlError> {
    if felan_json::encoded_len(value) >= MAX_FRAME {
        return Err(ControlError::FrameTooLarge);
    }
    let mut out = felan_protocol::to_string(value).into_bytes();
    out.push(b'\n');
    Ok(out)
}

/// The argument is one payload without its terminating LF. Schema checks belong to the receiver.
pub fn decode_frame(payload: &[u8]) -> Result<JsonValue, ControlError> {
    if payload.len() >= MAX_FRAME {
        return Err(ControlError::InvalidFrame);
    }
    let text = std::str::from_utf8(payload).map_err(|_| ControlError::InvalidFrame)?;
    felan_json::parse(text).map_err(|_| ControlError::InvalidFrame)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteDisposition {
    Ignore,
    Destroy,
    Write,
}
pub fn write_disposition(
    destroyed: bool,
    queued_bytes: usize,
    frame_bytes: usize,
) -> WriteDisposition {
    if destroyed {
        WriteDisposition::Ignore
    } else if queued_bytes
        .checked_add(frame_bytes)
        .is_none_or(|n| n > MAX_QUEUED_BYTES)
    {
        WriteDisposition::Destroy
    } else {
        WriteDisposition::Write
    }
}

#[derive(Debug, Default)]
pub struct FrameDecoder {
    pending: Vec<u8>,
    failed: bool,
}
impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn pending_bytes(&self) -> usize {
        self.pending.len()
    }
    pub fn is_failed(&self) -> bool {
        self.failed
    }
    pub fn push(
        &mut self,
        mut chunk: &[u8],
        mut on_frame: impl FnMut(JsonValue),
    ) -> Result<(), ControlError> {
        if self.failed {
            return Err(ControlError::InvalidFrame);
        }
        while !chunk.is_empty() {
            let newline = chunk.iter().position(|b| *b == b'\n');
            let n = newline.unwrap_or(chunk.len());
            if self.pending.len().saturating_add(n) >= MAX_FRAME {
                return self.fail();
            }
            if let Some(newline) = newline {
                let result = if self.pending.is_empty() {
                    decode_frame(&chunk[..n])
                } else {
                    self.pending.extend_from_slice(&chunk[..n]);
                    decode_frame(&self.pending)
                };
                self.pending.clear();
                match result {
                    Ok(value) => on_frame(value),
                    Err(_) => return self.fail(),
                }
                chunk = &chunk[newline + 1..];
            } else {
                self.pending.extend_from_slice(chunk);
                break;
            }
        }
        Ok(())
    }
    fn fail(&mut self) -> Result<(), ControlError> {
        self.pending.clear();
        self.failed = true;
        Err(ControlError::InvalidFrame)
    }
}
