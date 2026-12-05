use std::borrow::Cow;

use felan_tui_core::utils::{is_whitespace_char, strip_terminal_sequences};
use serde_json::Value;

pub(crate) fn whitespace(c: char) -> bool {
    is_whitespace_char(c.encode_utf8(&mut [0; 4]))
}
pub(crate) fn trim(text: &str) -> &str {
    text.trim_matches(whitespace)
}

pub(crate) fn first_string<'a>(value: &'a Value, keys: &[&str]) -> Option<Cow<'a, str>> {
    keys.iter().find_map(|key| match &value[*key] {
        Value::String(text) if !trim(text).is_empty() => Some(Cow::Borrowed(trim(text))),
        Value::Number(number) => number
            .as_f64()
            .map(|number| Cow::Owned(felan_json::number_to_string(number))),
        _ => None,
    })
}

pub(crate) fn truncate_utf16(value: &str, max_length: usize) -> Cow<'_, str> {
    if value.encode_utf16().count() <= max_length {
        return Cow::Borrowed(value);
    }
    let mut budget = max_length.saturating_sub(1);
    for (offset, c) in value.char_indices() {
        if c.len_utf16() > budget {
            let replacement = if budget > 0 { "\u{fffd}" } else { "" };
            return Cow::Owned(format!("{}{replacement}…", &value[..offset]));
        }
        budget -= c.len_utf16();
    }
    Cow::Borrowed(value)
}

pub(crate) fn one_line(input: &str) -> String {
    let input = strip_terminal_sequences(input);
    let mut result = String::with_capacity(input.len());
    let mut space = false;
    for c in input.chars() {
        if c.is_control() || whitespace(c) {
            space = !result.is_empty();
        } else {
            if space {
                result.push(' ');
                space = false;
            }
            result.push(c);
        }
    }
    result
}
