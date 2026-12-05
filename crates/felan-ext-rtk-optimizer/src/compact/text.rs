use regex::Regex;
use std::borrow::Cow;

pub(super) fn regex(pattern: &str) -> Regex {
    Regex::new(
        &pattern
            .replace(r"\s", r"[\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]")
            .replace(r"\S", r"[^\t-\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]")
            .replace(r"\d", "[0-9]")
            .replace(r"\w", "[A-Za-z0-9_]")
            .replace(r"\b", r"(?-u:\b)"),
    )
    .expect("valid compaction regex")
}

macro_rules! rx {
    ($pattern:literal) => {{
        static RE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| super::text::regex($pattern));
        &*RE
    }};
}
pub(super) use rx;

pub(super) fn trim(text: &str) -> &str {
    text.trim_matches(crate::shapes::js_space)
}

pub(super) fn utf16_len(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

fn utf16_range(text: &str, position: usize) -> (usize, usize) {
    if text.is_ascii() {
        let position = position.min(text.len());
        return (position, position);
    }
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        if units == position {
            return (index, index);
        }
        units += ch.len_utf16();
        if units > position {
            return (index, index + ch.len_utf8());
        }
    }
    (text.len(), text.len())
}

pub(super) fn prefix(text: &str, units: usize) -> Cow<'_, str> {
    let (before, after) = utf16_range(text, units);
    if before == after {
        Cow::Borrowed(&text[..before])
    } else {
        Cow::Owned(format!("{}\u{fffd}", &text[..before]))
    }
}

fn suffix(text: &str, units: usize) -> Cow<'_, str> {
    let (before, after) = utf16_range(text, utf16_len(text).saturating_sub(units));
    if before == after {
        Cow::Borrowed(&text[after..])
    } else {
        Cow::Owned(format!("\u{fffd}{}", &text[after..]))
    }
}

pub(super) fn strip_ansi(text: &str) -> Cow<'_, str> {
    if !text.contains('\u{1b}') {
        return Cow::Borrowed(text);
    }
    let csi = rx!(r"\x1b\[[0-9;]*[a-zA-Z]").replace_all(text, "");
    let osc_code = rx!(r"\x1b\][0-9;]*(?:\x07|\x1b\\)");
    let osc_text = rx!(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)");
    fn remove<'a>(input: Cow<'a, str>, regex: &Regex) -> Cow<'a, str> {
        match input {
            Cow::Borrowed(text) => regex.replace_all(text, ""),
            Cow::Owned(text) => match regex.replace_all(&text, "") {
                Cow::Borrowed(_) => Cow::Owned(text),
                Cow::Owned(result) => Cow::Owned(result),
            },
        }
    }
    remove(remove(csi, osc_code), osc_text)
}

pub(super) fn normalize_command(command: Option<&str>) -> Option<String> {
    let first = command?
        .split('\n')
        .map(trim)
        .find(|line| !line.is_empty())?;
    let env = rx!(r#"^(?:[A-Za-z_][A-Za-z0-9_]*=(?:"[^"]*"|'[^']*'|\S+)\s+)*"#);
    let without_env = trim(&first[env.find(first)?.end()..]);
    let segment = trim(without_env.split([';', '|']).next()?.split("&&").next()?);
    (!segment.is_empty()).then(|| segment.to_lowercase())
}

pub(super) fn compact_path(path: &str, max: usize) -> Cow<'_, str> {
    if utf16_len(path) <= max {
        return Cow::Borrowed(path);
    }
    if max < 2 {
        return prefix(path, max);
    }
    let separator = if path.contains('\\') && !path.contains('/') {
        "\\"
    } else {
        "/"
    };
    fn path_segments(path: &str) -> Vec<&str> {
        path.split(['/', '\\'])
            .filter(|part| !part.is_empty())
            .collect()
    }
    let root = if rx!(r"^[A-Za-z]:[/\\]").is_match(path) {
        format!("{}{separator}", &path[..2])
    } else if path.starts_with("\\\\") || path.starts_with("//") {
        let parts = path_segments(path);
        match parts.as_slice() {
            [server, share, ..] => {
                format!("{separator}{separator}{server}{separator}{share}{separator}")
            }
            _ => separator.repeat(2),
        }
    } else if path.starts_with(['/', '\\']) {
        separator.into()
    } else {
        String::new()
    };

    let parts = path_segments(&path[utf16_range(path, utf16_len(&root)).1..]);
    let last = parts
        .last()
        .map_or_else(|| suffix(path, max - 1), |last| Cow::Borrowed(*last));
    if let Some(previous) = parts.iter().rev().nth(1) {
        let around = format!("…{separator}{previous}{separator}{last}");
        if utf16_len(&root) + utf16_len(&around) <= max {
            return Cow::Owned(root + &around);
        }
        if utf16_len(&around) <= max {
            return Cow::Owned(around);
        }
    } else if utf16_len(&root) + utf16_len(&last) + 2 <= max {
        return Cow::Owned(format!("{root}…{separator}{last}"));
    }
    if utf16_len(&last) + 2 <= max {
        return Cow::Owned(format!("…{separator}{last}"));
    }
    Cow::Owned(format!("…{}", suffix(path, max - 1)))
}

pub(super) fn truncate_head_tail(
    text: &str,
    max: usize,
    tail_ratio: f64,
    marker_for: impl Fn(usize) -> String,
) -> (Cow<'_, str>, usize) {
    let len = utf16_len(text);
    if len <= max {
        return (Cow::Borrowed(text), 0);
    }
    if max == 0 {
        return (Cow::Borrowed(""), len);
    }
    let ratio = if tail_ratio.is_finite() {
        tail_ratio.clamp(0.1, 0.9)
    } else {
        1.0 / 3.0
    };
    let mut omitted = len;
    for attempt in 0..4 {
        let marker = marker_for(omitted);
        let marker_len = utf16_len(&marker);
        if marker_len >= max {
            return (
                Cow::Owned(marker[..utf16_range(&marker, max).0].to_owned()),
                len,
            );
        }
        let available = max - marker_len;
        let tail = (available as f64 * ratio).floor() as usize;
        let head_target = available - tail;
        let head_byte = utf16_range(text, head_target).0;
        let head = text[..head_byte].rfind('\n').map_or(head_target, |byte| {
            let newline = utf16_len(&text[..byte]);
            if newline >= head_target / 2 {
                newline + 1
            } else {
                head_target
            }
        });
        let tail_target = len - tail;
        let start = if tail_target <= head {
            head
        } else {
            let tail_byte = utf16_range(text, tail_target).1;
            text[tail_byte..].find('\n').map_or(tail_target, |byte| {
                let newline = utf16_len(&text[..tail_byte + byte]);
                if newline <= tail_target + (len - tail_target) / 2 {
                    newline + 1
                } else {
                    tail_target
                }
            })
        };
        let next_omitted = start - head;
        if next_omitted == omitted || attempt == 3 {
            let head = utf16_range(text, head).0;
            let start = utf16_range(text, start).1;
            return (
                Cow::Owned(format!("{}{marker}{}", &text[..head], &text[start..])),
                next_omitted,
            );
        }
        omitted = next_omitted;
    }
    unreachable!("fourth truncation attempt returns its result")
}
