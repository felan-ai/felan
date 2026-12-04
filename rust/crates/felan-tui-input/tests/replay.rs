use std::sync::{Arc, RwLock};

use felan_tui_input::{
    InputEvent, Key, KeyContext, KeybindingDefinition, KeybindingDefinitions, KeybindingValue,
    KeybindingsConfig, KeybindingsManager, KillRing, KillRingPushOptions, StdinBuffer,
    StdinBufferOptions, UndoStack, decode_kitty_printable, decode_printable_key, get_keybindings,
    get_select_page_index, is_key_release, is_key_repeat, is_kitty_protocol_active, matches_key,
    parse_key, set_keybindings, set_kitty_protocol_active,
};
use serde_json::{Value, json};

fn rows(data: &str) -> impl Iterator<Item = Value> {
    data.lines()
        .map(|line| felan_json::parse(line).expect("valid JSONL recording"))
}

fn string(value: &Value) -> &str {
    value.as_str().expect("recorded string")
}

fn array(value: &Value) -> &[Value] {
    value.as_array().expect("recorded array")
}

fn check(diffs: &mut Vec<String>, name: &str, actual: &Value, expected: &Value) {
    let actual = felan_json::to_string(actual);
    let expected = felan_json::to_string(expected);
    if actual != expected {
        diffs.push(format!("{name}: expected {expected}, got {actual}"));
    }
}

fn finish(name: &str, count: usize, diffs: Vec<String>) {
    if !diffs.is_empty() {
        let preview = diffs
            .iter()
            .take(15)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        panic!("{}/{count} {name} rows differ:\n{preview}", diffs.len());
    }
    println!("{name}: {count} rows checked");
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn char_utf16(ch: char) -> Vec<u16> {
    ch.encode_utf16(&mut [0; 2]).to_vec()
}

#[test]
fn recorded_keys() {
    let mut count = 0;
    let mut non_scalar_outputs = Vec::new();
    let mut diffs = Vec::new();
    for row in rows(include_str!("../cases/keys.jsonl")) {
        let name = string(&row[0]);
        let data = string(&row[1]).as_bytes();
        let active = row[2].as_bool().expect("recorded protocol state");
        set_kitty_protocol_active(active);
        assert_eq!(is_kitty_protocol_active(), active);
        let context = KeyContext {
            kitty_protocol_active: active,
            windows_terminal: name == "windows-terminal/raw-backspace",
        };
        let parsed = context.parse_key(data);
        let matches: Vec<_> = array(&row[3])
            .iter()
            .map(|id| context.matches_key(data, string(id)))
            .collect();
        if data != b"\x08" {
            assert_eq!(parse_key(data), parsed, "{name}");
            assert!(
                array(&row[3])
                    .iter()
                    .zip(&matches)
                    .all(|(id, matched)| matches_key(data, string(id)) == *matched),
                "{name}"
            );
        }
        let actual = json!([
            parsed,
            matches,
            is_key_release(data),
            is_key_repeat(data),
            decode_kitty_printable(data).map(char_utf16),
            decode_printable_key(data).map(char_utf16)
        ]);
        if matches!(name, "text-surrogate-kitty" | "text-surrogate-modify") {
            let expected = &row[4];
            assert_eq!(&array(&actual)[..4], &array(expected)[..4], "{name}");
            for i in [4, 5] {
                assert!(actual[i].is_null(), "{name}");
                if let Some(units) = expected[i].as_array() {
                    assert_eq!(units.len(), 1, "{name}");
                    let code = units[0].as_u64().expect("recorded UTF-16 unit");
                    assert!((0xd800..=0xdfff).contains(&code), "{name}");
                } else {
                    assert_eq!(i, 4, "{name}");
                }
            }
            non_scalar_outputs.push(name.to_owned());
        } else {
            check(&mut diffs, name, &actual, &row[4]);
            count += 1;
        }
    }
    set_kitty_protocol_active(false);
    println!("key cases outside Rust's Unicode scalar range: {non_scalar_outputs:?}");
    assert_eq!(non_scalar_outputs.len(), 2);
    finish("key", count, diffs);
}

#[test]
fn recorded_key_helpers() {
    let mut count = 0;
    let mut diffs = Vec::new();
    for row in rows(include_str!("../cases/helpers.jsonl")) {
        let name = string(&row[0]);
        let method: Option<fn(&str) -> String> = match name {
            "ctrl" => Some(Key::ctrl),
            "shift" => Some(Key::shift),
            "alt" => Some(Key::alt),
            "super" => Some(Key::super_key),
            "ctrlShift" => Some(Key::ctrl_shift),
            "shiftCtrl" => Some(Key::shift_ctrl),
            "ctrlAlt" => Some(Key::ctrl_alt),
            "altCtrl" => Some(Key::alt_ctrl),
            "shiftAlt" => Some(Key::shift_alt),
            "altShift" => Some(Key::alt_shift),
            "ctrlSuper" => Some(Key::ctrl_super),
            "superCtrl" => Some(Key::super_ctrl),
            "shiftSuper" => Some(Key::shift_super),
            "superShift" => Some(Key::super_shift),
            "altSuper" => Some(Key::alt_super),
            "superAlt" => Some(Key::super_alt),
            "ctrlShiftAlt" => Some(Key::ctrl_shift_alt),
            "ctrlShiftSuper" => Some(Key::ctrl_shift_super),
            _ => None,
        };
        let actual = method.map_or_else(
            || {
                Key::NAMED
                    .iter()
                    .find(|(key, _)| key.replace('_', "").eq_ignore_ascii_case(name))
                    .expect("ported key name")
                    .1
                    .to_owned()
            },
            |method| method(string(&row[2])),
        );
        check(&mut diffs, name, &json!(actual), &row[1]);
        count += 1;
    }
    finish("helper", count, diffs);
}

fn decode_hex(input: &str) -> Vec<u8> {
    let (pairs, rest) = input.as_bytes().as_chunks::<2>();
    assert!(rest.is_empty());
    pairs
        .iter()
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).expect("JSON input bytes"), 16)
                .expect("hex input byte")
        })
        .collect()
}

fn input_event(event: InputEvent) -> Value {
    match event {
        InputEvent::Data(text) => json!(["data", utf16(&text)]),
        InputEvent::Paste(text) => json!(["paste", utf16(&text)]),
    }
}

#[test]
fn recorded_stdin_buffer() {
    let mut count = 0;
    let mut scalar_events = Vec::new();
    let mut diffs = Vec::new();
    for row in rows(include_str!("../cases/buffer.jsonl")) {
        let name = string(&row[0]);
        let default = StdinBufferOptions::default();
        let mut buffer = StdinBuffer::new(StdinBufferOptions {
            timeout_ms: row[1]["timeout"].as_u64().unwrap_or(default.timeout_ms),
            escape_timeout_ms: row[1]["escapeTimeout"]
                .as_u64()
                .unwrap_or(default.escape_timeout_ms),
        });
        let steps = array(&row[2]);
        let expected = array(&row[3]);
        assert_eq!(steps.len(), expected.len());
        let mut scalar_event = false;
        for (i, (step, expected)) in steps.iter().zip(expected).enumerate() {
            let revision = buffer.timeout_revision();
            let events = match string(&step[0]) {
                "process" => buffer.process(&decode_hex(string(&step[1]))),
                "end" => buffer.end_input(),
                "timeout" => buffer.flush_timeout(),
                "flush" => buffer.flush().into_iter().map(InputEvent::Data).collect(),
                "clear" => {
                    buffer.clear();
                    Vec::new()
                }
                "destroy" => {
                    buffer.destroy();
                    Vec::new()
                }
                method => panic!("unknown recorded operation {method}"),
            };
            let events: Vec<_> = events.into_iter().map(input_event).collect();
            let timeout = buffer.timeout_ms();
            let actual = json!([
                events,
                utf16(buffer.get_buffer()),
                timeout,
                timeout.is_some() && buffer.timeout_revision() != revision
            ]);
            if name.starts_with("unicodeScalar/")
                && let Some(high) = array(&expected[0])
                    .iter()
                    .position(|event| lone_surrogate(event, 0xd800..=0xdbff))
            {
                assert!(!scalar_event, "multiple scalar events in {name}");
                assert_scalar_event(&actual, expected, high);
                scalar_event = true;
            } else {
                check(&mut diffs, &format!("{name}/step-{i}"), &actual, expected);
            }
        }
        if scalar_event {
            scalar_events.push(name.to_owned());
        } else {
            count += 1;
        }
    }
    println!("buffer cases with scalar instead of surrogate events: {scalar_events:?}");
    assert_eq!(scalar_events.len(), 8);
    finish("buffer", count, diffs);
}

fn assert_scalar_event(actual: &Value, original: &Value, high: usize) {
    let observed = array(&actual[0]);
    let recorded = array(&original[0]);
    assert!(lone_surrogate(&recorded[high + 1], 0xdc00..=0xdfff));
    assert_eq!(observed.len() + 1, recorded.len());
    assert_eq!(&observed[..high], &recorded[..high]);
    assert_eq!(&observed[high + 1..], &recorded[high + 2..]);
    assert_eq!(observed[high][0], "data");
    assert!(
        array(&observed[high][1])
            .iter()
            .eq([&recorded[high][1][0], &recorded[high + 1][1][0]])
    );
    assert_eq!(&array(actual)[1..], &array(original)[1..]);
}

fn lone_surrogate(event: &Value, range: std::ops::RangeInclusive<u64>) -> bool {
    event[0] == "data"
        && array(&event[1]).len() == 1
        && event[1][0]
            .as_u64()
            .is_some_and(|code| range.contains(&code))
}

fn load_config(value: &Value) -> KeybindingsConfig {
    value
        .as_object()
        .expect("recorded config")
        .iter()
        .map(|(id, keys)| (id.clone(), load_keys(keys)))
        .collect()
}

fn load_keys(keys: &Value) -> KeybindingValue {
    match keys {
        Value::String(key) => KeybindingValue::One(key.clone()),
        _ => KeybindingValue::Many(array(keys).iter().map(|key| string(key).into()).collect()),
    }
}

fn keybinding_value(value: &KeybindingValue) -> Value {
    match value {
        KeybindingValue::One(key) => json!(key),
        KeybindingValue::Many(keys) => json!(keys),
    }
}

fn config_value(config: &KeybindingsConfig) -> Value {
    Value::Object(
        config
            .iter()
            .map(|(id, value)| (id.clone(), keybinding_value(value)))
            .collect(),
    )
}

fn binding_config(manager: &KeybindingsManager) -> Value {
    let conflicts: Vec<_> = manager
        .get_conflicts()
        .iter()
        .map(|conflict| json!({ "key": conflict.key, "keybindings": conflict.keybindings }))
        .collect();
    json!([
        config_value(manager.get_user_bindings()),
        config_value(&manager.get_resolved_bindings()),
        conflicts
    ])
}

#[test]
fn recorded_keybindings() {
    let recording: Vec<_> = rows(include_str!("../cases/bindings.jsonl")).collect();
    let mut manager = KeybindingsManager::default();
    let mut diffs = Vec::new();
    let mut group = "";
    let original_global = get_keybindings();
    for row in &recording {
        let name = string(&row[0]);
        let (prefix, _) = name.split_once('/').expect("grouped recording");
        if group != prefix && matches!(prefix, "default" | "override" | "reset") {
            let config = recording
                .iter()
                .find(|row| row[0] == format!("{prefix}/config"))
                .expect("recorded group config");
            manager.set_user_bindings(load_config(&config[2]));
        }
        group = prefix;
        let actual = match (prefix, row[1].as_str()) {
            ("global", _) => {
                if !row[2].is_null() {
                    let mut replacement = KeybindingsManager::default();
                    replacement.set_user_bindings(load_config(&row[2]));
                    let replacement = Arc::new(RwLock::new(replacement));
                    set_keybindings(Arc::clone(&replacement));
                    assert!(Arc::ptr_eq(&get_keybindings(), &replacement));
                }
                let result = config_value(
                    &get_keybindings()
                        .read()
                        .expect("global manager")
                        .get_resolved_bindings(),
                );
                set_keybindings(Arc::clone(&original_global));
                result
            }
            ("page", _) => {
                let args = array(&row[2]);
                let number = |i: usize| args[i].as_f64().expect("page number");
                json!(get_select_page_index(
                    &manager,
                    string(&args[0]).as_bytes(),
                    number(1),
                    number(2),
                    number(3)
                ))
            }
            ("custom", _) => {
                let mut definitions: KeybindingDefinitions = row[2]["definitions"]
                    .as_object()
                    .expect("recorded definitions")
                    .iter()
                    .map(|(id, def)| {
                        (
                            id.clone(),
                            KeybindingDefinition {
                                default_keys: load_keys(&def["defaultKeys"]),
                                description: def["description"].as_str().map(str::to_owned),
                            },
                        )
                    })
                    .collect();
                let mut user = load_config(&row[2]["user"]);
                definitions.swap_indices(0, 1);
                user.swap_indices(0, 1);
                binding_config(&KeybindingsManager::new(definitions, user))
            }
            (_, Some(id)) => {
                let definition = manager.get_definition(id).map(|definition| {
                    let mut object =
                        json!({ "defaultKeys": keybinding_value(&definition.default_keys) });
                    if let Some(description) = &definition.description {
                        object["description"] = json!(description);
                    }
                    object
                });
                let matches: Vec<_> = array(&row[4])
                    .iter()
                    .map(|data| {
                        manager.matches_with(string(data).as_bytes(), id, KeyContext::default())
                    })
                    .collect();
                json!([manager.get_keys(id), definition, matches])
            }
            (_, None) => binding_config(&manager),
        };
        check(&mut diffs, name, &actual, &row[3]);
    }
    finish("keybinding", recording.len(), diffs);
}

#[test]
fn recorded_editor_state() {
    let mut kill = KillRing::new();
    let mut undo = UndoStack::<Value>::new();
    let mut count = 0;
    let mut diffs = Vec::new();
    for row in rows(include_str!("../cases/editing.jsonl")) {
        let name = string(&row[0]);
        let args = array(&row[1]);
        let actual = if name.starts_with("kill/") {
            if args.is_empty() {
                kill.rotate();
            } else {
                kill.push(
                    string(&args[0]),
                    KillRingPushOptions {
                        prepend: args[1] == true,
                        accumulate: args[2] == true,
                    },
                );
            }
            json!([kill.peek(), kill.len()])
        } else {
            let popped = match string(&args[0]) {
                "push" => {
                    let mut live = args[1].clone();
                    undo.push(&live);
                    live["lines"][0] = json!("changed");
                    None
                }
                "pop" => undo.pop(),
                "clear" => {
                    undo.clear();
                    None
                }
                op => panic!("unknown recorded operation {op}"),
            };
            json!([popped, undo.len()])
        };
        check(&mut diffs, name, &actual, &row[2]);
        count += 1;
    }
    finish("editor state", count, diffs);
}
