use felan_models::AssistantMessage;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{error::Error, fmt::Write};

pub const MESSAGE_SIZES: [usize; 3] = [50, 2_000, 20_000];

pub fn text(tokens: usize) -> String {
    " word".repeat(tokens - 2) + " \"é🙂\"\n"
}

fn assistant(tokens: usize) -> Value {
    json!({
        "role": "assistant",
        "content": [{ "type": "text", "text": text(tokens) }],
        "api": "openai-completions",
        "provider": "openai",
        "model": "gpt-test",
        "usage": {
            "input": 50, "output": tokens, "cacheRead": 0, "cacheWrite": 0,
            "totalTokens": 50 + tokens,
            "cost": { "input": 0.0000001, "output": 0.01, "cacheRead": 0,
                      "cacheWrite": 0, "total": 0.0100001 },
        },
        "stopReason": "pending",
        "timestamp": 1_700_000_000_000_i64,
    })
}

pub fn messages(turns: usize) -> Vec<Value> {
    (0..turns)
        .flat_map(|i| {
            let timestamp = 1_700_000_000_000_u64 + 2 * i as u64;
            let mut answer = assistant(400);
            answer["timestamp"] = json!(timestamp + 1);
            [
                json!({"role": "user", "content": format!("{i}:{}", text(50)),
                    "timestamp": timestamp}),
                answer,
            ]
        })
        .collect()
}

pub fn message_frame(tokens: usize) -> Value {
    json!({"v": 1, "message": assistant(tokens)})
}

pub fn typed_message(frame: &Value) -> serde_json::Result<AssistantMessage> {
    AssistantMessage::deserialize(&frame["message"])
}

pub fn history_frame(history: &[Value]) -> Value {
    json!({"v": 1, "messages": history})
}

#[derive(Deserialize)]
struct Recording {
    node: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    bytes: usize,
    sha256: String,
}

pub fn check_recording() -> Result<(usize, String), Box<dyn Error>> {
    let recording: Recording = serde_json::from_str(include_str!("../cases.json"))?;
    let inputs = MESSAGE_SIZES
        .map(|tokens| (format!("{tokens}-token"), message_frame(tokens)))
        .into_iter()
        .chain([
            ("500-turn".into(), history_frame(&messages(500))),
            (
                "json-edges".into(),
                felan_json::parse(r#"{"named":"\u0001\u2028","10":1e21,"2":1e-7,"01":-0}"#)?,
            ),
        ]);
    let cases: Vec<_> = inputs.collect();
    if cases.len() != recording.cases.len() {
        return Err("The number of recorded cases changed.".into());
    }
    for ((name, value), expected) in cases.iter().zip(&recording.cases) {
        let actual = felan_protocol::encode_frame(value)?;
        let mut hash = String::new();
        for byte in Sha256::digest(&actual) {
            write!(&mut hash, "{byte:02x}")?;
        }
        if *name != expected.name || actual.len() != expected.bytes || hash != expected.sha256 {
            return Err(format!(
                "{}: got {} bytes and {hash}, expected {} bytes and {} for {}",
                name,
                actual.len(),
                expected.bytes,
                expected.sha256,
                expected.name,
            )
            .into());
        }
    }
    Ok((cases.len(), recording.node))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_frame_bytes_match() -> Result<(), Box<dyn Error>> {
        check_recording()?;
        Ok(())
    }

    #[test]
    fn plain_json_is_not_a_drop_in_replacement() -> Result<(), Box<dyn Error>> {
        let frame = message_frame(50);
        let typed = typed_message(&frame)?;
        assert_ne!(
            felan_json::to_string(&frame["message"]),
            serde_json::to_string(&typed)?
        );
        assert_eq!(
            felan_json::to_string(&frame["message"]),
            felan_json::serialize(&typed)?,
        );
        Ok(())
    }
}
