use std::borrow::Cow;

use serde_json::{Map, Value};

use crate::runtime::path::{is_runtime_path_under_root, join_runtime_path, normalize_runtime_path};

use super::source::{detect_language, filter_source, smart_truncate};
use super::text::{rx, trim, utf16_len};
use super::{Config, Options, State, count_lines};

const BANNER_PREFIX: &str = "[RTK compacted output:";
const ANCHOR_MARKER: &str = "[RTK anchor-safe truncate: remaining anchored read lines omitted to preserve complete anchors]";

fn is_skill(path: &str, options: &Options<'_>) -> bool {
    if trim(path).is_empty() {
        return false;
    }
    let resolved = normalize_runtime_path(path, options.cwd);
    [
        join_runtime_path(options.agent_dir, "skills"),
        join_runtime_path(options.cwd, ".pi/skills"),
    ]
    .iter()
    .any(|root| is_runtime_path_under_root(&resolved, root, options.cwd))
        || resolved.contains("/.agents/skills/")
}

fn read_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('\n').map(|line| {
        line.strip_suffix('\n')
            .map_or(line, |line| line.strip_suffix('\r').unwrap_or(line))
    })
}

#[derive(Clone, Copy)]
struct AnchorLine<'a> {
    text: &'a str,
    content: &'a str,
}

fn parse_anchor(line: &str) -> Option<(u64, AnchorLine<'_>)> {
    for pattern in [
        rx!(
            r"^\s*(?:>>>|>>|[>+*\-]+)?\s*(\d+)\s*#\s*[A-Za-z0-9_-]{2,32}:([^\r\n\u{2028}\u{2029}]*)$"
        ),
        rx!(
            r"^\s*(?:>>>|>>|[>+*\-]+)?\s*(\d+)\s*:\s*[A-Za-z0-9_-]{1,32}\|([^\r\n\u{2028}\u{2029}]*)$"
        ),
        rx!(r"^\s*(?:>>>|>>|[>+*\-]+)?\s*(\d+)[a-z]{2}\|([^\r\n\u{2028}\u{2029}]*)$"),
    ] {
        if let Some(m) = pattern.captures(line)
            && let Ok(number @ 1..=9_007_199_254_740_991) = m[1].parse::<u64>()
        {
            return Some((
                number,
                AnchorLine {
                    text: line,
                    content: m.get(2)?.as_str(),
                },
            ));
        }
    }
    None
}

fn looks_anchored(text: &str) -> bool {
    let mut relevant = 0;
    let mut matched = 0;
    let mut previous = None;
    let mut increasing = false;
    let informational = rx!(
        r"^\s*(?:$|</?file>|\.{3}|\[[^\]]+\]|Read\s+[^\r\n\u{2028}\u{2029}]+:\s+\d+\s+lines\b)"
    );
    for line in read_lines(text).take(200) {
        if !informational.is_match(line) {
            relevant += 1;
        }
        if let Some((number, _)) = parse_anchor(line) {
            matched += 1;
            increasing |= previous.is_some_and(|last| number > last);
            previous = Some(number);
        }
    }
    matched >= 2 && increasing && matched * 2 >= relevant
}

fn source_filter_needed(text: &str, config: &Config) -> bool {
    config.source_code_filtering_enabled
        && config.source_filtering != "none"
        && ((config.smart_truncate && count_lines(text) > config.smart_truncate_max_lines)
            || (config.truncate && utf16_len(text) > config.truncate_max_chars))
}

enum ReadLine<'a> {
    Anchor(AnchorLine<'a>),
    Synthetic(String),
}

impl ReadLine<'_> {
    fn text(&self) -> &str {
        match self {
            Self::Anchor(line) => line.text,
            Self::Synthetic(text) => text,
        }
    }

    fn content(&self) -> &str {
        match self {
            Self::Anchor(line) => line.content,
            Self::Synthetic(text) => text,
        }
    }
}

fn remap_transform(lines: &mut Vec<ReadLine<'_>>, transform: impl FnOnce(&str) -> String) -> bool {
    let source = lines
        .iter()
        .map(ReadLine::content)
        .collect::<Vec<_>>()
        .join("\n");
    let transformed = transform(&source);
    let mut search_start = 0;
    let mut mapping = Vec::new();
    for line in read_lines(&transformed) {
        if let Some(offset) = lines[search_start..]
            .iter()
            .position(|source| source.content() == line)
        {
            let index = search_start + offset;
            search_start = index + 1;
            mapping.push((Some(index), line));
        } else {
            mapping.push((None, line));
        }
    }
    let texts = mapping
        .iter()
        .map(|(index, line)| index.map_or(*line, |index| lines[index].text()));
    let equal = (lines.is_empty() && mapping.len() == 1 && texts.clone().next() == Some(""))
        || (mapping.is_empty() && lines.len() == 1 && lines[0].text().is_empty())
        || texts.eq(lines.iter().map(ReadLine::text));
    if equal {
        return false;
    }
    let mut original = std::mem::take(lines).into_iter();
    let mut start = 0;
    for (index, line) in mapping {
        if let Some(index) = index {
            if let Some(line) = original.nth(index - start) {
                lines.push(line);
            }
            start = index + 1;
        } else {
            lines.push(ReadLine::Synthetic(line.to_owned()));
        }
    }
    true
}

fn joined_length<'a>(lines: impl Iterator<Item = &'a str>) -> usize {
    let mut count = 0usize;
    let mut len = 0;
    for line in lines {
        len += utf16_len(line);
        count += 1;
    }
    len + count.saturating_sub(1)
}

fn render_length<'a>(lines: impl Iterator<Item = &'a str>, trailing: bool) -> usize {
    let len = joined_length(lines);
    len + usize::from(trailing && len > 0)
}

fn truncate_anchors(lines: &mut Vec<ReadLine<'_>>, max_chars: usize) -> bool {
    if joined_length(lines.iter().map(ReadLine::text)) <= max_chars {
        return false;
    }
    let mut total = 0;
    for (index, line) in lines.iter().enumerate() {
        let next = total + usize::from(index > 0) + utf16_len(line.text());
        let marker_len = if index + 1 < lines.len() {
            usize::from(next > 0) + ANCHOR_MARKER.len()
        } else {
            0
        };
        if next + marker_len > max_chars {
            if index + 1 == lines.len() && line.text() == ANCHOR_MARKER {
                return false;
            }
            lines.truncate(index);
            lines.push(ReadLine::Synthetic(ANCHOR_MARKER.into()));
            return true;
        }
        total = next;
    }
    false
}

fn compact_anchors(state: &mut State<'_>, file_path: &str, config: &Config) {
    let text = &state.text;
    let trailing = text.ends_with('\n');
    let lines = read_lines(text).collect::<Vec<_>>();
    let mut parsed = lines
        .iter()
        .map(|line| parse_anchor(line).map(|(_, anchor)| anchor))
        .collect::<Vec<_>>();
    let (Some(first), Some(last)) = (
        parsed.iter().position(Option::is_some),
        parsed.iter().rposition(Option::is_some),
    ) else {
        return;
    };
    let Some(mut anchors) = parsed
        .drain(first..=last)
        .map(|line| line.map(ReadLine::Anchor))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let (prefix, suffix) = (&lines[..first], &lines[last + 1..]);
    if source_filter_needed(text, config)
        && remap_transform(&mut anchors, |source| {
            filter_source(source, detect_language(file_path), &config.source_filtering).into_owned()
        })
    {
        state
            .techniques
            .push(format!("source:{}", config.source_filtering));
    }
    if config.smart_truncate
        && anchors.len() > config.smart_truncate_max_lines
        && remap_transform(&mut anchors, |source| {
            smart_truncate(source, config.smart_truncate_max_lines).into_owned()
        })
    {
        state.techniques.push("smart-truncate".into());
    }
    if config.truncate
        && render_length(
            prefix
                .iter()
                .copied()
                .chain(anchors.iter().map(ReadLine::text))
                .chain(suffix.iter().copied()),
            trailing,
        ) > config.truncate_max_chars
    {
        let overhead = render_length(prefix.iter().chain(suffix).copied(), trailing);
        let max_chars = config.truncate_max_chars.saturating_sub(overhead).max(1);
        if truncate_anchors(&mut anchors, max_chars) {
            state.techniques.push("truncate".into());
        }
    }
    let mut result = prefix
        .iter()
        .copied()
        .chain(anchors.iter().map(ReadLine::text))
        .chain(suffix.iter().copied())
        .collect::<Vec<_>>()
        .join("\n");
    if trailing && !result.is_empty() {
        result.push('\n');
    }
    if result != state.text {
        state.text = Cow::Owned(result);
    }
}

pub(super) fn compact_read<'a>(
    text: &'a str,
    input: &Map<String, Value>,
    config: &Config,
    options: &Options<'_>,
) -> State<'a> {
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let exact = !config.read_compaction
        || input.contains_key("offset")
        || input.contains_key("limit")
        || (config.preserve_exact_skill_reads && is_skill(path, options))
        || count_lines(text) <= 80;
    let mut state = State::new(text, !exact && config.strip_ansi);
    if exact {
        return state;
    }
    if looks_anchored(&state.text) {
        compact_anchors(&mut state, path, config);
    } else {
        if source_filter_needed(text, config) {
            let filtered =
                filter_source(&state.text, detect_language(path), &config.source_filtering);
            if filtered != state.text {
                state.text = Cow::Owned(filtered.into_owned());
                state
                    .techniques
                    .push(format!("source:{}", config.source_filtering));
            }
        }
        if config.smart_truncate {
            let truncated = smart_truncate(&state.text, config.smart_truncate_max_lines);
            if truncated != state.text {
                state.text = Cow::Owned(truncated.into_owned());
                state.techniques.push("smart-truncate".into());
            }
        }
        state.truncate(config);
    }
    if !state.techniques.is_empty() && !state.text.starts_with(BANNER_PREFIX) {
        state.text = Cow::Owned(format!(
            "{BANNER_PREFIX} {}]\n{}",
            state.techniques.join(", "),
            state.text
        ));
    }
    state
}
