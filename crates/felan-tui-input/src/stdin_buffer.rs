use std::mem;

use crate::keys::unmodified_kitty_printable;

pub const DEFAULT_SEQUENCE_TIMEOUT_MS: u64 = 50;
pub const DEFAULT_ESCAPE_TIMEOUT_MS: u64 = 10;
pub const BRACKETED_PASTE_START: &str = "\x1b[200~";
pub const BRACKETED_PASTE_END: &str = "\x1b[201~";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StdinBufferOptions {
    pub timeout_ms: u64,
    pub escape_timeout_ms: u64,
}

impl Default for StdinBufferOptions {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_SEQUENCE_TIMEOUT_MS,
            escape_timeout_ms: DEFAULT_ESCAPE_TIMEOUT_MS,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum InputEvent {
    Data(String),
    Paste(String),
}

#[derive(Debug, Default)]
pub struct StdinBuffer {
    options: StdinBufferOptions,
    pending: String,
    paste: Option<String>,
    utf8_tail: Vec<u8>,
    escape_cursor: usize,
    kitty_printable: Option<f64>,
    timeout_revision: u64,
}

impl StdinBuffer {
    pub fn new(options: StdinBufferOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    pub fn process(&mut self, bytes: &[u8]) -> Vec<InputEvent> {
        let text = self.paste.as_mut().unwrap_or(&mut self.pending);
        let previous_len = text.len();
        append_utf8(text, &mut self.utf8_tail, bytes);
        if text.len() == previous_len && !bytes.is_empty() {
            return Vec::new();
        }
        self.bump_timeout_revision();
        if bytes.is_empty() && self.pending.is_empty() {
            let mut events = Vec::new();
            emit_data(String::new(), &mut self.kitty_printable, &mut events);
            return events;
        }
        self.split(previous_len)
    }

    pub fn end_input(&mut self) -> Vec<InputEvent> {
        if self.utf8_tail.is_empty() {
            return Vec::new();
        }
        let text = self.paste.as_mut().unwrap_or(&mut self.pending);
        let previous_len = text.len();
        append_lossy(text, &self.utf8_tail);
        self.utf8_tail.clear();
        self.bump_timeout_revision();
        self.split(previous_len)
    }

    pub fn timeout_revision(&self) -> u64 {
        self.timeout_revision
    }

    fn bump_timeout_revision(&mut self) {
        self.timeout_revision = self.timeout_revision.wrapping_add(1);
    }

    pub fn timeout_ms(&self) -> Option<u64> {
        if self.pending.is_empty() || terminal_reply(self.pending.as_bytes()) {
            None
        } else if self.pending == "\x1b" {
            Some(self.options.escape_timeout_ms)
        } else {
            Some(self.options.timeout_ms)
        }
    }

    pub fn flush_timeout(&mut self) -> Vec<InputEvent> {
        if self.timeout_ms().is_none() {
            return Vec::new();
        }
        let Some(mut pending) = self.flush() else {
            return Vec::new();
        };
        let mut events = Vec::new();
        if pending.len() > 2 && is_control_string(pending.as_bytes()) {
            let rest = pending.split_off(2);
            emit_data(pending, &mut self.kitty_printable, &mut events);
            self.pending = rest;
            events.extend(self.split(0));
        } else {
            emit_data(pending, &mut self.kitty_printable, &mut events);
        }
        events
    }

    pub fn flush(&mut self) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        self.kitty_printable = None;
        self.escape_cursor = 0;
        self.bump_timeout_revision();
        Some(mem::take(&mut self.pending))
    }

    pub fn get_buffer(&self) -> &str {
        &self.pending
    }

    pub fn clear(&mut self) {
        self.pending.clear();
        self.paste = None;
        self.utf8_tail.clear();
        self.escape_cursor = 0;
        self.kitty_printable = None;
        self.bump_timeout_revision();
    }

    pub fn destroy(&mut self) {
        self.clear();
    }

    fn split(&mut self, mut previous_len: usize) -> Vec<InputEvent> {
        let mut events = Vec::new();
        if let Some(paste) = self.paste.as_mut() {
            let Some(end) = find_marker(paste, 0, previous_len, BRACKETED_PASTE_END) else {
                return events;
            };
            self.pending = paste.split_off(end + BRACKETED_PASTE_END.len());
            paste.truncate(end);
            events.push(InputEvent::Paste(mem::take(paste)));
            self.paste = None;
            self.kitty_printable = None;
            previous_len = 0;
        }
        let mut pos = 0;
        while let Some(start) = find_marker(&self.pending, pos, previous_len, BRACKETED_PASTE_START)
        {
            extract(
                &self.pending[pos..start],
                &mut self.escape_cursor,
                &mut self.kitty_printable,
                &mut events,
            );
            self.escape_cursor = 0;
            self.kitty_printable = None;
            let content = start + BRACKETED_PASTE_START.len();
            let Some(end) = find_marker(&self.pending, content, 0, BRACKETED_PASTE_END) else {
                self.pending.drain(..content);
                self.paste = Some(mem::take(&mut self.pending));
                return events;
            };
            events.push(InputEvent::Paste(self.pending[content..end].to_owned()));
            pos = end + BRACKETED_PASTE_END.len();
        }
        pos += extract(
            &self.pending[pos..],
            &mut self.escape_cursor,
            &mut self.kitty_printable,
            &mut events,
        );
        self.pending.drain(..pos);
        events
    }
}

fn find_marker(text: &str, pos: usize, previous_len: usize, marker: &str) -> Option<usize> {
    let start = text.ceil_char_boundary(pos.max(previous_len.saturating_sub(marker.len() - 1)));
    text[start..].find(marker).map(|offset| start + offset)
}

fn append_utf8(text: &mut String, tail: &mut Vec<u8>, mut bytes: &[u8]) {
    if let Some(&first) = tail.first() {
        let width = utf8_width(first);
        let continuation = bytes
            .iter()
            .take(width - tail.len())
            .take_while(|byte| is_continuation(**byte))
            .count();
        tail.extend_from_slice(&bytes[..continuation]);
        bytes = &bytes[continuation..];
        if bytes.is_empty() && tail.len() < width {
            return;
        }
        append_lossy(text, tail);
        tail.clear();
    }
    // Node's StringDecoder waits for the full byte width, even for an overlong sequence.
    let tail_len = bytes
        .iter()
        .rev()
        .take(3)
        .position(|byte| !is_continuation(*byte))
        .and_then(|offset| {
            let len = offset + 1;
            (utf8_width(bytes[bytes.len() - len]) > len).then_some(len)
        })
        .unwrap_or(0);
    let (prefix, rest) = bytes.split_at(bytes.len() - tail_len);
    append_lossy(text, prefix);
    tail.extend_from_slice(rest);
}

fn is_continuation(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

fn utf8_width(byte: u8) -> usize {
    match byte {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

fn append_lossy(text: &mut String, bytes: &[u8]) {
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            text.push('\u{fffd}');
        }
    }
}

fn emit_data(data: String, printable: &mut Option<f64>, events: &mut Vec<InputEvent>) {
    if let Some(cp) = *printable
        && let mut chars = data.chars()
        && chars
            .next()
            .is_some_and(|ch| ch.len_utf16() == 1 && f64::from(u32::from(ch)) == cp)
        && chars.next().is_none()
    {
        *printable = None;
        return;
    }
    *printable = unmodified_kitty_printable(data.as_bytes());
    events.push(InputEvent::Data(data));
}

fn extract(
    text: &str,
    cursor: &mut usize,
    printable: &mut Option<f64>,
    events: &mut Vec<InputEvent>,
) -> usize {
    let mut pos = 0;
    while pos < text.len() {
        let input = &text[pos..];
        let scan = if input.starts_with('\x1b') {
            escape_sequence(input, *cursor)
        } else {
            Scan::Data(input.ceil_char_boundary(1))
        };
        match scan {
            Scan::Data(size) => {
                emit_data(input[..size].to_owned(), printable, events);
                pos += size;
            }
            Scan::Skip(size) => pos += size,
            Scan::Partial(next) => {
                *cursor = next;
                break;
            }
        }
        *cursor = 0;
    }
    pos
}

enum Scan {
    Data(usize),
    Skip(usize),
    Partial(usize),
}

fn escape_sequence(text: &str, cursor: usize) -> Scan {
    let data = text.as_bytes();
    let Some(&next) = data.get(1) else {
        return Scan::Partial(0);
    };
    match next {
        b'[' if data.starts_with(b"\x1b[M") => utf16_prefix(text, 6),
        b'[' => scan_csi(data, cursor),
        b']' | b'P' | b'_' => scan_control_string(data, cursor),
        b'O' => utf16_prefix(text, 3),
        0x1b if data.get(2).is_some_and(|byte| b"[]OP_".contains(byte)) => Scan::Data(1),
        _ => utf16_prefix(text, 2),
    }
}

fn utf16_prefix(text: &str, mut units: usize) -> Scan {
    if text
        .as_bytes()
        .get(..units)
        .is_some_and(|bytes| bytes.is_ascii())
    {
        return Scan::Data(units);
    }
    for (offset, ch) in text.char_indices() {
        units = units.saturating_sub(ch.len_utf16());
        if units == 0 {
            return Scan::Data(offset + ch.len_utf8());
        }
    }
    Scan::Partial(0)
}

fn scan_csi(data: &[u8], cursor: usize) -> Scan {
    let max = data.len();
    let Some(payload) = data.get(cursor.max(2)..) else {
        return Scan::Partial(cursor);
    };
    let Some(offset) = payload.iter().position(|byte| (0x40..=0x7e).contains(byte)) else {
        return Scan::Partial(max);
    };
    let final_index = cursor.max(2) + offset;
    if data[2] == b'<' {
        let fields = data[3..final_index].split(|byte| *byte == b';');
        let mut count = 0;
        if !matches!(data[final_index], b'm' | b'M')
            || !fields.into_iter().all(|field| {
                count += 1;
                !field.is_empty() && field.iter().all(u8::is_ascii_digit)
            })
            || count != 3
        {
            return Scan::Partial(usize::MAX);
        }
    }
    Scan::Data(final_index + 1)
}

fn is_control_string(data: &[u8]) -> bool {
    matches!(data.get(1), Some(b']' | b'P' | b'_')) && data.first() == Some(&0x1b)
}

fn terminal_reply(data: &[u8]) -> bool {
    match data.strip_prefix(b"\x1b") {
        Some(data)
            if [b"]10;".as_slice(), b"]11;", b"]7501;?", b"P>|"]
                .iter()
                .any(|prefix| data.starts_with(prefix)) =>
        {
            true
        }
        Some(data) if data.starts_with(b"]4;") => {
            let digits = data[3..]
                .iter()
                .take(4)
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            (1..=3).contains(&digits) && data.get(3 + digits) == Some(&b';')
        }
        Some(data) if data.starts_with(b"_G") => {
            let mut payload = &data[2..];
            while let [name, b'=', rest @ ..] = payload {
                if !name.is_ascii_lowercase() {
                    return false;
                }
                let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
                if digits == 0 {
                    return false;
                }
                match rest.get(digits) {
                    Some(b';') => return true,
                    Some(b',') => payload = &rest[digits + 1..],
                    _ => return false,
                }
            }
            false
        }
        _ => false,
    }
}

fn scan_control_string(data: &[u8], cursor: usize) -> Scan {
    let reply = terminal_reply(data);
    let osc = data[1] == b']';
    for (index, &byte) in data.iter().enumerate().skip(cursor.max(2)) {
        match byte {
            0x18 | 0x1a if reply => return Scan::Skip(index + 1),
            0x07 if osc => return Scan::Data(index + 1),
            0x1b => match data.get(index + 1) {
                Some(b'\\') => return Scan::Data(index + 2),
                Some(_) if reply => return Scan::Skip(index),
                None => return Scan::Partial(index),
                _ => {}
            },
            _ => {}
        }
    }
    Scan::Partial(data.len())
}
