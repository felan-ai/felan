mod command;
mod group;
mod read;
mod source;
mod text;

use std::borrow::Cow;

use felan_models::ContentBlock;
use serde_json::{Map, Value, json};

use crate::shapes::{
    is_command_tool, is_compaction_tool, is_interactive_or_background, js_space, read_command,
};
use command::{aggregate_test, compact_git, filter_build};
use group::{aggregate_linter, group_search};
use text::{normalize_command, truncate_head_tail, utf16_len};

#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub enabled: bool,
    pub strip_ansi: bool,
    pub read_compaction: bool,
    pub truncate: bool,
    pub truncate_max_chars: usize,
    pub source_code_filtering_enabled: bool,
    pub preserve_exact_skill_reads: bool,
    pub source_filtering: String,
    pub smart_truncate: bool,
    pub smart_truncate_max_lines: usize,
    pub aggregate_test_output: bool,
    pub filter_build_output: bool,
    pub compact_git_output: bool,
    pub aggregate_linter_output: bool,
    pub group_search_output: bool,
}

pub(crate) struct Options<'a> {
    pub cwd: &'a str,
    pub agent_dir: &'a str,
    pub command: Option<&'a str>,
    pub failed: bool,
}

pub(crate) struct Outcome {
    pub content: Vec<ContentBlock>,
    pub techniques: Vec<String>,
    pub metadata: Option<Value>,
}

pub(crate) fn strip_ansi(text: &str) -> Cow<'_, str> {
    text::strip_ansi(text)
}

pub(crate) fn compact(
    tool: &str,
    input: &Map<String, Value>,
    content: &[ContentBlock],
    config: &Config,
    options: Options<'_>,
) -> Option<Outcome> {
    if !config.enabled || !is_compaction_tool(tool) || is_interactive_or_background(tool, input) {
        return None;
    }
    let command = (is_command_tool(tool) || tool == "write_stdin")
        .then(|| normalize_command(options.command.or_else(|| read_command(tool, input))))
        .flatten();
    let mut techniques = Vec::new();
    let mut compacted: Option<Vec<ContentBlock>> = None;
    for (index, block) in content.iter().enumerate() {
        let ContentBlock::Text {
            text,
            text_signature,
        } = block
        else {
            if let Some(compacted) = &mut compacted {
                compacted.push(block.clone());
            }
            continue;
        };
        let state = match tool {
            "read" => read::compact_read(text, input, config, &options),
            "grep" => compact_grep(text, config),
            _ => compact_command(
                text,
                command.as_deref(),
                config,
                options.failed,
                tool != "bash",
            ),
        };
        for technique in state.techniques {
            if !techniques.contains(&technique) {
                techniques.push(technique);
            }
        }
        if state.text != text.as_str() {
            compacted
                .get_or_insert_with(|| {
                    let mut blocks = Vec::with_capacity(content.len());
                    blocks.extend_from_slice(&content[..index]);
                    blocks
                })
                .push(ContentBlock::Text {
                    text: state.text.into_owned(),
                    text_signature: text_signature.clone(),
                });
        } else if let Some(compacted) = &mut compacted {
            compacted.push(block.clone());
        }
    }
    let compacted = compacted?;
    let (original_chars, original_lines) = text_counts(content);
    let (compacted_chars, compacted_lines) = text_counts(&compacted);
    let truncated = techniques.iter().any(|technique| technique != "ansi");
    let metadata = json!({
        "applied": true,
        "techniques": techniques,
        "truncated": truncated,
        "originalCharCount": original_chars,
        "compactedCharCount": compacted_chars,
        "originalLineCount": original_lines,
        "compactedLineCount": compacted_lines,
    });
    Some(Outcome {
        content: compacted,
        techniques,
        metadata: Some(metadata),
    })
}

fn text_counts(blocks: &[ContentBlock]) -> (usize, usize) {
    let (mut chars, mut newlines, mut seen, mut trailing_newline) = (0, 0, false, false);
    for block in blocks {
        if let ContentBlock::Text { text, .. } = block {
            chars += usize::from(seen) + utf16_len(text);
            newlines += usize::from(seen) + text.bytes().filter(|&b| b == b'\n').count();
            trailing_newline = (seen && text.is_empty()) || text.ends_with('\n');
            seen = true;
        }
    }
    let lines = if chars == 0 {
        0
    } else {
        newlines + usize::from(!trailing_newline)
    };
    (chars, lines)
}

fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.bytes().filter(|&b| b == b'\n').count() + usize::from(!text.ends_with('\n'))
    }
}

struct State<'a> {
    text: Cow<'a, str>,
    techniques: Vec<String>,
}

impl<'a> State<'a> {
    fn new(text: &'a str, ansi: bool) -> Self {
        let stripped = if ansi {
            strip_ansi(text)
        } else {
            Cow::Borrowed(text)
        };
        let techniques = if stripped != text {
            vec!["ansi".into()]
        } else {
            Vec::new()
        };
        Self {
            text: stripped,
            techniques,
        }
    }

    fn apply(&mut self, result: Option<String>, technique: &str) {
        if let Some(result) = result.filter(|result| *result != self.text) {
            self.text = Cow::Owned(result);
            self.techniques.push(technique.into());
        }
    }

    fn truncate(&mut self, config: &Config) {
        if config.truncate && utf16_len(&self.text) > config.truncate_max_chars {
            self.text = Cow::Owned(truncate_head_tail(&self.text, config.truncate_max_chars, 1.0 / 3.0, |omitted| {
                format!("\n[RTK truncated: {omitted} characters omitted; head and tail retained]\n")
            }).0.into_owned());
            self.techniques.push("truncate".into());
        }
    }
}

fn compact_command<'a>(
    text: &'a str,
    command: Option<&str>,
    config: &Config,
    failed: bool,
    codex: bool,
) -> State<'a> {
    const MARKER: &str = "\nOutput:\n";
    let (prefix, payload) = if codex {
        text.find(MARKER)
            .map_or(("", text), |index| text.split_at(index + MARKER.len()))
    } else {
        ("", text)
    };
    let mut state = State::new(payload, config.strip_ansi);
    let complete_json = state
        .text
        .trim_start_matches(js_space)
        .starts_with(['{', '['])
        && serde_json::from_str::<Value>(&state.text).is_ok();
    if !complete_json {
        if let Some(command) = command.filter(|_| !failed) {
            for (enabled, technique, transform) in [
                (
                    config.filter_build_output,
                    "build",
                    filter_build as fn(&str, &str) -> Option<String>,
                ),
                (config.aggregate_test_output, "test", aggregate_test),
                (config.compact_git_output, "git", compact_git),
                (config.aggregate_linter_output, "linter", aggregate_linter),
            ] {
                if enabled {
                    state.apply(transform(&state.text, command), technique);
                }
            }
        }
        state.truncate(config);
    }
    if !prefix.is_empty() {
        state.text = if state.text == payload {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(format!("{prefix}{}", state.text))
        };
    }
    state
}

fn compact_grep<'a>(text: &'a str, config: &Config) -> State<'a> {
    let mut state = State::new(text, config.strip_ansi);
    if config.group_search_output {
        state.apply(group_search(&state.text, 50), "search");
    }
    state.truncate(config);
    state
}

#[cfg(test)]
mod replay;
