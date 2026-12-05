use felan_extension::Result;
use std::{fmt::Write, ops::Range};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const PAGE_BYTES: usize = 24 * 1024;

pub struct PromptHistoryText<'a> {
    pub chunks: Vec<&'a str>,
    pub bytes: usize,
}

pub fn split_prompt_history_text(value: &str) -> Result<PromptHistoryText<'_>> {
    Ok(PromptHistoryText {
        chunks: page_ranges(value)?
            .into_iter()
            .map(|range| &value[range])
            .collect(),
        bytes: value.len(),
    })
}

pub(crate) fn page_ranges(value: &str) -> Result<Vec<Range<usize>>> {
    if value.len() > MAX_BYTES {
        return Err("Selected prompt exceeds the safe display limit. It was not truncated.".into());
    }
    let mut pages = Vec::new();
    let mut first = 0;
    let mut size = 2;
    for (offset, ch) in value.char_indices() {
        let cost = match ch {
            '"' | '\\' | '\u{8}' | '\u{c}' | '\n' | '\r' | '\t' => 2,
            '\u{0}'..='\u{1f}' => 6,
            _ => ch.len_utf8(),
        };
        if size + cost > PAGE_BYTES {
            pages.push(first..offset);
            first = offset;
            size = 2;
        }
        size += cost;
    }
    pages.push(first..value.len());
    Ok(pages)
}

pub(crate) fn clip(value: &str, maximum: usize) -> &str {
    &value[..value.floor_char_boundary(maximum)]
}

fn control(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
}

pub(crate) fn display_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for c in value.chars() {
        if control(c) {
            let _ = write!(output, "\\u{:04x}", u32::from(c));
        } else {
            output.push(c);
        }
    }
    output
}

pub(crate) fn markdown_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            _ if control(c) => {
                let _ = write!(output, "&\\#x{:x};", u32::from(c));
            }
            '\\' | '`' | '*' | '_' | '{' | '}' | '[' | ']' | '(' | ')' | '#' | '+' | '.' | '!'
            | '|' | '~' | '-' => {
                output.push('\\');
                output.push(c);
            }
            _ => output.push(c),
        }
    }
    output
}
