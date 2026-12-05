use felan_tui_input::{
    Key, KeybindingDefinition, KeybindingValue, KeybindingsConfig, KeybindingsManager,
    TUI_KEYBINDINGS,
};
use serde_json::Value;

pub fn parse_client_keybindings(value: &Value) -> Result<KeybindingsConfig, String> {
    const SCHEMA: &str = "Schema validation failed";
    fn valid_key(value: &Value) -> bool {
        value.as_str().is_some_and(|key| {
            !key.is_empty()
                && key.encode_utf16().count() <= 128
                && !key.bytes().any(|byte| matches!(byte, 0..=31 | 127))
        })
    }
    let bindings = value.as_object().ok_or(SCHEMA)?;
    if bindings.len() > 256
        || bindings.iter().any(|(action, binding)| {
            action.len() > 128
                || !action
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphabetic)
                || !action
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
                || !(valid_key(binding)
                    || binding.as_array().is_some_and(|keys| {
                        keys.len() <= 16
                            && keys
                                .iter()
                                .enumerate()
                                .all(|(at, key)| valid_key(key) && !keys[..at].contains(key))
                    }))
        })
    {
        return Err(SCHEMA.into());
    }
    if felan_json::to_string(value).len() > 64 * 1024 {
        return Err("Encoded field limit exceeded".into());
    }
    let config: KeybindingsConfig = bindings
        .iter()
        .map(|(action, binding)| {
            let binding = if let Some(key) = binding.as_str() {
                KeybindingValue::from(key)
            } else {
                KeybindingValue::Many(
                    binding
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                )
            };
            (action.clone(), binding)
        })
        .collect();
    if config
        .values()
        .flat_map(KeybindingValue::as_slice)
        .any(|key| key.len() > 128)
    {
        return Err("UTF-8 field limit exceeded".into());
    }
    for (action, binding) in &config {
        for key in binding.as_slice() {
            if !valid_binding(key) {
                return Err(format!("Invalid keybinding for {action}: {key}"));
            }
        }
    }
    Ok(config)
}

fn valid_binding(mut key: &str) -> bool {
    let modifiers = ["ctrl+", "shift+", "alt+", "super+"];
    let mut seen = 0;
    while let Some((index, prefix)) = modifiers
        .iter()
        .enumerate()
        .find(|(_, prefix)| key.starts_with(**prefix))
    {
        let bit = 1 << index;
        if seen & bit != 0 {
            return false;
        }
        seen |= bit;
        key = &key[prefix.len()..];
    }
    matches!(key.as_bytes(), [b'a'..=b'z' | b'0'..=b'9'])
        || Key::NAMED
            .iter()
            .any(|(_, name)| key.eq_ignore_ascii_case(name))
}

pub fn create_client_keybindings(bindings: KeybindingsConfig) -> KeybindingsManager {
    let mut definitions = TUI_KEYBINDINGS.clone();
    definitions.extend(CLIENT_BINDINGS.iter().map(|&(id, keys, _)| {
        let default_keys = if let [key] = keys {
            KeybindingValue::from(*key)
        } else {
            KeybindingValue::Many(keys.iter().map(|key| (*key).into()).collect())
        };
        (
            id.to_owned(),
            KeybindingDefinition {
                default_keys,
                description: None,
            },
        )
    }));
    KeybindingsManager::new(definitions, bindings)
}

pub fn client_keybinding_label(action: &str) -> Option<&'static str> {
    CLIENT_BINDINGS
        .iter()
        .find(|row| row.0 == action)
        .map(|row| row.2)
}

pub const CLIENT_BINDINGS: &[(&str, &[&str], &str)] = &[
    (
        "app.interrupt",
        &["escape"],
        "Interrupt the current operation",
    ),
    (
        "app.clear",
        &["ctrl+c"],
        "Clear input (press twice to exit)",
    ),
    ("app.exit", &["ctrl+d"], "Exit with an empty editor"),
    (
        "app.tools.expand",
        &["ctrl+o"],
        "Expand or collapse tool output",
    ),
    ("app.tools.inspect", &["alt+t"], "Open tool activity"),
    (
        "app.history.search",
        &["ctrl+r", "super+r"],
        "Search prompt history",
    ),
    ("app.agents.open", &["alt+a"], "Open the subagent navigator"),
    ("app.thinking.toggle", &["ctrl+t"], "Show or hide thinking"),
    ("app.models.save", &["ctrl+s"], "Set the default model"),
    (
        "app.thinking.save",
        &["ctrl+s"],
        "Set the default thinking level",
    ),
    ("app.thinking.cycle", &["shift+tab"], "Cycle thinking level"),
    ("app.model.select", &["ctrl+l"], "Select a model"),
    (
        "app.model.cycleForward",
        &["ctrl+p"],
        "Cycle to the next model",
    ),
    (
        "app.model.cycleBackward",
        &["shift+ctrl+p"],
        "Cycle to the previous model",
    ),
    (
        "app.message.followUp",
        &["alt+enter", "ctrl+q"],
        "Queue a follow-up message",
    ),
    (
        "app.message.dequeue",
        &["alt+up"],
        "Restore queued messages to the editor",
    ),
    (
        "app.session.toggleNamedFilter",
        &["ctrl+n"],
        "Show named sessions only",
    ),
    ("app.session.togglePath", &["ctrl+p"], "Show session paths"),
    (
        "app.session.toggleSort",
        &["ctrl+s"],
        "Change session sort order",
    ),
    (
        "app.session.rename",
        &["ctrl+r"],
        "Rename the selected session",
    ),
    (
        "app.session.delete",
        &["ctrl+d"],
        "Delete the selected closed session",
    ),
    (
        "app.session.deleteNoninvasive",
        &["ctrl+backspace"],
        "Delete the selected closed session",
    ),
    ("app.message.copy", &["ctrl+x"], "Copy message text"),
    (
        "app.tree.foldOrUp",
        &["alt+left", "ctrl+left"],
        "Fold branch or move to parent",
    ),
    (
        "app.tree.unfoldOrDown",
        &["alt+right", "ctrl+right"],
        "Unfold branch or move to child",
    ),
    ("app.tree.editLabel", &["shift+l"], "Edit tree entry label"),
    (
        "app.tree.toggleLabelTimestamp",
        &["shift+t"],
        "Toggle tree label timestamps",
    ),
    (
        "app.tree.filter.default",
        &["ctrl+d"],
        "Show default tree entries",
    ),
    ("app.tree.filter.noTools", &["ctrl+t"], "Hide tool entries"),
    (
        "app.tree.filter.userOnly",
        &["ctrl+u"],
        "Show user messages only",
    ),
    (
        "app.tree.filter.labeledOnly",
        &["ctrl+l"],
        "Show labeled entries only",
    ),
    ("app.tree.filter.all", &["ctrl+a"], "Show all tree entries"),
    (
        "app.tree.filter.cycleForward",
        &["ctrl+o"],
        "Cycle to the next tree filter",
    ),
    (
        "app.tree.filter.cycleBackward",
        &["shift+ctrl+o"],
        "Cycle to the previous tree filter",
    ),
    ("app.session.new", &[], "Start a new session"),
    ("app.session.tree", &[], "Navigate the session tree"),
    ("app.session.fork", &[], "Fork the session"),
    ("app.session.resume", &[], "Resume a session"),
];
