use serde::{Deserialize, Deserializer, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

pub const PROTOCOL_VERSION: u8 = 1;
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_DEVICE_BYTES: usize = 512;
pub const MAX_DEVICES: usize = 32;
const MAX_LINE_BYTES: usize = 512 * 1024;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    ListDevices {},
    Start {
        #[serde(default, deserialize_with = "present")]
        microphone: Option<String>,
        #[serde(default, deserialize_with = "present")]
        speaker: Option<String>,
        #[serde(default, deserialize_with = "present")]
        input_muted: Option<bool>,
    },
    ApplyAnswer {
        sdp: String,
    },
    SetInputMuted {
        muted: bool,
    },
    SetSpeakerSuppressed {
        suppressed: bool,
    },
    SendData {
        message: String,
    },
    Stop {},
    Shutdown {},
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

impl Command {
    pub fn parse(line: &[u8]) -> Result<Self, &'static str> {
        let command = serde_json::from_slice(line).map_err(|_| "invalid voice helper command")?;
        match &command {
            Self::Start {
                microphone,
                speaker,
                ..
            } if [microphone, speaker]
                .into_iter()
                .flatten()
                .any(|id| id.len() > MAX_DEVICE_BYTES) =>
            {
                Err("audio device id exceeds 512 bytes")
            }
            Self::ApplyAnswer { sdp } if sdp.len() > MAX_MESSAGE_BYTES => {
                Err("answer SDP exceeds 64 KiB")
            }
            Self::SendData { message } if message.len() > MAX_MESSAGE_BYTES => {
                Err("data-channel message exceeds 64 KiB")
            }
            Self::SendData { message }
                if serde_json::from_str::<serde_json::Value>(message).is_err() =>
            {
                Err("data-channel message is not JSON")
            }
            _ => Ok(command),
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Connecting,
    Connected,
    Disconnected,
    Failed,
    Closed,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Ready {
        version: u8,
    },
    Devices {
        inputs: Vec<AudioDevice>,
        outputs: Vec<AudioDevice>,
    },
    Offer {
        sdp: String,
    },
    State {
        state: State,
    },
    Data {
        message: String,
    },
    Playback {
        active: bool,
    },
    Level {
        input: f32,
        output: f32,
    },
    Error {
        message: String,
    },
    Stopped,
}

impl Event {
    pub fn error(message: impl Into<String>) -> Self {
        Self::Error {
            message: message.into(),
        }
    }
}

#[derive(Serialize)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

pub async fn read_command(
    reader: &mut (impl AsyncBufRead + Unpin),
) -> std::io::Result<Option<Result<Command, &'static str>>> {
    read_command_with(reader, Command::parse).await
}

pub async fn read_command_with<T>(
    reader: &mut (impl AsyncBufRead + Unpin),
    parse: impl FnOnce(&[u8]) -> Result<T, &'static str>,
) -> std::io::Result<Option<Result<T, &'static str>>> {
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let bytes = reader.fill_buf().await?;
        if bytes.is_empty() {
            if !oversized && line.is_empty() {
                return Ok(None);
            }
            break;
        }
        let newline = bytes.iter().position(|byte| *byte == b'\n');
        let count = newline.unwrap_or(bytes.len());
        if !oversized {
            if line.len() + count > MAX_LINE_BYTES {
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(&bytes[..count]);
            }
        }
        reader.consume(count + usize::from(newline.is_some()));
        if newline.is_some() {
            break;
        }
    }
    Ok(Some(if oversized {
        Err("voice helper command line exceeds 512 KiB")
    } else {
        parse(&line)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_require_the_exact_fields() {
        for invalid in [
            r#"{"type":"stop","surplus":true}"#,
            r#"{"type":"list_devices","surplus":true}"#,
            r#"{"type":"start","input_muted":null}"#,
            r#"{"type":"start","microphone":null}"#,
            r#"{"type":"start","extra":1}"#,
            r#"{"type":"start_dictation"}"#,
            r#"{"type":"send_data","message":{}}"#,
            r#"{"type":"send_data","message":"not JSON"}"#,
        ] {
            assert!(
                Command::parse(invalid.as_bytes()).is_err(),
                "allowed {invalid}"
            );
        }
        assert!(matches!(
            Command::parse(br#"{"type":"start","input_muted":true}"#),
            Ok(Command::Start {
                input_muted: Some(true),
                ..
            })
        ));
    }

    #[test]
    fn field_limits_use_utf8_bytes() {
        for (command, key, size) in [
            ("start", "microphone", MAX_DEVICE_BYTES),
            ("apply_answer", "sdp", MAX_MESSAGE_BYTES),
        ] {
            for extra in [0, 1] {
                let field = "💡".repeat(size / 4 + extra);
                let line = format!(r#"{{"type":"{command}","{key}":"{field}"}}"#);
                assert_eq!(Command::parse(line.as_bytes()).is_ok(), extra == 0);
            }
        }
        let message = serde_json::to_string(&"a".repeat(MAX_MESSAGE_BYTES - 2)).unwrap();
        let command = serde_json::json!({"type":"send_data", "message":message});
        assert!(Command::parse(command.to_string().as_bytes()).is_ok());
    }

    #[tokio::test]
    async fn oversized_lines_are_drained_without_losing_the_next_command() {
        let mut input = vec![b' '; MAX_LINE_BYTES + 1];
        input.extend_from_slice(b"\n{\"type\":\"stop\"}\r\n");
        let mut reader = tokio::io::BufReader::with_capacity(256, input.as_slice());
        assert!(matches!(
            read_command(&mut reader).await.unwrap(),
            Some(Err(_))
        ));
        assert!(matches!(
            read_command(&mut reader).await.unwrap(),
            Some(Ok(Command::Stop {}))
        ));
        assert!(read_command(&mut reader).await.unwrap().is_none());
    }
}
