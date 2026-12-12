use std::{borrow::Cow, ops::Range};

use unicode_segmentation::{GraphemeIndices, Graphemes, UnicodeSegmentation};

use crate::unicode_data::*;
pub use crate::word_navigation::get_word_segmenter;

const RESET: &str = "\x1b[0m";
const TAB_WIDTH: usize = 3;

pub fn get_grapheme_segmenter(text: &str) -> Graphemes<'_> {
    text.graphemes(true)
}

pub fn grapheme_indices(text: &str) -> GraphemeIndices<'_> {
    text.grapheme_indices(true)
}

pub fn grapheme_width(segment: &str) -> usize {
    let mut chars = segment.chars();
    let Some(first) = chars.next() else { return 0 };
    let single = chars.as_str().is_empty();
    if single && first.is_ascii() {
        return match first {
            '\t' => TAB_WIDTH,
            ' '..='~' => 1,
            _ => 0,
        };
    }
    if has(SPACING, first) && chars.clone().all(|c| has(SPACING, c)) {
        return 1 + chars.count();
    }
    if has(ZERO, first) && chars.clone().all(|c| has(ZERO, c)) {
        return 0;
    }
    let possible_emoji = matches!(first as u32, 0x1f000..=0x1fbff | 0x2300..=0x23ff | 0x2600..=0x27bf | 0x2b50..=0x2b55)
        || (!single
            && (segment.contains('\u{fe0f}') || segment.encode_utf16().take(3).count() == 3));
    if possible_emoji
        && if single {
            has(SINGLE_EMOJI, first)
        } else {
            EMOJI.binary_search(&segment).is_ok()
        }
    {
        return 2;
    }
    let mut base = segment.chars().skip_while(|&c| has(NON_PRINTING, c));
    let Some(first) = base.next() else { return 0 };
    if matches!(first as u32, 0x1f1e6..=0x1f1ff) {
        return 2;
    }
    let mut width = east_asian_width(first);
    let mut follows_mark = false;
    for c in base {
        if has(SPACING, c) {
            width += 1;
            follows_mark = false;
        } else if has(MARK, c) {
            follows_mark = true;
        } else if !has(NON_PRINTING, c) {
            if follows_mark || matches!(c as u32, 0xff00..=0xffef) {
                width += east_asian_width(c);
            } else if matches!(c, '\u{e33}' | '\u{eb3}') {
                width += 1;
            }
            follows_mark = false;
        }
    }
    width
}

fn east_asian_width(c: char) -> usize {
    1 + usize::from(has(WIDE, c))
}

pub(crate) fn has(ranges: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    let i = ranges.partition_point(|&(_, end)| end < c);
    ranges.get(i).is_some_and(|&(start, _)| start <= c)
}

pub(crate) fn js_whitespace(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub fn is_whitespace_char(text: &str) -> bool {
    text.chars().any(js_whitespace)
}

pub(crate) fn punctuation(c: char) -> bool {
    "(){}[]<>.,;:'\"!?+-=*/\\|&%^$#@~`".contains(c)
}

pub fn is_punctuation_char(text: &str) -> bool {
    text.chars().any(punctuation)
}
pub fn cjk_break(text: &str) -> bool {
    text.chars().any(|c| has(CJK, c))
}
pub fn cjk_punctuation(text: &str) -> bool {
    text.chars().any(|c| has(CJK_PUNCTUATION, c))
}
pub fn autocomplete_separator(text: &str) -> bool {
    is_whitespace_char(text) || cjk_punctuation(text)
}
pub fn autocomplete_boundary(text_before: &str) -> bool {
    text_before
        .chars()
        .next_back()
        .is_none_or(|c| js_whitespace(c) || has(CJK_PUNCTUATION, c))
}

fn printable_ascii(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' '..=b'~'))
}

fn ansi_code_length(bytes: &[u8], pos: usize) -> usize {
    let Some(rest) = bytes.get(pos..) else {
        return 0;
    };
    match rest {
        [0x1b, b'[', tail @ ..] => tail
            .iter()
            .position(|b| matches!(b, b'm' | b'G' | b'K' | b'H' | b'J'))
            .map_or(0, |i| i + 3),
        [0x1b, b']' | b'_', tail @ ..] => {
            for (i, &byte) in tail.iter().enumerate() {
                match byte {
                    7 => return i + 3,
                    0x1b if tail.get(i + 1) == Some(&b'\\') => return i + 4,
                    _ => {}
                }
            }
            0
        }
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnsiCode<'a> {
    pub code: &'a str,
    pub length: usize,
}

pub fn extract_ansi_code(text: &str, pos: usize) -> Option<AnsiCode<'_>> {
    let offset = if text.is_ascii() {
        pos
    } else {
        let mut units = 0;
        let mut offset = None;
        for (byte, c) in text.char_indices() {
            if units == pos {
                offset = Some(byte);
                break;
            }
            units += c.len_utf16();
            if units > pos {
                break;
            }
        }
        offset?
    };
    let length = ansi_code_length(text.as_bytes(), offset);
    if length == 0 {
        return None;
    }
    let code = &text[offset..offset + length];
    Some(AnsiCode {
        code,
        length: code.encode_utf16().count(),
    })
}

#[derive(Clone, Copy)]
enum Run<'a> {
    Ansi(&'a str),
    Text(&'a str),
}

fn runs(text: &str) -> impl Iterator<Item = Run<'_>> {
    let mut remaining = text;
    std::iter::from_fn(move || {
        if remaining.is_empty() {
            return None;
        }
        let len = ansi_code_length(remaining.as_bytes(), 0);
        if len > 0 {
            let (ansi, rest) = remaining.split_at(len);
            remaining = rest;
            return Some(Run::Ansi(ansi));
        }
        let end = remaining
            .match_indices('\x1b')
            .find_map(|(i, _)| {
                (i > 0 && ansi_code_length(remaining.as_bytes(), i) > 0).then_some(i)
            })
            .unwrap_or(remaining.len());
        let (chunk, rest) = remaining.split_at(end);
        remaining = rest;
        Some(Run::Text(chunk))
    })
}

fn pieces(text: &str, split_tabs: bool) -> impl Iterator<Item = Run<'_>> {
    runs(text).flat_map(move |run| {
        let (ansi, body) = match run {
            Run::Ansi(a) => (Some(a), ""),
            Run::Text(t) => (None, t),
        };
        let parts = body.split_inclusive('\t').flat_map(|t| {
            let (body, tab) = t
                .strip_suffix('\t')
                .map_or((t, None), |base| (base, Some("\t")));
            get_grapheme_segmenter(body).chain(tab)
        });
        let (joined, separate) = if split_tabs {
            (get_grapheme_segmenter(""), Some(parts))
        } else {
            (get_grapheme_segmenter(body), None)
        };
        ansi.into_iter()
            .map(Run::Ansi)
            .chain(joined.chain(separate.into_iter().flatten()).map(Run::Text))
    })
}

pub fn strip_terminal_sequences(text: &str) -> Cow<'_, str> {
    if !text.contains('\x1b') {
        return Cow::Borrowed(text);
    }
    let mut result = String::new();
    for run in runs(text) {
        if let Run::Text(chunk) = run {
            result.push_str(chunk);
        }
    }
    Cow::Owned(result)
}

pub fn visible_width(text: &str) -> usize {
    let mut width = 0;
    let mut index = 0;
    let bytes = text.as_bytes();
    while index < bytes.len() {
        match bytes[index] {
            b' '..=b'~' => width += 1,
            b'\t' => width += TAB_WIDTH,
            0x1b => {
                let len = ansi_code_length(bytes, index);
                if len == 0 {
                    break;
                }
                index += len;
                continue;
            }
            0xe2 => {
                let [mid, last, ..] = &bytes[index + 1..] else {
                    break;
                };
                // In valid UTF-8, these bytes complete U+2500 through U+259F.
                if !(0x9480..=0x969f).contains(&u16::from_be_bytes([*mid, *last])) {
                    break;
                }
                width += 1;
                index += 3;
                continue;
            }
            _ => break,
        }
        index += 1;
    }
    if index == bytes.len() {
        return width;
    }
    let clean = if text.contains('\t') {
        Cow::Owned(text.replace('\t', "   "))
    } else {
        Cow::Borrowed(text)
    };
    get_grapheme_segmenter(&strip_terminal_sequences(&clean))
        .map(grapheme_width)
        .sum()
}

pub fn replace_control_characters(text: &str) -> Cow<'_, str> {
    fn control(c: char) -> bool {
        matches!(c, '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}')
    }
    if !text.contains(control) {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len());
    let mut in_control_run = false;
    for c in text.chars() {
        if control(c) {
            if !in_control_run {
                result.push(' ');
            }
            in_control_run = true;
        } else {
            result.push(c);
            in_control_run = false;
        }
    }
    Cow::Owned(result)
}

pub fn normalize_terminal_output(text: &str) -> Cow<'_, str> {
    let normalized = if text.contains(['\u{e33}', '\u{eb3}']) {
        Cow::Owned(
            text.replace('\u{e33}', "\u{e4d}\u{e32}")
                .replace('\u{eb3}', "\u{ecd}\u{eb2}"),
        )
    } else {
        Cow::Borrowed(text)
    };
    if !normalized.contains('\t') {
        return normalized;
    }
    let mut result = String::with_capacity(normalized.len());
    for run in runs(&normalized) {
        match run {
            Run::Ansi(ansi) => result.push_str(ansi),
            Run::Text(body) => {
                for chunk in body.split_inclusive('\t') {
                    if let Some(prefix) = chunk.strip_suffix('\t') {
                        result.push_str(prefix);
                        result.push_str("   ");
                    } else {
                        result.push_str(chunk);
                    }
                }
            }
        }
    }
    Cow::Owned(result)
}

pub fn get_grapheme_cell_range(line: &str, column: usize) -> Option<Range<usize>> {
    let mut col = 0;
    for run in runs(line) {
        let Run::Text(text) = run else { continue };
        if printable_ascii(text) {
            if (col..col + text.len()).contains(&column) {
                return Some(column..column + 1);
            }
            col += text.len();
        } else {
            for segment in get_grapheme_segmenter(text) {
                let next = col + grapheme_width(segment);
                if (col..next).contains(&column) {
                    return Some(col..next);
                }
                col = next;
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
struct Hyperlink<'a> {
    code: &'a str,
    url: &'a str,
    end: &'a str,
}

fn hyperlink(code: &str) -> Option<Hyperlink<'_>> {
    let body = code.strip_prefix("\x1b]8;")?;
    let end = if code.ends_with('\x07') {
        "\x07"
    } else {
        "\x1b\\"
    };
    let (_, url) = body.strip_suffix(end)?.split_once(';')?;
    Some(Hyperlink { code, url, end })
}

pub fn get_osc8_link_at_column(line: &str, column: usize) -> Option<&str> {
    let mut col = 0;
    let mut url = None;
    for piece in pieces(line, false) {
        match piece {
            Run::Ansi(code) => {
                if let Some(link) = hyperlink(code)
                    && !link.url.contains(['\x07', '\x1b'])
                {
                    url = (!link.url.is_empty()).then_some(link.url);
                }
            }
            Run::Text(segment) => {
                let next = col + grapheme_width(segment);
                if (col..next).contains(&column) {
                    return url;
                }
                col = next;
            }
        }
    }
    None
}

#[derive(Default)]
pub struct AnsiCodeTracker<'a> {
    attrs: u16,
    fg: Option<&'a str>,
    bg: Option<&'a str>,
    link: Option<Hyperlink<'a>>,
}

impl<'a> AnsiCodeTracker<'a> {
    pub fn process(&mut self, ansi: &'a str) {
        if let Some(link) = hyperlink(ansi) {
            self.link = (!link.url.is_empty()).then_some(link);
            return;
        }
        if !ansi.ends_with('m') {
            return;
        }
        let Some(params) = ansi.match_indices("\x1b[").find_map(|(i, _)| {
            let params = &ansi[i + 2..ansi.len() - 1];
            params
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b';')
                .then_some(params)
        }) else {
            return;
        };
        if params.is_empty() {
            self.reset();
            return;
        }
        let mut params_left = params;
        let mut parts = params.split(';');
        while let Some(part) = parts.next() {
            let code = part.parse::<u8>().ok();
            let extra = if matches!(code, Some(38 | 48)) {
                let mut look = parts.clone();
                match look.next() {
                    Some("5") if look.next().is_some() => 2,
                    Some("2") if look.nth(2).is_some() => 4,
                    _ => 0,
                }
            } else {
                0
            };
            let mut used = part.len();
            if extra != 0 {
                for p in parts.by_ref().take(extra) {
                    used += p.len() + 1;
                }
                let color = Some(&params_left[..used]);
                if code == Some(38) {
                    self.fg = color;
                } else {
                    self.bg = color;
                }
            } else {
                match code {
                    Some(0) => self.reset(),
                    Some(c @ (1..=5 | 7..=9)) => self.attrs |= 1 << c,
                    Some(21) => self.attrs &= !(1 << 1),
                    Some(22) => self.attrs &= !((1 << 1) | (1 << 2)),
                    Some(c @ (23..=25 | 27..=29)) => self.attrs &= !(1 << (c - 20)),
                    Some(39) => self.fg = None,
                    Some(49) => self.bg = None,
                    Some(c @ (30..=37 | 90..=97)) => self.fg = Some(standard_color(c)),
                    Some(c @ (40..=47 | 100..=107)) => self.bg = Some(standard_color(c)),
                    _ => {}
                }
            }
            if params_left.len() > used {
                params_left = &params_left[used + 1..];
            }
        }
    }

    fn reset(&mut self) {
        self.attrs = 0;
        self.fg = None;
        self.bg = None;
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn get_active_codes(&self) -> String {
        let mut result = String::new();
        for code in [
            (1, "1"),
            (2, "2"),
            (3, "3"),
            (4, "4"),
            (5, "5"),
            (7, "7"),
            (8, "8"),
            (9, "9"),
        ]
        .into_iter()
        .filter_map(|(bit, code)| (self.attrs & (1 << bit) != 0).then_some(code))
        .chain(self.fg)
        .chain(self.bg)
        {
            result.push_str(if result.is_empty() { "\x1b[" } else { ";" });
            result.push_str(code);
        }
        if !result.is_empty() {
            result.push('m');
        }
        if let Some(link) = self.link {
            result.push_str(link.code);
        }
        result
    }

    pub fn get_active_background_code(&self) -> String {
        self.bg
            .map_or_else(String::new, |code| format!("\x1b[{code}m"))
    }

    pub fn has_active_codes(&self) -> bool {
        self.attrs != 0 || self.fg.is_some() || self.bg.is_some() || self.link.is_some()
    }

    pub fn get_line_end_reset(&self) -> String {
        let mut result = String::new();
        if self.attrs & (1 << 4) != 0 {
            result.push_str("\x1b[24m");
        }
        if self.attrs & (1 << 9) != 0 {
            result.push_str("\x1b[29m");
        }
        if let Some(link) = self.link {
            result.push_str("\x1b]8;;");
            result.push_str(link.end);
        }
        result
    }

    pub fn update_from_text(&mut self, text: &'a str) {
        for run in runs(text) {
            if let Run::Ansi(code) = run {
                self.process(code);
            }
        }
    }
}

fn standard_color(code: u8) -> &'static str {
    const COLORS: [&str; 32] = [
        "30", "31", "32", "33", "34", "35", "36", "37", "40", "41", "42", "43", "44", "45", "46",
        "47", "90", "91", "92", "93", "94", "95", "96", "97", "100", "101", "102", "103", "104",
        "105", "106", "107",
    ];
    let i = match code {
        30..=37 => code - 30,
        40..=47 => code - 40 + 8,
        90..=97 => code - 90 + 16,
        _ => code - 100 + 24,
    };
    COLORS[i as usize]
}

pub fn get_active_background_ansi(text: &str) -> String {
    let mut tracker = AnsiCodeTracker::default();
    tracker.update_from_text(text);
    tracker.get_active_background_code()
}

pub fn apply_background_to_line(
    line: &str,
    width: usize,
    background: impl FnOnce(&str) -> String,
) -> String {
    let padding = width.saturating_sub(visible_width(line));
    if padding == 0 {
        return background(line);
    }
    background(&format!("{line}{:padding$}", ""))
}

pub fn flatten_lines<T>(_lines: &[T]) {}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TextSlice {
    pub text: String,
    pub width: usize,
}

fn retain_prefix(text: &str, target: usize, max: usize) -> (TextSlice, Option<usize>) {
    if printable_ascii(text) {
        let kept = text.len().min(target);
        return (
            TextSlice {
                text: text[..kept].to_string(),
                width: kept,
            },
            (text.len() <= max).then_some(text.len()),
        );
    }
    let mut prefix = TextSlice::default();
    let mut pending = String::new();
    let mut total = 0;
    let mut keep = true;
    for piece in pieces(text, true) {
        match piece {
            Run::Ansi(code) if keep => pending.push_str(code),
            Run::Ansi(_) => {}
            Run::Text(segment) => {
                let w = grapheme_width(segment);
                if keep && prefix.width + w <= target {
                    prefix.text.push_str(&pending);
                    pending.clear();
                    prefix.text.push_str(segment);
                    prefix.width += w;
                } else {
                    keep = false;
                }
                total += w;
                if total > max {
                    return (prefix, None);
                }
            }
        }
    }
    (prefix, Some(total))
}

fn padded(mut text: String, width: usize, occupied: usize, pad: bool) -> String {
    if pad {
        text.extend(std::iter::repeat_n(' ', width.saturating_sub(occupied)));
    }
    text
}

fn finish_truncation(
    mut prefix: TextSlice,
    ellipsis: &str,
    ellipsis_width: usize,
    max_width: usize,
    pad: bool,
) -> String {
    if prefix.text.contains("\x1b]8;") {
        let mut tracker = AnsiCodeTracker::default();
        tracker.update_from_text(&prefix.text);
        if let Some(link) = tracker.link {
            let end = if link.end == "\x07" { "\x07" } else { "\x1b\\" };
            prefix.text.push_str("\x1b]8;;");
            prefix.text.push_str(end);
        }
    }
    prefix.text.push_str(RESET);
    if !ellipsis.is_empty() {
        prefix.text.push_str(ellipsis);
        prefix.text.push_str(RESET);
    }
    padded(prefix.text, max_width, prefix.width + ellipsis_width, pad)
}

pub fn truncate_to_width(text: &str, max_width: usize, ellipsis: &str, pad: bool) -> String {
    if max_width == 0 {
        return String::new();
    }
    if text.is_empty() {
        return padded(String::new(), max_width, 0, pad);
    }
    let ellipsis_width = visible_width(ellipsis);
    if ellipsis_width >= max_width {
        let text_width = visible_width(text);
        if text_width <= max_width {
            return padded(text.to_string(), max_width, text_width, pad);
        }
        let (clipped, _) = retain_prefix(ellipsis, max_width, max_width);
        if clipped.width == 0 {
            return padded(String::new(), max_width, 0, pad);
        }
        return finish_truncation(
            TextSlice::default(),
            &clipped.text,
            clipped.width,
            max_width,
            pad,
        );
    }
    if printable_ascii(text) && text.len() <= max_width {
        return padded(text.to_string(), max_width, text.len(), pad);
    }
    let (prefix, total) = retain_prefix(text, max_width - ellipsis_width, max_width);
    if let Some(total) = total {
        return padded(text.to_string(), max_width, total, pad);
    }
    finish_truncation(prefix, ellipsis, ellipsis_width, max_width, pad)
}

fn add_pending(result: &mut String, pending: &mut String, text: &str) {
    result.push_str(pending);
    pending.clear();
    result.push_str(text);
}

pub fn slice_by_column(line: &str, start_col: usize, length: usize, strict: bool) -> String {
    slice_with_width(line, start_col, length, strict).text
}

pub fn slice_with_width(line: &str, start_col: usize, length: usize, strict: bool) -> TextSlice {
    let mut result = TextSlice::default();
    if length == 0 {
        return result;
    }
    let end_col = start_col.saturating_add(length);
    let mut col = 0;
    let mut pending = String::new();
    for run in runs(line) {
        match run {
            Run::Ansi(code) => {
                if (start_col..end_col).contains(&col) {
                    add_pending(&mut result.text, &mut pending, code);
                } else if col < start_col && !code.starts_with("\x1b_") {
                    pending.push_str(code);
                }
            }
            Run::Text(text) if printable_ascii(text) => {
                let from = start_col.saturating_sub(col);
                let to = text.len().min(end_col.saturating_sub(col));
                if to > from {
                    add_pending(&mut result.text, &mut pending, &text[from..to]);
                    result.width += to - from;
                }
                col += text.len();
            }
            Run::Text(text) => {
                for segment in get_grapheme_segmenter(text) {
                    let w = grapheme_width(segment);
                    if (start_col..end_col).contains(&col) && (!strict || col + w <= end_col) {
                        add_pending(&mut result.text, &mut pending, segment);
                        result.width += w;
                    }
                    col += w;
                    if col >= end_col {
                        break;
                    }
                }
            }
        }
        if col >= end_col {
            break;
        }
    }
    result
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Segments {
    pub before: String,
    pub before_width: usize,
    pub after: String,
    pub after_width: usize,
}

pub fn extract_segments(
    line: &str,
    before_end: usize,
    after_start: usize,
    after_len: usize,
    strict_after: bool,
) -> Segments {
    let mut result = Segments::default();
    let mut col = 0;
    let mut pending_before = String::new();
    let mut after_started = false;
    let after_end = after_start.saturating_add(after_len);
    let mut tracker = AnsiCodeTracker::default();
    for piece in pieces(line, false) {
        match piece {
            Run::Ansi(code) => {
                tracker.process(code);
                if col < before_end {
                    pending_before.push_str(code);
                } else if (after_start..after_end).contains(&col)
                    && (after_started || code.starts_with("\x1b_"))
                {
                    result.after.push_str(code);
                }
            }
            Run::Text(segment) => {
                let w = grapheme_width(segment);
                if col < before_end && col + w <= before_end {
                    add_pending(&mut result.before, &mut pending_before, segment);
                    result.before_width += w;
                } else if (after_start..after_end).contains(&col)
                    && (!strict_after || col + w <= after_end)
                {
                    if !after_started {
                        result.after.push_str(&tracker.get_active_codes());
                        after_started = true;
                    }
                    result.after.push_str(segment);
                    result.after_width += w;
                }
                col += w;
                if col
                    >= if after_len == 0 {
                        before_end
                    } else {
                        after_end
                    }
                {
                    break;
                }
            }
        }
    }
    result
}

fn tokens_with_ansi(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut pending = String::new();
    let mut current_space = false;
    for piece in pieces(text, false) {
        let segment = match piece {
            Run::Ansi(code) => {
                pending.push_str(code);
                continue;
            }
            Run::Text(segment) => segment,
        };
        let space = segment == " ";
        let cjk = !space && cjk_break(segment);
        if !current.is_empty() && (current_space != space || cjk) {
            tokens.push(std::mem::take(&mut current));
        }
        add_pending(&mut current, &mut pending, segment);
        if cjk {
            tokens.push(std::mem::take(&mut current));
        }
        current_space = space;
    }
    if !pending.is_empty()
        && current.is_empty()
        && let Some(last) = tokens.last_mut()
    {
        last.push_str(&pending);
    } else {
        current.push_str(&pending);
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn break_long_word<'a>(
    word: &'a str,
    width: usize,
    tracker: &mut AnsiCodeTracker<'a>,
    lines: &mut Vec<String>,
) -> String {
    let mut current = tracker.get_active_codes();
    let mut current_width = 0;
    for piece in pieces(word, false) {
        match piece {
            Run::Ansi(code) => {
                current.push_str(code);
                tracker.process(code);
            }
            Run::Text(segment) => {
                let w = visible_width(segment);
                if current_width + w > width {
                    current.push_str(&tracker.get_line_end_reset());
                    lines.push(current);
                    current = tracker.get_active_codes();
                    current_width = 0;
                }
                current.push_str(segment);
                current_width += w;
            }
        }
    }
    current
}

fn trim_end(text: &mut String) {
    text.truncate(text.trim_end_matches(js_whitespace).len());
}

fn ansi_only(text: &str, out: &mut String) {
    for run in runs(text) {
        if let Run::Ansi(code) = run {
            out.push_str(code);
        }
    }
}

fn wrap_single_line(line: &str, width: usize, lines: &mut Vec<String>) {
    if visible_width(line) <= width {
        lines.push(line.to_string());
        return;
    }
    let first = lines.len();
    let tokens = tokens_with_ansi(line);
    let mut tracker = AnsiCodeTracker::default();
    let mut current = String::new();
    let mut current_width = 0;
    for token in &tokens {
        let token_width = visible_width(token);
        let whitespace = runs(token).all(|run| match run {
            Run::Ansi(_) => true,
            Run::Text(text) => text.chars().all(js_whitespace),
        });
        if token_width > width && !whitespace {
            if !current.is_empty() {
                trim_end(&mut current);
                current.push_str(&tracker.get_line_end_reset());
                lines.push(current);
            }
            current = break_long_word(token, width, &mut tracker, lines);
            current_width = visible_width(&current);
            continue;
        }
        let total = current_width + token_width;
        if total > width && current_width > 0 {
            trim_end(&mut current);
            if whitespace {
                ansi_only(token, &mut current);
                tracker.update_from_text(token);
            }
            current.push_str(&tracker.get_line_end_reset());
            lines.push(current);
            current = tracker.get_active_codes();
            if whitespace {
                current_width = 0;
                continue;
            }
            current.push_str(token);
            current_width = token_width;
        } else if whitespace && total > width && token.contains('\x1b') {
            ansi_only(token, &mut current);
        } else {
            current.push_str(token);
            current_width += token_width;
        }
        tracker.update_from_text(token);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.len() == first {
        lines.push(String::new());
    } else {
        for line in &mut lines[first..] {
            trim_end(line);
        }
    }
}

pub fn wrap_text_with_ansi(text: &str, width: usize) -> Vec<String> {
    let mut tracker = AnsiCodeTracker::default();
    let mut result = Vec::new();
    let mut remaining = Some(text);
    while let Some(text) = remaining {
        let line = if let Some(i) = text.find(['\r', '\n']) {
            let eol = if text[i..].starts_with("\r\n") { 2 } else { 1 };
            remaining = Some(&text[i + eol..]);
            &text[..i]
        } else {
            remaining = None;
            text
        };
        if tracker.has_active_codes() {
            let mut styled = tracker.get_active_codes();
            styled.push_str(line);
            wrap_single_line(&styled, width, &mut result);
        } else {
            wrap_single_line(line, width, &mut result);
        }
        tracker.update_from_text(line);
    }
    result
}
