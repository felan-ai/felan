use felan_tui_core::utils::strip_terminal_sequences;
use serde_json::Value;

use crate::text::{one_line, truncate_utf16, whitespace};

pub const MAX_DETAIL_LINES: usize = 3;

pub fn inline_text(text: &str) -> String {
    truncate_utf16(&one_line(text), 240).into_owned()
}

pub fn summary_lines(text: &str) -> Vec<String> {
    strip_terminal_sequences(text)
        .replace('\r', "")
        .split('\n')
        .map(inline_text)
        .filter_map(|line| {
            let without_marker = if line.starts_with(['-', '*', '+']) {
                line.get(1..).filter(|tail| tail.starts_with(whitespace))
            } else {
                let hashes = line.bytes().take_while(|&b| b == b'#').count();
                (1..=6)
                    .contains(&hashes)
                    .then(|| &line[hashes..])
                    .filter(|tail| tail.starts_with(whitespace))
            };
            let line = match without_marker {
                Some(tail) => tail.trim_start_matches(whitespace).to_owned(),
                None => line,
            };
            (!line.is_empty()).then_some(line)
        })
        .collect()
}

pub fn message_text(content: &Value) -> String {
    content.as_str().map_or_else(
        || {
            content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| {
                    (part["type"] == "text")
                        .then(|| part["text"].as_str())
                        .flatten()
                })
                .collect::<Vec<_>>()
                .join("\n")
        },
        str::to_owned,
    )
}
