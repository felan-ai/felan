use crate::{http::ABORTED, response::Reply};
use felan_models::{
    AssistantMessage, AssistantMessageSnapshot, EventSender, Model, StreamOptions,
    arguments::format_syntax_error,
};
use futures::StreamExt;
use serde_json::Value;

pub(crate) async fn consume(
    response: reqwest::Response,
    model: &Model,
    options: &StreamOptions,
    sender: &EventSender,
    partial: AssistantMessageSnapshot,
) -> Result<AssistantMessage, String> {
    let mut bytes = response.bytes_stream();
    let mut decoder = Decoder::default();
    let mut reply = Reply::new(partial);
    loop {
        let next = tokio::select! {
            biased;
            _ = options.signal.cancelled() => return Err(ABORTED.into()),
            value = bytes.next() => value,
        };
        let eof = next.is_none();
        let frames = match next {
            Some(Ok(chunk)) => decoder.push(&chunk),
            Some(Err(_)) => return Err("terminated".into()),
            None => decoder.end(),
        };
        for data in frames {
            let data = trim(&data);
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let wire = felan_json::parse(data).map_err(|error| syntax_error(data, &error))?;
            if !truthy(&wire) {
                continue;
            }
            if let Some(hook) = &options.on_provider_stream_event {
                hook(wire.clone(), model.clone()).await?;
            }
            if reply.apply(wire, sender)? {
                return Ok(reply.output.convert_text());
            }
        }
        if eof {
            return Err(format!(
                "{} stream ended without a terminal event",
                model.provider
            ));
        }
    }
}

fn trim(text: &str) -> &str {
    text.trim_matches(|c| matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'))
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(value) => !value.is_empty(),
        Value::Number(value) => value.as_f64().is_some_and(|n| n != 0.),
        _ => true,
    }
}

fn syntax_error(data: &str, error: &serde_json::Error) -> String {
    let message = error.to_string();
    let line = error.line();
    let prefix = data
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum::<usize>();
    let remainder = &data[prefix..];
    let offset = if error.is_eof() {
        remainder.len()
    } else {
        remainder.floor_char_boundary(error.column().saturating_sub(1).min(remainder.len()))
    };
    let position = data[..prefix + offset].encode_utf16().count();
    let column = remainder[..offset].encode_utf16().count() + 1;
    let token = remainder[offset..].chars().next().unwrap_or_default();
    let label = if message.starts_with("trailing characters") {
        "Unexpected non-whitespace character after JSON"
    } else if error.is_eof() && message.contains("parsing a string") {
        "Unterminated string in JSON"
    } else if error.is_eof() && data.ends_with('{') {
        "Expected property name or '}' in JSON"
    } else if message.starts_with("trailing comma") && token == '}' {
        "Expected double-quoted property name in JSON"
    } else if message.starts_with("invalid escape") {
        "Bad escaped character in JSON"
    } else if message.starts_with("control character") {
        "Bad control character in string literal in JSON"
    } else if message.starts_with("expected value")
        || message.starts_with("expected ident")
        || message.starts_with("trailing comma")
    {
        if matches!(data, "undefined" | "NaN" | "Infinity" | "[object Object]") {
            return format!("\"{data}\" is not valid JSON");
        }
        let units: Vec<_> = data.encode_utf16().collect();
        let (start, end) = if units.len() <= 20 {
            (0, units.len())
        } else {
            (position.saturating_sub(10), units.len().min(position + 10))
        };
        let before = if start == 0 { "" } else { "..." };
        let after = if end == units.len() { "" } else { "..." };
        let snippet = String::from_utf16_lossy(&units[start..end]);
        return format!(
            "Unexpected token '{token}', {before}\"{snippet}\"{after} is not valid JSON"
        );
    } else {
        return format_syntax_error(data, error);
    };
    format!("{label} at position {position} (line {line} column {column})")
}

#[derive(Default)]
struct Decoder {
    line: Vec<u8>,
    data: String,
    data_lines: usize,
    after_cr: bool,
    started: bool,
}

impl Decoder {
    fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut frames = Vec::new();
        let mut start = 0;
        for (i, &byte) in bytes.iter().enumerate() {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                start = i + 1;
                continue;
            }
            if matches!(byte, b'\r' | b'\n') {
                self.line.extend_from_slice(&bytes[start..i]);
                self.end_line(&mut frames);
                self.after_cr = byte == b'\r';
                start = i + 1;
            }
        }
        self.line.extend_from_slice(&bytes[start..]);
        frames
    }

    fn end_line(&mut self, frames: &mut Vec<String>) {
        let line = String::from_utf8_lossy(&self.line);
        let mut line = line.as_ref();
        if !std::mem::replace(&mut self.started, true) {
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
        }
        if line.is_empty() {
            self.flush(frames);
        } else {
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            if field == "data" {
                if self.data_lines != 0 {
                    self.data.push('\n');
                }
                self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
                self.data_lines += 1;
            }
        }
        self.line.clear();
    }

    fn flush(&mut self, frames: &mut Vec<String>) {
        if std::mem::take(&mut self.data_lines) != 0 {
            frames.push(std::mem::take(&mut self.data));
        }
    }

    fn end(&mut self) -> Vec<String> {
        let mut frames = Vec::new();
        self.end_line(&mut frames);
        self.flush(&mut frames);
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::Decoder;

    #[test]
    fn chunk_boundaries_preserve_sse_frames() {
        let data = "\u{feff}: comment\r\ndata: {\rdata: \"x\":\"😀\"}\r\n\rdata: [DONE]";
        let mut unsplit = Decoder::default();
        let mut expected = unsplit.push(data.as_bytes());
        expected.extend(unsplit.end());
        for split in 0..data.len() {
            let mut sse = Decoder::default();
            let mut output = sse.push(&data.as_bytes()[..split]);
            output.extend(sse.push(&data.as_bytes()[split..]));
            output.extend(sse.end());
            assert_eq!(output, expected, "split at byte {split}");
        }
    }
}
