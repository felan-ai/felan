use crate::{response::Reply, trim};
use felan_models::{Model, StreamOptions, arguments::format_syntax_error};
use futures::StreamExt;

pub(crate) async fn consume(
    response: reqwest::Response,
    model: &Model,
    options: &StreamOptions,
    reply: &mut Reply<'_>,
) -> Result<(), String> {
    let mut bytes = response.bytes_stream();
    let mut decoder = Decoder::default();
    loop {
        let next = tokio::select! {
            biased;
            _ = options.signal.cancelled() => return Err("This operation was aborted".into()),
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
            if data == "[DONE]" {
                return Ok(());
            }
            if data.is_empty() {
                continue;
            }
            let chunk = felan_json::parse(data).map_err(|e| syntax_error(data, &e))?;
            if !chunk["choices"].is_array() {
                return Err("Invalid Mistral streaming event".into());
            }
            if let Some(hook) = &options.on_provider_stream_event {
                hook(chunk.clone(), model.clone()).await?;
            }
            reply.chunk(&chunk)?;
        }
        if eof {
            return Ok(());
        }
    }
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

pub(crate) fn syntax_error(text: &str, error: &serde_json::Error) -> String {
    let message = error.to_string();
    let line = error.line();
    let prefix = text
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum::<usize>();
    let rest = &text[prefix..];
    let bytes = if error.is_eof() {
        rest.len()
    } else {
        rest.floor_char_boundary(error.column().saturating_sub(1).min(rest.len()))
    };
    let pos = text[..prefix + bytes].encode_utf16().count();
    let column = rest[..bytes].encode_utf16().count() + 1;
    let reason = if message.starts_with("trailing characters") {
        "Unexpected non-whitespace character after JSON"
    } else if error.is_eof() && message.contains("parsing a string") {
        "Unterminated string in JSON"
    } else if error.is_eof() && trim(text).ends_with('{') {
        "Expected property name or '}' in JSON"
    } else if error.is_eof() {
        return "Unexpected end of JSON input".into();
    } else if message.starts_with("expected value")
        || message.starts_with("expected ident")
        || message.starts_with("trailing comma")
    {
        if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
            return format!("\"{text}\" is not valid JSON");
        }
        let token = rest[bytes..].chars().next().unwrap_or_default();
        let units: Vec<_> = text.encode_utf16().collect();
        let (start, end) = if units.len() <= 20 {
            (0, units.len())
        } else {
            (pos.saturating_sub(10), units.len().min(pos + 10))
        };
        let snippet = String::from_utf16_lossy(&units[start..end]);
        return format!(
            "Unexpected token '{token}', {}\"{snippet}\"{} is not valid JSON",
            if start == 0 { "" } else { "..." },
            if end == units.len() { "" } else { "..." }
        );
    } else {
        return format_syntax_error(text, error);
    };
    format!("{reason} at position {pos} (line {line} column {column})")
}

#[cfg(test)]
mod tests {
    use super::Decoder;

    #[test]
    fn handles_every_byte_boundary() {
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
