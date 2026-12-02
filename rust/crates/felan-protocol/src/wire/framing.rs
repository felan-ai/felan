use super::*;
use serde::Deserialize;
pub fn encode_frame(v: &Value) -> Result<Vec<u8>> {
    assert_json(v, None)?;
    object_frame(v)?;
    let mut b = to_string(v).into_bytes();
    b.push(b'\n');
    Ok(b)
}
fn object_frame(v: &Value) -> Result<()> {
    if !v.is_object() {
        return Err(invalid("Frame must contain one JSON object"));
    }
    Ok(())
}
const BAD_FRAME: &str = "Invalid UTF-8 or JSON frame";
fn utf8(data: &[u8]) -> Result<&str> {
    std::str::from_utf8(data).map_err(|_| invalid(BAD_FRAME))
}

// JSON.parse accepts lone surrogates and infinite numbers. Preserve them until after
// parsing, since a duplicate property can replace either value before validation.
fn exceptional_json(text: &str) -> Result<Value> {
    let mut de = serde_json::Deserializer::from_str(text);
    serde::de::IgnoredAny::deserialize(&mut de)
        .and_then(|_| de.end())
        .map_err(|_| invalid(BAD_FRAME))?;
    let b = text.as_bytes();
    let mut i = 0;
    let mut clean = String::new();
    let mut depth = 0;
    while i < b.len() {
        let start = i;
        i += 1;
        match b[start] {
            b'"' => {
                while b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                let mut d = serde_json::Deserializer::from_str(&text[start..i]);
                let data = serde::Deserializer::deserialize_bytes(&mut d, StringBytes)
                    .map_err(|_| invalid(BAD_FRAME))?;
                if depth <= limits::DEPTH + 1 {
                    match std::str::from_utf8(&data) {
                        Ok(s) if s.starts_with('\0') => {
                            felan_json::write_string(&mut clean, &format!("\0{s}"))
                        }
                        Ok(s) => felan_json::write_string(&mut clean, s),
                        Err(_) => {
                            let mut marker = String::from("\0u");
                            for byte in data {
                                use std::fmt::Write;
                                write!(&mut marker, "{byte:02x}").unwrap();
                            }
                            felan_json::write_string(&mut clean, &marker)
                        }
                    }
                }
            }
            b'{' | b'[' => {
                if depth <= limits::DEPTH + 1 {
                    clean.push(b[start] as char)
                }
                depth += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                if depth <= limits::DEPTH + 1 {
                    clean.push(b[start] as char)
                }
            }
            b'0'..=b'9' | b'-' => {
                while i < b.len() && matches!(b[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                {
                    i += 1
                }
                if depth <= limits::DEPTH + 1 {
                    let token = &text[start..i];
                    if token.parse::<f64>().is_ok_and(|f| f.is_infinite()) {
                        felan_json::write_string(&mut clean, "\0n")
                    } else {
                        clean.push_str(token)
                    }
                }
            }
            _ => {
                if depth <= limits::DEPTH + 1 {
                    clean.push(b[start] as char)
                }
            }
        }
    }
    felan_json::parse(&clean).map_err(|_| invalid(BAD_FRAME))
}
struct StringBytes;
impl serde::de::Visitor<'_> for StringBytes {
    type Value = Vec<u8>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON string")
    }
    fn visit_bytes<E: serde::de::Error>(self, b: &[u8]) -> std::result::Result<Vec<u8>, E> {
        Ok(b.to_owned())
    }
}
fn restore(v: Value, depth: usize) -> Result<Value> {
    if depth > limits::DEPTH {
        return Err(invalid("JSON nesting limit exceeded"));
    }
    match v {
        Value::String(t) if t.starts_with("\0u") => Err(invalid("Invalid Unicode string")),
        Value::String(t) if t == "\0n" => Err(invalid("Expected finite, acyclic JSON data")),
        Value::String(t) if t.starts_with("\0\0") => Ok(json!(&t[1..])),
        Value::Object(o) => {
            let mut map = serde_json::Map::new();
            for (k, v) in o {
                if k == "__proto__" || k.starts_with("\0u") {
                    return Err(invalid("Unsafe JSON property"));
                }
                map.insert(
                    if k.starts_with("\0\0") {
                        k[1..].into()
                    } else {
                        k
                    },
                    restore(v, depth + 1)?,
                );
            }
            Ok(Value::Object(map))
        }
        Value::Array(a) => Ok(Value::Array(
            a.into_iter()
                .map(|v| restore(v, depth + 1))
                .collect::<Result<_>>()?,
        )),
        v => Ok(v),
    }
}
pub(super) fn command_json(text: &str, id: &Value) -> Result<Value> {
    let err = || invalid("Invalid stored command identity");
    let (v, exceptional) = match felan_json::parse(text) {
        Ok(v) => (v, false),
        Err(_) => (exceptional_json(text).map_err(|_| err())?, true),
    };
    let mut raw = match v {
        Value::Object(_) => v,
        Value::Array(a) => Value::Object(
            a.into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
        ),
        _ => return Err(err()),
    };
    raw["v"] = json!(1);
    raw["id"] = id.clone();
    if exceptional {
        restore(raw, 0)
    } else {
        Ok(raw)
    }
}
fn frame(t: &str) -> Result<Value> {
    let v = felan_json::parse(t).or_else(|_| restore(exceptional_json(t)?, 0))?;
    assert_json(&v, None)?;
    object_frame(&v)?;
    Ok(v)
}
#[derive(Default, Debug)]
pub struct JsonLineDecoder {
    buffer: Vec<u8>,
    failed: bool,
}
impl JsonLineDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Value>> {
        if self.failed {
            return Err(invalid("Decoder is closed after invalid input"));
        }
        let out = self.decode(chunk);
        if out.is_err() {
            self.failed = true;
            self.buffer.clear()
        }
        out
    }
    fn decode(&mut self, chunk: &[u8]) -> Result<Vec<Value>> {
        if self.buffer.is_empty() && chunk.last() == Some(&b'\n') {
            return utf8(chunk)?.split_terminator('\n').map(frame).collect();
        }
        let mut result = Vec::new();
        for piece in chunk.split_inclusive(|c| *c == b'\n') {
            if let Some(line) = piece.strip_suffix(b"\n") {
                if self.buffer.is_empty() {
                    result.push(frame(utf8(line)?)?)
                } else {
                    self.buffer.extend_from_slice(line);
                    result.push(frame(utf8(&self.buffer)?)?);
                    self.buffer.clear()
                }
            } else {
                self.buffer.extend_from_slice(piece)
            }
        }
        Ok(result)
    }
    pub fn finish(&mut self) -> Result<()> {
        if self.failed || !self.buffer.is_empty() {
            self.buffer.clear();
            self.failed = true;
            return Err(invalid("Incomplete or invalid JSON frame"));
        }
        Ok(())
    }
}
