use felan_tui::voice_terminal::VoiceInput;
use felan_voice_protocol::{VoiceCommand, VoiceStatus};
use felan_voice_runtime::terminal_focus::terminal_focus;
use serde_json::{Value, json};

fn assert_commands(actual: &[VoiceCommand], expected: &Value, context: &str) {
    assert_eq!(
        felan_json::to_string(&json!(actual)),
        felan_json::to_string(expected),
        "{context}",
    );
}

fn replay(record: &Value) {
    let name = record["name"].as_str().unwrap();
    let kitty = record["kitty"].as_bool().unwrap();
    let mut status_json = record["initial"].clone();
    let mut status: VoiceStatus = serde_json::from_value(status_json.clone()).unwrap();
    let mut input = VoiceInput::default();
    let mut commands = vec![VoiceCommand::Window { focused: true }];
    assert_commands(&commands, &record["initialCommands"], name);

    for (index, step) in record["steps"].as_array().unwrap().iter().enumerate() {
        let context = format!("{name}, step {index}");
        let mut effects = Vec::new();
        let mut delivered = Vec::new();
        if let Some(data) = step["input"].as_str() {
            if let Some(focused) = terminal_focus(data) {
                if !input.quitting {
                    effects.push(VoiceCommand::Window { focused });
                }
            } else {
                delivered.push(data);
                if let Some(command) = input.handle(data, &status, kitty) {
                    effects.push(command);
                }
            }
        }
        if let Some(change) = step["update"].as_object() {
            for (key, value) in change {
                status_json
                    .as_object_mut()
                    .unwrap()
                    .insert(key.clone(), value.clone());
            }
            status = serde_json::from_value(status_json.clone()).unwrap();
        }
        if step["abort"].as_bool() == Some(true) {
            input.quitting = true;
        }
        assert_commands(&effects, &step["expected"], &context);
        assert_eq!(
            felan_json::to_string(&json!(delivered)),
            felan_json::to_string(&step["delivered"]),
            "{context}, input delivery",
        );
        commands.extend(effects);
    }

    assert!(input.quitting, "{name}, no quit or abort occurred");
    let mut cleanup = Vec::new();
    if let Some(command) = input.release() {
        cleanup.push(command);
    }
    cleanup.push(VoiceCommand::Window { focused: false });
    assert_commands(&cleanup, &record["cleanup"], &format!("{name}, cleanup"));
    commands.extend(cleanup);
    assert_commands(&commands, &record["expected"], name);
    assert!(
        input.release().is_none(),
        "{name}, release was not idempotent"
    );
}

fn replay_group(group: &str, expected_count: usize) {
    let records = felan_json::parse(include_str!("voice-input-cases.json")).unwrap();
    let mut count = 0;
    for record in records.as_array().unwrap() {
        if record["group"].as_str() == Some(group) {
            replay(record);
            count += 1;
        }
    }
    assert_eq!(count, expected_count, "{group} recording count");
    println!("{count} original voice input cases matched for {group}");
}

#[test]
fn original_kitty_modifiers_repeats_and_releases() {
    replay_group("kitty", 10);
}

#[test]
fn original_setting_changes_preserve_held_key_identity() {
    replay_group("settings", 2);
}

#[test]
fn original_legacy_keys_tap_without_holding() {
    replay_group("legacy", 2);
}

#[test]
fn original_quit_keys_leave_the_call_running() {
    replay_group("quit", 3);
}

#[test]
fn original_quit_and_abort_release_held_keys() {
    replay_group("cleanup", 5);
}

#[test]
fn original_right_option_ignores_terminal_keys() {
    replay_group("right-option", 2);
}

#[test]
fn original_focus_reports_bypass_the_view() {
    replay_group("focus", 4);
}
