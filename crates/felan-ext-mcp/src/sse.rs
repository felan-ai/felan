use crate::{
    http::MAX_FRAME,
    manager::{McpError, Result},
};
use reqwest::Response;

pub(super) struct Event {
    pub(super) kind: String,
    pub(super) id: Option<String>,
    pub(super) data: String,
}

impl Event {
    pub(super) fn is_message(&self) -> bool {
        self.kind.is_empty() || self.kind == "message"
    }
}

pub(super) struct Sse {
    response: Response,
    buffer: Vec<u8>,
    position: usize,
    first_line: bool,
    skip_lf: bool,
}

impl Sse {
    pub(super) fn new(response: Response) -> Self {
        Self {
            response,
            buffer: Vec::new(),
            position: 0,
            first_line: true,
            skip_lf: false,
        }
    }

    async fn line(&mut self) -> Result<Option<&[u8]>> {
        let mut scan = self.position;
        loop {
            if self.skip_lf && self.position < self.buffer.len() {
                self.skip_lf = false;
                if self.buffer[self.position] == b'\n' {
                    self.position += 1;
                    scan = self.position;
                }
            }
            if let Some(end) = self.buffer[scan..]
                .iter()
                .position(|byte| matches!(byte, b'\r' | b'\n'))
            {
                let end = scan + end;
                let mut line = &self.buffer[self.position..end];
                self.position = end + 1;
                self.skip_lf = self.buffer[end] == b'\r';
                if self.first_line {
                    self.first_line = false;
                    line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
                }
                return Ok(Some(line));
            }
            if self.position > 0 {
                self.buffer.drain(..self.position);
                self.position = 0;
            }
            scan = self.buffer.len();
            let Some(chunk) = self.response.chunk().await.map_err(McpError::network)? else {
                return Ok(None);
            };
            if self.buffer.len() + chunk.len() > MAX_FRAME {
                return Err("MCP SSE event is too large".to_owned().into());
            }
            self.buffer.extend_from_slice(&chunk);
        }
    }

    pub(super) async fn next(&mut self, mut retry: impl FnMut(u64)) -> Result<Option<Event>> {
        let mut kind = String::new();
        let mut id = None;
        let mut data = Vec::new();
        while let Some(line) = self.line().await? {
            if line.is_empty() {
                if !data.is_empty() {
                    data.pop();
                    return Ok(Some(Event {
                        kind,
                        id,
                        data: String::from_utf8_lossy(&data).into_owned(),
                    }));
                }
                kind.clear();
                id = None;
                continue;
            }
            let (field, value) =
                line.iter()
                    .position(|b| *b == b':')
                    .map_or((line, &[][..]), |sep| {
                        let value = &line[sep + 1..];
                        (&line[..sep], value.strip_prefix(b" ").unwrap_or(value))
                    });
            match field {
                b"event" => kind = String::from_utf8_lossy(value).into_owned(),
                b"id" => {
                    id = (!value.is_empty() && !value.contains(&0))
                        .then(|| String::from_utf8_lossy(value).into_owned());
                }
                b"data" => {
                    if data.len() + value.len() >= MAX_FRAME {
                        return Err("MCP SSE event is too large".to_owned().into());
                    }
                    data.extend_from_slice(value);
                    data.push(b'\n');
                }
                b"retry" if !value.is_empty() && value.iter().all(u8::is_ascii_digit) => {
                    let ms = std::str::from_utf8(value)
                        .ok()
                        .and_then(|v| v.parse::<i32>().ok());
                    // Node schedules out-of-range timer delays at 1 ms.
                    retry(ms.filter(|ms| *ms > 0).map_or(1, |ms| ms as u64));
                }
                _ => (),
            }
        }
        Ok(None)
    }
}
