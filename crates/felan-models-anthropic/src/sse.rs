use crate::response::Response;
use felan_models::{Model, StreamOptions};
use futures::StreamExt;
use serde_json::Value;

#[derive(Default)]
struct Decoder {
    line: Vec<u8>,
    lines: Vec<String>,
    after_cr: bool,
    started: bool,
}
impl Decoder {
    fn push(&mut self, bytes: &[u8]) -> Vec<Vec<String>> {
        let mut frames = Vec::new();
        let mut from = 0;
        for (i, &b) in bytes.iter().enumerate() {
            if std::mem::take(&mut self.after_cr) && b == b'\n' {
                from = i + 1;
                continue;
            }
            if matches!(b, b'\r' | b'\n') {
                self.line.extend_from_slice(&bytes[from..i]);
                self.end_line(&mut frames);
                self.after_cr = b == b'\r';
                from = i + 1;
            }
        }
        self.line.extend_from_slice(&bytes[from..]);
        frames
    }
    fn end_line(&mut self, frames: &mut Vec<Vec<String>>) {
        let mut line = String::from_utf8_lossy(&self.line);
        if !self.started {
            self.started = true;
            if let Some(s) = line.strip_prefix('\u{feff}') {
                line = s.to_owned().into();
            }
        }
        if line.is_empty() {
            if !self.lines.is_empty() {
                frames.push(std::mem::take(&mut self.lines));
            }
        } else {
            self.lines.push(line.into_owned());
        }
        self.line.clear();
    }
    fn end(&mut self) -> Vec<Vec<String>> {
        let mut frames = Vec::new();
        self.end_line(&mut frames);
        if !self.lines.is_empty() {
            frames.push(std::mem::take(&mut self.lines));
        }
        frames
    }
}
fn parse(lines: &[String]) -> Result<Option<Value>, String> {
    let mut event = "";
    let mut data = vec![];
    for line in lines {
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match key {
            "event" => event = value,
            "data" => data.push(value),
            _ => {}
        }
    }
    match event {
        "error" => return Err(data.join("\n")),
        "message_start"
        | "message_delta"
        | "message_stop"
        | "content_block_start"
        | "content_block_delta"
        | "content_block_stop" => {}
        _ => return Ok(None),
    }
    let data = data.join("\n");
    let parsed = felan_json::parse(&data).or_else(|_| {
        let fixed = crate::arguments::repair(&data, false);
        felan_json::parse(&fixed).map_err(|e| crate::arguments::format_syntax_error(&fixed, &e))
    });
    parsed.map(Some).map_err(|e| {
        format!(
            "Could not parse Anthropic SSE event {event}: {e}; data={data}; raw={}",
            lines.join("\\n")
        )
    })
}
pub(crate) async fn consume(
    http: reqwest::Response,
    m: &Model,
    o: &StreamOptions,
    out: &mut Response<'_>,
) -> Result<(), String> {
    if matches!(http.status().as_u16(), 204 | 205) {
        return Err("Attempted to iterate over an Anthropic response with no body".into());
    }
    let mut bytes = http.bytes_stream();
    let mut decoder = Decoder::default();
    let (mut started, mut stopped) = (false, false);
    loop {
        let next = tokio::select! { biased; _ = o.signal.cancelled() => return Err("Request was aborted".into()), value = bytes.next() => value };
        let end = next.is_none();
        let frames = match next {
            Some(Ok(chunk)) => decoder.push(&chunk),
            Some(Err(e)) => return Err(e.to_string()),
            None => decoder.end(),
        };
        for lines in frames {
            let Some(chunk) = parse(&lines)? else {
                continue;
            };
            if let Some(hook) = &o.on_provider_stream_event {
                hook(chunk.clone(), m.clone()).await?;
            }
            started |= chunk["type"] == "message_start";
            stopped |= chunk["type"] == "message_stop";
            out.event(&chunk)?;
        }
        if end {
            break;
        }
    }
    if started && !stopped {
        return Err("Anthropic stream ended before message_stop".into());
    }
    Ok(())
}
