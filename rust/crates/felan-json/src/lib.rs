//! JSON text that is byte-identical to JavaScript `JSON.stringify` output.
//!
//! The TypeScript original writes frames, transcripts, stored rows and model requests with
//! `JSON.stringify`, and reads them with `JSON.parse`. Compared output must go through this crate.
//!
//! Known difference: a number outside the `f64` range such as `1e400` is a parse error here.
//! JavaScript reads it as `Infinity` and writes it back as `null`.

use serde::Serialize;
use serde_json::{Map, Value};

/// Largest key JavaScript treats as an array index and orders numerically.
const MAX_ARRAY_INDEX: u64 = 4_294_967_294;

/// Parses JSON and orders object keys the way `JSON.parse` does: integer-like keys first in
/// ascending numeric order, then the remaining keys in source order.
pub fn parse(text: &str) -> serde_json::Result<Value> {
    let mut value: Value = serde_json::from_str(text)?;
    order_keys(&mut value);
    Ok(value)
}

/// Reorders object keys in place to JavaScript property order. Use it on values built in Rust
/// from maps whose insertion order may differ from the original.
pub fn order_keys(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(order_keys),
        Value::Object(map) => {
            map.values_mut().for_each(order_keys);
            if map.keys().any(|key| array_index(key).is_some()) {
                let mut indexed = Vec::new();
                let mut named = Vec::new();
                for (key, item) in std::mem::take(map) {
                    match array_index(&key) {
                        Some(index) => indexed.push((index, key, item)),
                        None => named.push((key, item)),
                    }
                }
                indexed.sort_by_key(|(index, _, _)| *index);
                let mut ordered = Map::with_capacity(indexed.len() + named.len());
                ordered.extend(indexed.into_iter().map(|(_, key, item)| (key, item)));
                ordered.extend(named);
                *map = ordered;
            }
        }
        _ => {}
    }
}

fn array_index(key: &str) -> Option<u64> {
    let canonical = key == "0" || (!key.starts_with('0') && !key.is_empty());
    if !canonical || key.len() > 10 || !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    key.parse::<u64>()
        .ok()
        .filter(|index| *index <= MAX_ARRAY_INDEX)
}

/// Equivalent of `JSON.stringify(value)`.
pub fn to_string(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, None, 0);
    out
}

/// Equivalent of `JSON.stringify(value, null, 2)`.
pub fn to_string_pretty(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, Some(2), 0);
    out
}

/// Serializes any `Serialize` type, with struct fields in declaration order.
pub fn serialize<T: Serialize>(value: &T) -> serde_json::Result<String> {
    Ok(to_string(&serde_json::to_value(value)?))
}

/// Equivalent of JavaScript `String(number)` for a finite number. Returns `"null"` otherwise,
/// which is what `JSON.stringify` writes for `NaN` and the infinities.
pub fn number_to_string(number: f64) -> String {
    if number.is_finite() {
        ryu_js::Buffer::new().format_finite(number).to_owned()
    } else {
        "null".to_owned()
    }
}

fn write_value(out: &mut String, value: &Value, indent: Option<usize>, depth: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        // JavaScript holds every number as a double, so integers beyond 2^53 round here too.
        Value::Number(number) => match number.as_f64() {
            Some(float) => out.push_str(&number_to_string(float)),
            None => out.push_str("null"),
        },
        Value::String(text) => write_string(out, text),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.push(',');
                }
                write_break(out, indent, depth + 1);
                write_value(out, item, indent, depth + 1);
            }
            write_break(out, indent, depth);
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (position, (key, item)) in map.iter().enumerate() {
                if position > 0 {
                    out.push(',');
                }
                write_break(out, indent, depth + 1);
                write_string(out, key);
                out.push(':');
                if indent.is_some() {
                    out.push(' ');
                }
                write_value(out, item, indent, depth + 1);
            }
            write_break(out, indent, depth);
            out.push('}');
        }
    }
}

fn write_break(out: &mut String, indent: Option<usize>, depth: usize) {
    if let Some(width) = indent {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', width * depth));
    }
}

/// Writes a JSON string literal with the escapes `JSON.stringify` uses.
pub fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
}
