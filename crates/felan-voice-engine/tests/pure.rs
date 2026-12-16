use std::time::Duration;

use felan_protocol::JsonValue;
use felan_voice_engine::{
    captions::Captions,
    conversation::{Conversation, ConversationEntry},
    gesture::{PendingKind, VoiceGesture, holding, key_gesture, reset_gesture},
    instructions::{self, CallInstructions},
    protocol,
    speech::{SpeechActivity, SpeechEffects},
};
use felan_voice_protocol::VoiceSpeaker;
use serde::de::DeserializeOwned;
use serde_json::json;

fn decode<T: DeserializeOwned>(value: &JsonValue) -> T {
    serde_json::from_value(value.clone()).expect("recording has the declared input type")
}

fn millis(value: &JsonValue) -> Duration {
    Duration::from_millis(value.as_u64().expect("recorded milliseconds"))
}

fn string(value: &JsonValue) -> &str {
    value.as_str().expect("recorded string")
}

fn entries(input: &JsonValue) -> Vec<ConversationEntry> {
    decode(input)
}

fn run_gesture(input: &JsonValue) -> JsonValue {
    let mut state = VoiceGesture::default();
    JsonValue::Array(input["keys"].as_array().unwrap().iter().map(|step| {
        let result = if step[0] == "reset" {
            state = reset_gesture(&state);
            None
        } else {
            let result = key_gesture(&state, decode(&step[0]), millis(&step[1]), input["inCall"].as_bool().unwrap());
            state = result.state;
            Some(result)
        };
        let mut output = json!({"holding": holding(&state), "latched": state.latched});
        if let Some(press) = state.press {
            output["press"] = json!({"at": press.at.as_millis() as u64, "intercepted": press.intercepted, "double": press.double});
        }
        if let Some(pending) = state.pending {
            output["pending"] = json!({"kind": if pending.kind == PendingKind::Press { "press" } else { "tap" }, "until": pending.until.as_millis() as u64});
        }
        if let Some(interrupt) = result.and_then(|result| result.interrupt) { output["interrupt"] = json!(interrupt); }
        if result.is_some_and(|result| result.toggle_call) { output["toggleCall"] = json!(true); }
        output
    }).collect())
}

fn run_captions(input: &JsonValue) -> JsonValue {
    let mut captions = Captions::default();
    JsonValue::Array(input.as_array().unwrap().iter().map(|step| {
        let new_turn = match string(&step[0]) {
            "delta" => Some(captions.delta(decode(&step[1]), string(&step[2]), step[3].as_str(), millis(&step[4]))),
            "done" => { captions.turn_done(decode(&step[1]), step.get(2).and_then(JsonValue::as_str)); None }
            "finish" => { captions.finish(decode(&step[1])); None }
            "action" => { captions.action(string(&step[1])); None }
            _ => panic!("unknown recorded captions operation"),
        };
        let mut output = json!({"entries": captions.entries(), "cursor": captions.cursor(), "after": captions.after(captions.cursor().saturating_sub(2))});
        if let Some(new_turn) = new_turn { output["newTurn"] = json!(new_turn); }
        output
    }).collect())
}

fn run_conversation(input: &JsonValue) -> JsonValue {
    let mut conversation = Conversation::default();
    for step in input.as_array().unwrap() {
        if step[0] == "add" {
            conversation.add(decode(&step[1]), step.get(2).and_then(JsonValue::as_str));
        } else {
            conversation.remove(string(&step[1]));
        }
    }
    json!(conversation.entries())
}

fn run_speech(input: &JsonValue) -> JsonValue {
    let mut speech = SpeechActivity::default();
    JsonValue::Array(input.as_array().unwrap().iter().map(|step| {
        let effects = match string(&step[0]) {
            "input" => speech.input(step[1].as_bool().unwrap(), millis(&step[2])),
            "output" => speech.output(step[1].as_bool().unwrap(), step[2].as_bool().unwrap(), millis(&step[3])),
            "inputDone" => speech.input_done(),
            "outputDone" => speech.output_done(),
            "playback" => speech.playback(step[1].as_bool().unwrap()),
            "interrupt" => speech.interrupt(millis(&step[1])),
            "tick" => speech.tick(millis(&step[1])),
            "close" => { speech.close(); SpeechEffects::default() }
            _ => panic!("unknown recorded speech operation"),
        };
        assert_eq!(speech.take_suppression(), effects.suppression);
        let mut output = json!({"userSpeaking": speech.user_speaking, "speaking": speech.speaking(), "changed": effects.changed, "deadline": speech.deadline().map(|deadline| deadline.as_millis() as u64)});
        if let Some(suppression) = effects.suppression { output["suppression"] = json!(suppression); }
        output
    }).collect())
}

fn result(value: Result<String, String>) -> JsonValue {
    match value {
        Ok(text) => json!({"ok": text}),
        Err(error) => json!({"error": error}),
    }
}

fn run(kind: &str, input: &JsonValue) -> JsonValue {
    match kind {
        "gesture" => run_gesture(input),
        "captions" => run_captions(input),
        "conversation" => run_conversation(input),
        "speech" => run_speech(input),
        "provider" => json!(protocol::provider_event(input)),
        "identifier" => json!(protocol::identifier(input)),
        "record" => json!(protocol::record(input)),
        "safeLine" => json!(protocol::safe_line(
            string(&input["text"]),
            input["limit"].as_u64().unwrap() as usize
        )),
        "utf8Prefix" => json!(protocol::utf8_prefix(
            string(&input["text"]),
            input["limit"].as_u64().unwrap() as usize
        )),
        "update" => json!(instructions::update_text(
            &decode(&input["update"]),
            decode(&input["origin"])
        )),
        "progress" => json!(instructions::progress_text(
            string(&input["title"]),
            string(&input["text"])
        )),
        "declined" => json!(instructions::DECLINED_DELEGATION_TEXT),
        "initial" => json!(instructions::initial_items(&entries(input))),
        "call" => result(instructions::call_instructions(CallInstructions {
            focus: input["focus"].as_str(),
            language: input["language"].as_str(),
            sessions: &decode::<Vec<_>>(&input["sessions"]),
            conversation: &entries(&input["conversation"]),
            focus_context: input.get("focusContext").map(decode).as_ref(),
        })),
        "router" => result(instructions::router_instructions(
            input["focus"].as_str(),
            &decode::<Vec<_>>(&input["sessions"]),
            &entries(&input["conversation"]),
            input["language"].as_str(),
        )),
        _ => panic!("unknown recording kind"),
    }
}

fn check(kinds: &[&str]) {
    let recording =
        felan_json::parse(include_str!("../fixtures/pure.json")).expect("valid original recording");
    let mut checked = 0;
    for case in recording["cases"].as_array().unwrap() {
        let kind = string(&case["kind"]);
        if !kinds.contains(&kind) {
            continue;
        }
        let actual = run(kind, &case["input"]);
        let actual = felan_json::parse(&felan_json::to_string(&actual)).unwrap();
        assert_eq!(actual, case["expected"], "{}", string(&case["name"]));
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn recorded_gestures() {
    check(&["gesture"]);
}

#[test]
fn recorded_captions() {
    check(&["captions"]);
}

#[test]
fn recorded_conversation() {
    check(&["conversation"]);
}

#[test]
fn recorded_provider_protocol() {
    check(&["provider", "identifier", "record", "safeLine", "utf8Prefix"]);
}

#[test]
fn recorded_instructions() {
    check(&[
        "update", "progress", "declined", "initial", "call", "router",
    ]);
}

#[test]
fn recorded_speech_activity() {
    check(&["speech"]);
}

#[test]
fn recorded_split_surrogates_report_string_incompatibility() {
    let recording = felan_json::parse(include_str!("../fixtures/pure.json")).unwrap();
    for case in recording["surrogates"].as_array().unwrap() {
        let prefix = string(&case["prefix"]);
        let suffix = string(&case["suffix"]);
        let actual = if case["kind"] == "provider-transcript" {
            match protocol::provider_event(&json!({"type": "input_transcript.added", "item": {"text": format!("{prefix}{suffix}")}})).unwrap() {
                protocol::ProviderEvent::Delta { text, .. } => text,
                _ => unreachable!(),
            }
        } else {
            let mut captions = Captions::default();
            captions.delta(VoiceSpeaker::User, prefix, None, Duration::ZERO);
            captions.delta(VoiceSpeaker::User, suffix, None, Duration::from_millis(1));
            captions.entries()[0].text.clone()
        };
        assert_eq!(actual, string(&case["utf8"]), "{}", case["kind"]);
        assert_ne!(
            felan_json::to_string(&json!(actual)),
            string(&case["serialized"]),
            "Rust strings cannot represent the original's lone UTF-16 surrogate"
        );
        let units = case["codeUnits"].as_array().unwrap();
        assert_eq!(
            units.last().unwrap().as_u64().unwrap(),
            u64::from(suffix.encode_utf16().next().unwrap())
        );
    }
}
