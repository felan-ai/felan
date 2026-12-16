use felan_protocol::JsonValue;
use felan_voice_protocol::types::{AudioPeerState, KeyUnavailableReason, VoiceKeyAction};
use serde::{Deserialize, Serialize};

pub const MAX_LINE_BYTES: usize = 512 * 1024;
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_DEVICE_ID_BYTES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelperDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperDevices {
    pub inputs: Vec<HelperDevice>,
    pub outputs: Vec<HelperDevice>,
}

pub(super) enum Event {
    Ready(f64),
    Devices(HelperDevices),
    Offer(String),
    State(AudioPeerState),
    Data(JsonValue),
    Playback(bool),
    Error(String),
    Stopped,
    Listening,
    Unavailable(KeyUnavailableReason, String),
    Key(VoiceKeyAction),
}

pub(super) fn parse(line: &[u8], keys: bool) -> Option<Event> {
    let text = std::str::from_utf8(line).ok()?;
    let value = felan_json::parse(text.strip_prefix('\u{feff}').unwrap_or(text)).ok()?;
    let map = value.as_object()?;
    let string = |key| map.get(key)?.as_str();
    let event = match (string("type")?, map.len()) {
        ("ready", 2) => {
            let version = map.get("version")?.as_f64()?;
            if version.fract() != 0.0 || version.abs() > 9_007_199_254_740_991.0 {
                return None;
            }
            Event::Ready(version)
        }
        ("devices", 3) if !keys => Event::Devices(HelperDevices {
            inputs: devices(map.get("inputs")?)?,
            outputs: devices(map.get("outputs")?)?,
        }),
        ("offer", 2) if !keys => Event::Offer(bounded(string("sdp")?, MAX_MESSAGE_BYTES)?),
        ("state", 2) if !keys => {
            Event::State(serde_json::from_value(map.get("state")?.clone()).ok()?)
        }
        ("data", 2) if !keys => {
            let message = string("message")?;
            if message.len() > MAX_MESSAGE_BYTES {
                return None;
            }
            Event::Data(felan_json::parse(message).ok()?)
        }
        ("playback", 2) if !keys => Event::Playback(map.get("active")?.as_bool()?),
        ("error", 2) if !keys => Event::Error(string("message")?.into()),
        ("stopped", 1) if !keys => Event::Stopped,
        ("listening", 1) if keys => Event::Listening,
        ("unavailable", 3) if keys => Event::Unavailable(
            serde_json::from_value(map.get("reason")?.clone()).ok()?,
            string("message")?.into(),
        ),
        ("key", 2) if keys => Event::Key(match string("action")? {
            "down" => VoiceKeyAction::Down,
            "up" => VoiceKeyAction::Up,
            "cancel" => VoiceKeyAction::Cancel,
            _ => return None,
        }),
        _ => return None,
    };
    Some(event)
}

fn bounded(value: &str, max: usize) -> Option<String> {
    (value.len() <= max).then(|| value.to_owned())
}

fn devices(value: &JsonValue) -> Option<Vec<HelperDevice>> {
    value
        .as_array()?
        .iter()
        .map(|value| {
            let map = value.as_object()?;
            if map.len() != 3 {
                return None;
            }
            Some(HelperDevice {
                id: bounded(map.get("id")?.as_str()?, MAX_DEVICE_ID_BYTES)?,
                name: map.get("name")?.as_str()?.into(),
                is_default: map.get("is_default")?.as_bool()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn event_json(event: Option<Event>) -> JsonValue {
        match event {
            None => JsonValue::Null,
            Some(Event::Ready(version)) => json!({"type":"ready","version":version}),
            Some(Event::Devices(devices)) => {
                json!({"type":"devices","inputs":devices.inputs,"outputs":devices.outputs})
            }
            Some(Event::Offer(sdp)) => json!({"type":"offer","sdp":sdp}),
            Some(Event::State(state)) => json!({"type":"state","state":state}),
            Some(Event::Data(message)) => json!({"type":"data","message":message}),
            Some(Event::Playback(active)) => json!({"type":"playback","active":active}),
            Some(Event::Error(message)) => json!({"type":"error","message":message}),
            Some(Event::Stopped) => json!({"type":"stopped"}),
            Some(Event::Listening) => json!({"type":"listening"}),
            Some(Event::Unavailable(reason, message)) => {
                json!({"type":"unavailable","reason":reason,"message":message})
            }
            Some(Event::Key(action)) => json!({"type":"key","action":action}),
        }
    }
    #[test]
    fn original_protocol_recording_matches() {
        let recording = felan_json::parse(include_str!("../../tests/recording.json")).unwrap();
        for (index, case) in recording["protocolCases"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let parsed = parse(
                case["line"].as_str().unwrap().as_bytes(),
                case["keys"].as_bool().unwrap(),
            );
            assert_eq!(
                felan_json::to_string(&event_json(parsed)),
                felan_json::to_string(&case["ok"]),
                "protocol case {index}"
            );
        }
    }
}
