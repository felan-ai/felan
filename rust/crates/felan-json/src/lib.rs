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

/// The UTF-8 byte length of `JSON.stringify(value)`, without allocating the output.
pub fn encoded_len(value: &Value) -> usize {
    let mut out = ByteCount(0);
    write_value(&mut out, value, None, 0);
    out.0
}

/// The UTF-8 byte length of a string literal, including quotes and escapes.
pub fn encoded_string_len(text: &str) -> usize {
    let mut out = ByteCount(0);
    write_literal(&mut out, text);
    out.0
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
    formatted_number(&mut ryu_js::Buffer::new(), number).to_owned()
}

fn formatted_number(buffer: &mut ryu_js::Buffer, number: f64) -> &str {
    if number.is_finite() {
        buffer.format_finite(number)
    } else {
        "null"
    }
}

trait Output {
    fn ascii(&mut self, byte: u8);
    fn text(&mut self, text: &str);
}
impl Output for String {
    fn ascii(&mut self, byte: u8) {
        self.push(char::from(byte));
    }
    fn text(&mut self, text: &str) {
        self.push_str(text);
    }
}
struct ByteCount(usize);
impl Output for ByteCount {
    fn ascii(&mut self, _: u8) {
        self.0 += 1;
    }
    fn text(&mut self, text: &str) {
        self.0 += text.len();
    }
}

fn write_value(out: &mut impl Output, value: &Value, indent: Option<usize>, depth: usize) {
    match value {
        Value::Null => out.text("null"),
        Value::Bool(true) => out.text("true"),
        Value::Bool(false) => out.text("false"),
        // JavaScript holds every number as a double, so integers beyond 2^53 round here too.
        Value::Number(number) => match number.as_f64() {
            Some(float) => out.text(formatted_number(&mut ryu_js::Buffer::new(), float)),
            None => out.text("null"),
        },
        Value::String(text) => write_literal(out, text),
        Value::Array(items) => {
            if items.is_empty() {
                out.text("[]");
                return;
            }
            out.ascii(b'[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.ascii(b',');
                }
                write_break(out, indent, depth + 1);
                write_value(out, item, indent, depth + 1);
            }
            write_break(out, indent, depth);
            out.ascii(b']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.text("{}");
                return;
            }
            out.ascii(b'{');
            for (position, (key, item)) in map.iter().enumerate() {
                if position > 0 {
                    out.ascii(b',');
                }
                write_break(out, indent, depth + 1);
                write_literal(out, key);
                out.ascii(b':');
                if indent.is_some() {
                    out.ascii(b' ');
                }
                write_value(out, item, indent, depth + 1);
            }
            write_break(out, indent, depth);
            out.ascii(b'}');
        }
    }
}

fn write_break(out: &mut impl Output, indent: Option<usize>, depth: usize) {
    if let Some(width) = indent {
        out.ascii(b'\n');
        for _ in 0..width * depth {
            out.ascii(b' ');
        }
    }
}

/// Writes a JSON string literal with the escapes `JSON.stringify` uses.
pub fn write_string(out: &mut String, text: &str) {
    write_literal(out, text);
}

fn write_literal(out: &mut impl Output, text: &str) {
    const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
    const ONES: u64 = u64::from_ne_bytes([1; 8]);
    const CONTROLS: u64 = u64::from_ne_bytes([0x20; 8]);
    const QUOTES: u64 = u64::from_ne_bytes([b'"'; 8]);
    const SLASHES: u64 = u64::from_ne_bytes([b'\\'; 8]);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let contains_zero = |word: u64| word.wrapping_sub(ONES) & !word & HIGH != 0;

    out.ascii(b'"');
    let mut start = 0;
    let mut scan = |offset, bytes: &[u8]| {
        for (index, &byte) in bytes.iter().enumerate() {
            let escape = match byte {
                b'"' => "\\\"",
                b'\\' => "\\\\",
                8 => "\\b",
                12 => "\\f",
                b'\n' => "\\n",
                b'\r' => "\\r",
                b'\t' => "\\t",
                0..=0x1f => "\\u00",
                _ => continue,
            };
            let at = offset + index;
            out.text(&text[start..at]);
            out.text(escape);
            if escape.len() == 4 {
                out.ascii(HEX[usize::from(byte >> 4)]);
                out.ascii(HEX[usize::from(byte & 0x0f)]);
            }
            start = at + 1;
        }
    };
    let (words, tail) = text.as_bytes().as_chunks::<8>();
    for (index, bytes) in words.iter().enumerate() {
        let word = u64::from_ne_bytes(*bytes);
        // Only ASCII can need escaping, so a match never splits a UTF-8 character.
        if word.wrapping_sub(CONTROLS) & !word & HIGH != 0
            || contains_zero(word ^ QUOTES)
            || contains_zero(word ^ SLASHES)
        {
            scan(index * 8, bytes);
        }
    }
    scan(words.len() * 8, tail);
    out.text(&text[start..]);
    out.ascii(b'"');
}
