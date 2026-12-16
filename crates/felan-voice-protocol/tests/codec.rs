use felan_protocol::JsonValue as Value;
use felan_voice_protocol::{control::*, types::*};
use serde::Serialize;

fn value(input: &impl Serialize) -> Value {
    felan_json::parse(&felan_json::serialize(input).unwrap()).unwrap()
}
fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn ok(v: Value) -> Value {
    object([("ok", v)])
}
fn error(e: impl ToString) -> Value {
    object([("error", Value::String(e.to_string()))])
}
fn summary(bytes: &[u8]) -> Value {
    let mut hash = 14695981039346656037u64;
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(1099511628211);
    }
    object([
        ("bytes", Value::from(bytes.len())),
        ("hash", Value::from(format!("{hash:016x}"))),
    ])
}
fn encoded(result: Result<Vec<u8>, ControlError>) -> Value {
    match result {
        Ok(bytes) => ok(summary(&bytes)),
        Err(e) => error(e),
    }
}
fn expanded(spec: &Value) -> Vec<u8> {
    if let Some(bytes) = spec.get("bytes") {
        return bytes
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap() as u8)
            .collect();
    }
    format!(
        "{}{}{}",
        spec["prefix"].as_str().unwrap_or(""),
        spec["repeat"]
            .as_str()
            .unwrap_or("")
            .repeat(spec["count"].as_u64().unwrap_or(0) as usize),
        spec["suffix"].as_str().unwrap_or("")
    )
    .into_bytes()
}
fn run_case(op: &str, input: &Value) -> Value {
    match op {
        "hello" => ok(value(&read_hello(input))),
        "command" => ok(value(&read_command(input))),
        "status" => ok(value(&read_status(input))),
        "commandWriter" => encoded(command_frame_value(input)),
        "statusWriter" => encoded(status_frame_value(input)),
        "engineHello" => encoded(engine_hello(input.as_str().unwrap())),
        "helloWriter" => ok(summary(HELLO)),
        "supportsWindow" => ok(value(&supports_window_commands(input.as_str()))),
        "largeWriter" => {
            let command = VoiceCommand::Focus {
                session: Some("a".repeat(input["count"].as_u64().unwrap() as usize)),
            };
            encoded(command_frame(&command))
        }
        "receive" => {
            let mut decoder = FrameDecoder::new();
            let mut frames = Vec::new();
            let mut failure = None;
            for spec in input.as_array().unwrap() {
                if let Err(e) = decoder.push(&expanded(spec), |v| {
                    frames.push(summary(felan_protocol::to_string(&v).as_bytes()))
                }) {
                    failure = Some(e.to_string());
                }
            }
            ok(object([
                ("frames", Value::from(frames)),
                ("destroyed", value(&decoder.is_failed())),
                ("error", value(&failure)),
            ]))
        }
        "send" => {
            let destroyed = input["destroyed"].as_bool().unwrap();
            let size = input["size"].as_u64().unwrap() as usize;
            let disposition =
                write_disposition(destroyed, input["queued"].as_u64().unwrap() as usize, size);
            let writes = if disposition == WriteDisposition::Write {
                vec![summary(&vec![b'a'; size])]
            } else {
                Vec::new()
            };
            ok(object([
                (
                    "destroyed",
                    value(&(destroyed || disposition == WriteDisposition::Destroy)),
                ),
                ("writes", Value::from(writes)),
            ]))
        }
        "key" => {
            let platform = input["platform"].as_str().unwrap();
            let key = input["key"].as_str();
            ok(object([
                ("default", value(&default_voice_key_for(platform))),
                (
                    "configured",
                    value(&configured_voice_key_for(key, platform)),
                ),
                ("label", value(&voice_key_label(key.unwrap_or("")))),
            ]))
        }
        "config" => {
            let config = VoiceConfigValue::deserialize(&input["config"]).unwrap();
            ok(value(&voice_settings_from_config_for(
                Some(&config),
                input["platform"].as_str().unwrap(),
            )))
        }
        _ => panic!("Unknown recording operation {op}"),
    }
}
use serde::Deserialize;
fn replay(op: &str) {
    let recording = felan_json::parse(include_str!("cases.json")).unwrap();
    let mut count = 0;
    for case in recording
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| case["op"] == op)
    {
        assert_eq!(
            run_case(op, &case["input"]),
            case["expected"],
            "{}",
            case["name"]
        );
        count += 1;
    }
    assert!(count > 0);
}
macro_rules! replay_tests { ($($name:ident => $op:literal),* $(,)?) => { $(#[test] fn $name() { replay($op); })* }; }
replay_tests! {
    hello_parser => "hello", command_parser => "command", status_parser => "status",
    command_writer => "commandWriter", status_writer => "statusWriter", engine_hello_writer => "engineHello",
    hello_writer => "helloWriter", window_capability => "supportsWindow", large_writer => "largeWriter",
    receive_chunks_and_limits => "receive", send_queue_limits => "send", key_defaults => "key", config_settings => "config",
}

#[test]
fn typed_commands_round_trip_and_preserve_clear() {
    let recording = felan_json::parse(include_str!("cases.json")).unwrap();
    for case in recording
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["op"] == "command")
    {
        if let Some(command) = read_command(&case["input"]) {
            let bytes = command_frame(&command).unwrap();
            assert_eq!(
                read_command(&decode_frame(&bytes[..bytes.len() - 1]).unwrap()),
                Some(command)
            );
        }
    }
    let update = VoiceSettingsUpdate {
        model: None,
        voice: SettingsChange::Clear,
        language: SettingsChange::Unchanged,
        updates: None,
    };
    assert_eq!(felan_json::serialize(&update).unwrap(), "{\"voice\":null}");
}

#[test]
fn typed_statuses_round_trip() {
    let recording = felan_json::parse(include_str!("cases.json")).unwrap();
    for case in recording
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["op"] == "status")
    {
        if let Some(status) = read_status(&case["input"]) {
            let bytes = status_frame(&status).unwrap();
            assert_eq!(
                read_status(&decode_frame(&bytes[..bytes.len() - 1]).unwrap()),
                Some(status)
            );
        }
    }
}
#[test]
fn decoder_handles_every_utf8_split_and_stays_failed() {
    let bytes = "{\"text\":\"A😀é中\\n\"}\n".as_bytes();
    for split in 0..=bytes.len() {
        let mut decoder = FrameDecoder::new();
        let mut frames = Vec::new();
        decoder.push(&bytes[..split], |v| frames.push(v)).unwrap();
        decoder.push(&bytes[split..], |v| frames.push(v)).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(decoder.pending_bytes(), 0);
    }
    let mut decoder = FrameDecoder::new();
    assert_eq!(
        decoder.push(b"bad\n", |_| panic!()),
        Err(ControlError::InvalidFrame)
    );
    assert_eq!(
        decoder.push(b"1\n", |_| panic!()),
        Err(ControlError::InvalidFrame)
    );
}

#[test]
fn inherited_json_representation_gaps_remain_explicit() {
    let cases = felan_json::parse(include_str!("json-gaps.json")).unwrap();
    for case in cases.as_array().unwrap() {
        assert_eq!(case["expected"]["destroyed"], false, "{}", case["name"]);
        assert_eq!(case["expected"]["frames"].as_array().unwrap().len(), 1);
        let mut decoder = FrameDecoder::new();
        let mut emitted = false;
        let mut failure = None;
        for spec in case["input"].as_array().unwrap() {
            failure = decoder.push(&expanded(spec), |_| emitted = true).err();
        }
        assert_eq!(
            failure,
            Some(ControlError::InvalidFrame),
            "{}",
            case["name"]
        );
        assert!(!emitted);
    }
}
