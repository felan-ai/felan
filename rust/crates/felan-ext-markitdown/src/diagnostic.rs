use regex::Regex;
use serde_json::Value;
use std::{borrow::Cow, sync::LazyLock};

static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());

pub(crate) fn whitespace(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn control(c: char) -> bool {
    matches!(c, '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f' | '\x7f')
}

pub(crate) fn clean(s: &str, limit: usize, fallback: &str) -> String {
    let text = ANSI.replace_all(s, "");
    let mut out = String::new();
    let mut space = false;
    let mut units = 0;
    for c in text.chars() {
        if whitespace(c) || control(c) {
            space = !out.is_empty();
            continue;
        }
        if space && units < limit {
            out.push(' ');
            units += 1;
            space = false;
        }
        if units == limit {
            break;
        }
        if units + c.len_utf16() > limit {
            out.push(char::REPLACEMENT_CHARACTER);
            break;
        }
        out.push(c);
        units += c.len_utf16();
    }
    if out.is_empty() {
        fallback.to_owned()
    } else {
        out
    }
}

pub(crate) fn markdown(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes));
    let lines = if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    };
    let ansi = ANSI.replace_all(&lines, "");
    let strip = |c: char| control(c) || ('\u{80}'..='\u{9f}').contains(&c);
    if ansi.contains(strip) {
        ansi.replace(strip, "").trim_matches(whitespace).to_owned()
    } else {
        ansi.trim_matches(whitespace).to_owned()
    }
}

pub(crate) fn json(value: &Value) -> String {
    felan_json::to_string(value)
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}
