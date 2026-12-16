use felan_protocol::JsonValue;
use felan_voice_media::driver::{HelperCommand, ProcessAudioPeer, ProcessKeyMonitor};
use felan_voice_protocol::{ports::*, types::*};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    task::Poll,
    time::Duration,
};
use tokio::sync::mpsc;

type Events = Arc<Mutex<Vec<JsonValue>>>;
fn audio_event(event: AudioPeerEvent) -> JsonValue {
    match event {
        AudioPeerEvent::State(state) => json!({"type":"state", "state":state}),
        AudioPeerEvent::Data(message) => json!({"type":"data", "message":message}),
        AudioPeerEvent::Playback(active) => json!({"type":"playback", "active":active}),
    }
}
fn status_json(status: KeyMonitorStatus) -> JsonValue {
    match status {
        KeyMonitorStatus::Available => json!({"available":true}),
        KeyMonitorStatus::Unavailable { reason, message } => {
            json!({"available":false,"reason":reason,"message":message})
        }
    }
}
fn key_event(event: KeyMonitorEvent) -> JsonValue {
    match event {
        KeyMonitorEvent::Key(action) => json!({"type":"key","action":action}),
        KeyMonitorEvent::Status(status) => json!({"type":"status","status":status_json(status)}),
    }
}
fn outcome(op: &str, result: VoiceResult<JsonValue>) -> JsonValue {
    match result {
        Ok(value) => json!({"op":op,"ok":value}),
        Err(e) => json!({"op":op,"error":e.0}),
    }
}
fn unit(result: VoiceResult<()>) -> VoiceResult<JsonValue> {
    result.map(|()| JsonValue::Null)
}
async fn until(
    events: &mut mpsc::UnboundedReceiver<JsonValue>,
    predicate: impl Fn(&JsonValue) -> bool,
) {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(30), events.recv())
            .await
            .expect("fixture event deadline")
            .expect("fixture listener ended");
        if predicate(&event) {
            return;
        }
    }
}
fn subscribe_audio(
    peer: &ProcessAudioPeer,
    events: &Events,
) -> (Subscription, mpsc::UnboundedReceiver<JsonValue>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let events = events.clone();
    let sub = peer.on_event(Arc::new(move |event| {
        let value = audio_event(event);
        events.lock().unwrap().push(value.clone());
        let _ = sender.send(value);
    }));
    (sub, receiver)
}
async fn replay(case: &JsonValue, node: &str) -> JsonValue {
    let name = case["name"].as_str().unwrap();
    let mode = case["mode"].as_str().unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = root.join("original/packages/voice/test/fixtures/helper.mjs");
    let mut command = HelperCommand::new(
        node,
        vec![fixture.clone().into_os_string()],
        vec![fixture.into_os_string(), "keys".into()],
    );
    command
        .env
        .insert("FELAN_TEST_HELPER_MODE".into(), mode.into());
    command.binary_override = Some(if mode == "missing" {
        root.join("crates/felan-voice-media/tests/missing-helper")
    } else {
        PathBuf::from(node)
    });
    let events: Events = Arc::default();
    let logs: Events = Arc::default();
    let target = logs.clone();
    if case["kind"] == "audio" {
        command.on_log = Some(Arc::new(move |line| {
            let line = if line.starts_with("helper pid ") {
                "helper pid <pid>".into()
            } else {
                line
            };
            target.lock().unwrap().push(json!(line));
        }));
    }
    let mut outcomes = Vec::new();
    if case["kind"] == "audio" {
        match ProcessAudioPeer::start(command).await {
            Err(e) => outcomes.push(outcome("start", Err(e))),
            Ok(peer) => {
                outcomes.push(outcome("start", Ok(JsonValue::Null)));
                let (_sub, mut received) = subscribe_audio(&peer, &events);
                for step in case["steps"].as_array().unwrap() {
                    let op = step[0].as_str().unwrap();
                    let value = &step[1];
                    let result = match op {
                        "devices" => peer
                            .list_devices()
                            .await
                            .map(|devices| serde_json::to_value(devices).unwrap()),
                        "offer" => peer
                            .create_offer_with_devices(
                                value["microphone"].as_str(),
                                value["speaker"].as_str(),
                                value["inputMuted"].as_bool(),
                            )
                            .await
                            .map(JsonValue::String),
                        "answer" => unit(peer.apply_answer(value.as_str().unwrap()).await),
                        "mute" => unit(peer.try_set_input_muted(value.as_bool().unwrap())),
                        "suppress" => {
                            unit(peer.try_set_speaker_suppressed(value.as_bool().unwrap()))
                        }
                        "send" => unit(peer.try_send(value)),
                        "stop" => unit(peer.stop().await),
                        "close" => unit(peer.close().await),
                        "overlap" => {
                            let first = peer.list_devices();
                            tokio::pin!(first);
                            assert!(matches!(futures::poll!(&mut first), Poll::Pending));
                            outcomes.push(outcome(
                                "duplicate-devices",
                                peer.list_devices()
                                    .await
                                    .map(|v| serde_json::to_value(v).unwrap()),
                            ));
                            let closed = peer.close().await;
                            let failure = first.await.unwrap_err();
                            closed.unwrap();
                            Ok(json!(failure.0))
                        }
                        "answer-timeout" => {
                            let answer = peer.apply_answer("wait");
                            tokio::pin!(answer);
                            assert!(matches!(futures::poll!(&mut answer), Poll::Pending));
                            until(&mut received, |event| event["state"] == "disconnected").await;
                            tokio::time::pause();
                            tokio::time::advance(Duration::from_millis(14_999)).await;
                            assert!(matches!(futures::poll!(&mut answer), Poll::Pending));
                            tokio::time::advance(Duration::from_millis(1)).await;
                            let result = unit(answer.await);
                            tokio::time::resume();
                            result
                        }
                        _ => panic!("unknown audio op {op} in {name}"),
                    };
                    outcomes.push(outcome(op, result));
                }
                outcomes.push(outcome("close", unit(peer.close().await)));
                outcomes.push(outcome("close-again", unit(peer.close().await)));
            }
        }
    } else {
        if mode == "no-ready" {
            tokio::time::pause();
        }
        let startup = ProcessKeyMonitor::start(command).await;
        if mode == "no-ready" {
            tokio::time::resume();
        }
        match startup {
            Err(e) => outcomes.push(outcome("start", Err(e))),
            Ok(monitor) => {
                outcomes.push(outcome("start", Ok(JsonValue::Null)));
                let (sender, mut received) = mpsc::unbounded_channel();
                let target = events.clone();
                let _sub = monitor.on_event(Arc::new(move |event| {
                    let value = key_event(event);
                    target.lock().unwrap().push(value.clone());
                    let _ = sender.send(value);
                }));
                for step in case["steps"].as_array().unwrap() {
                    let op = step[0].as_str().unwrap();
                    let value = &step[1];
                    match op {
                        "arm" => {
                            monitor.try_arm(value.as_bool().unwrap()).unwrap();
                            until(&mut received, |event| {
                                event["action"] == if value == true { "cancel" } else { "up" }
                            })
                            .await;
                            outcomes.push(outcome(op, Ok(JsonValue::Null)));
                        }
                        "arm-failure" => {
                            monitor.try_arm(true).unwrap();
                            until(&mut received, |event| event["status"]["reason"] == "failed")
                                .await;
                            outcomes.push(outcome(op, Ok(JsonValue::Null)));
                        }
                        "status" => {
                            if monitor.status().is_none() {
                                until(&mut received, |event| event["type"] == "status").await;
                            }
                            let mut value = status_json(monitor.status().unwrap());
                            value["message"] = json!("<pid>");
                            outcomes.push(outcome(op, Ok(value)));
                        }
                        _ => panic!("unknown key op {op} in {name}"),
                    }
                }
                outcomes.push(outcome("close", unit(monitor.close().await)));
                outcomes.push(outcome("close-again", unit(monitor.close().await)));
            }
        }
    }
    let mut events = events.lock().unwrap().clone();
    if mode == "stuck" {
        events.retain(|event| event["type"] != "status");
    }
    let result = json!({"outcomes":outcomes, "events":events, "logs":logs.lock().unwrap().clone()});
    let expected = json!({"outcomes":case["outcomes"],"events":case["events"],"logs":case["logs"]});
    assert_eq!(result, expected, "case {name}");
    result
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn recorded_original_helper_cases_replay_with_original_fixture() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let node = tokio::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .await
        .unwrap();
    assert!(node.status.success());
    let node = String::from_utf8(node.stdout).unwrap().trim().to_owned();
    let recording = felan_json::parse(include_str!("recording.json")).unwrap();
    let pin = std::fs::read_to_string(root.join("migration/ORIGINAL")).unwrap();
    assert_eq!(recording["commit"], pin.trim());
    for case in recording["cases"].as_array().unwrap() {
        replay(case, &node).await;
    }
}
