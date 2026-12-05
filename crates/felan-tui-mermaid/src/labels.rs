use std::borrow::Cow;

use crate::width::{measured, string_width};

pub(crate) const WRAP_WIDTH: usize = 24;
pub(crate) const MAX_LINES: usize = 4;
pub(crate) const MAX_LABEL: usize = 28;

pub(crate) fn whitespace(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(whitespace)
}

pub(crate) fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(whitespace).filter(|word| !word.is_empty())
}

fn control(c: char) -> bool {
    matches!(c, '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f' | '\x7f'..='\u{9f}')
}

pub(crate) fn strip_controls(s: &str) -> Cow<'_, str> {
    if s.contains(control) {
        Cow::Owned(s.chars().filter(|&c| !control(c)).collect())
    } else {
        Cow::Borrowed(s)
    }
}

pub(crate) fn src_lines(s: &str) -> impl Iterator<Item = &str> {
    let mut lines = s
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .peekable();
    std::iter::from_fn(move || {
        let line = lines.next()?;
        (!line.is_empty() || lines.peek().is_some()).then_some(line)
    })
}

pub(crate) fn is_id_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn decode_entity(body: &str) -> Option<char> {
    Some(match body {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let digits = body.strip_prefix('#')?;
            let cp = if let Some(hex) = digits.strip_prefix(['x', 'X']) {
                if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return None;
                }
                u32::from_str_radix(hex, 16).ok()?
            } else {
                if !digits.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                digits.parse().ok()?
            };
            if cp < 32 || (127..=159).contains(&cp) {
                return None;
            }
            char::from_u32(cp)?
        }
    })
}

pub(crate) fn decode_html_entities(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        if let Some((i, decoded)) = after
            .char_indices()
            .take(10)
            .find(|&(_, c)| c == ';')
            .and_then(|(i, _)| decode_entity(&after[..i]).map(|c| (i, c)))
        {
            out.push(decoded);
            rest = &after[i + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn strip_markdown(s: &str) -> String {
    let s = s.replace('`', "").replace("**", "").replace("__", "");
    let mut out = String::new();
    let mut prev = None::<char>;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let in_word = prev.is_some_and(char::is_alphanumeric)
            && chars.peek().is_some_and(|c| c.is_alphanumeric());
        if !matches!(c, '*' | '_') || in_word {
            out.push(c);
        }
        prev = Some(c);
    }
    trim(&out).to_owned()
}

fn html_tag(s: &str) -> Option<(&str, usize)> {
    let body = s.strip_prefix('/').unwrap_or(s);
    let name_end = body.bytes().take_while(u8::is_ascii_alphanumeric).count();
    if name_end == 0 {
        return None;
    }
    let end = s.find(['<', '>'])?;
    (s.as_bytes()[end] == b'>').then(|| (&body[..name_end], end + 1))
}

fn strip_html_tags(s: &str) -> String {
    let mut result = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('<') {
        result.push_str(before);
        if let Some((tag, end)) = html_tag(after) {
            match tag.to_ascii_lowercase().as_str() {
                "br" => result.push(' '),
                "b" | "strong" | "i" | "em" | "u" | "s" | "strike" | "del" | "ins" | "mark"
                | "small" | "big" | "sub" | "sup" | "code" | "kbd" | "samp" | "var" | "tt"
                | "span" | "font" | "q" | "abbr" | "cite" | "pre" => (),
                _ => {
                    result.push('<');
                    rest = after;
                    continue;
                }
            }
            rest = &after[end..];
        } else {
            result.push('<');
            rest = after;
        }
    }
    result.push_str(rest);
    result
}

pub(crate) fn unwrap<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    s.strip_prefix(open)?.strip_suffix(close)
}

pub(crate) fn clean_label(raw: &str) -> String {
    let sanitized = strip_html_tags(trim(raw));
    let s = trim(&sanitized);
    let unquoted = trim(
        unwrap(s, "\"", "\"")
            .or_else(|| unwrap(s, "'", "'"))
            .unwrap_or(s),
    );
    match unwrap(unquoted, "`", "`") {
        Some(md) => decode_html_entities(&strip_markdown(trim(md))),
        None => decode_html_entities(unquoted),
    }
}

pub(crate) fn wrap_label(label: &str, width: usize, max_lines: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0;
    for word in words(label) {
        let ww = string_width(word);
        if ww > width {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            cur_w = 0;
            for (cluster, cw) in measured(word) {
                if cur_w + cw > width && !cur.is_empty() {
                    let carry = cur
                        .rfind(['_', '-', '.', '/'])
                        .map_or_else(String::new, |p| cur.split_off(p + 1));
                    lines.push(std::mem::replace(&mut cur, carry));
                    cur_w = string_width(&cur);
                }
                cur.push_str(cluster);
                cur_w += cw;
            }
        } else if cur.is_empty() {
            cur.push_str(word);
            cur_w = ww;
        } else if cur_w + 1 + ww <= width {
            cur.push(' ');
            cur.push_str(word);
            cur_w += 1 + ww;
        } else {
            lines.push(std::mem::take(&mut cur));
            cur.push_str(word);
            cur_w = ww;
        }
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            let n = prefix_bytes(last, width.saturating_sub(1).max(1));
            last.truncate(n);
            last.push('…');
        }
    }
    lines
}

fn prefix_bytes(s: &str, width: usize) -> usize {
    let mut used = 0;
    measured(s)
        .take_while(|&(_, w)| {
            used += w;
            used <= width
        })
        .map(|(s, _)| s.len())
        .sum()
}

pub(crate) fn fit_label(label: &str, inner: usize) -> Cow<'_, str> {
    if string_width(label) <= inner {
        Cow::Borrowed(label)
    } else if inner == 0 {
        Cow::Borrowed("…")
    } else {
        Cow::Owned(format!("{}…", &label[..prefix_bytes(label, inner - 1)]))
    }
}

pub(crate) fn display_generics(s: &str) -> String {
    let mut open = false;
    s.chars()
        .map(|c| {
            if c == '~' {
                open = !open;
                if open { '<' } else { '>' }
            } else {
                c
            }
        })
        .collect()
}
