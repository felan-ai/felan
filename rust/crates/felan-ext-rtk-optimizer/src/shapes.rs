use serde_json::{Map, Value};

pub(crate) fn js_space(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn is_command_tool(name: &str) -> bool {
    matches!(name, "bash" | "exec_command")
}

pub(crate) fn is_streaming_tool(name: &str) -> bool {
    is_command_tool(name) || name == "write_stdin"
}

pub(crate) fn is_compaction_tool(name: &str) -> bool {
    is_streaming_tool(name) || matches!(name, "read" | "grep")
}

pub(crate) fn is_interactive_or_background(name: &str, input: &Map<String, Value>) -> bool {
    name == "bash"
        && (input.get("background").and_then(Value::as_bool) == Some(true)
            || input.get("tty").and_then(Value::as_bool) == Some(true))
}

pub(crate) fn command_key(name: &str) -> Option<&'static str> {
    match name {
        "bash" => Some("command"),
        "exec_command" => Some("cmd"),
        _ => None,
    }
}

pub(crate) fn read_command<'a>(name: &str, input: &'a Map<String, Value>) -> Option<&'a str> {
    input
        .get(command_key(name)?)?
        .as_str()
        .filter(|s| !s.trim_matches(js_space).is_empty())
}

pub(crate) fn integer(value: &Value) -> Option<i64> {
    let x = value.as_f64()?;
    (x.fract() == 0. && x.abs() <= 9_007_199_254_740_991.).then_some(x as i64)
}
