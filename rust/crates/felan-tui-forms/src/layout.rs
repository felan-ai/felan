use felan_ext_ask_user::AskUserOption;

use crate::preferences::js_whitespace;

pub(crate) const COMMENT_LABEL: &str = "Add extra context after selection";

#[derive(Debug, PartialEq, Eq)]
pub struct AnnotatedRow {
    pub line: String,
    pub selected: bool,
}

pub struct SingleSelectRows<I> {
    pub options: I,
    /// An index in options followed by the comment and freeform actions, if enabled.
    pub selected_index: usize,
    pub width: usize,
    pub allow_freeform: bool,
    pub allow_comment: bool,
    pub comment_enabled: bool,
    pub max_rows: Option<usize>,
    pub hide_descriptions: bool,
}

pub fn render_single_select_rows<'a>(
    params: SingleSelectRows<impl IntoIterator<Item = &'a AskUserOption>>,
) -> Vec<AnnotatedRow> {
    let width = params.width.max(12);
    let pointer = |index| {
        if index == params.selected_index {
            '→'
        } else {
            ' '
        }
    };
    let mut blocks: Vec<_> = params
        .options
        .into_iter()
        .enumerate()
        .map(|(index, option)| {
            let prefix = format!("{} {}. ", pointer(index), index + 1);
            let mut block = prefixed(&option.title, &prefix, width);
            if !params.hide_descriptions
                && let Some(description) = option.description.as_deref().filter(|s| !s.is_empty())
            {
                block.extend(prefixed(description, "      ", width));
            }
            block
        })
        .collect();
    if params.allow_comment {
        let check = if params.comment_enabled {
            "[✓]"
        } else {
            "[ ]"
        };
        blocks.push(prefixed(
            &format!("{check} {COMMENT_LABEL}"),
            &format!("{}   ", pointer(blocks.len())),
            width,
        ));
    }
    if params.allow_freeform {
        blocks.push(prefixed(
            "Type something. — Enter a custom response",
            &format!("{}   ", pointer(blocks.len())),
            width,
        ));
    }
    let len = blocks.len();
    let window = block_window(&blocks, params.selected_index, params.max_rows.unwrap_or(0));
    let mut output: Vec<_> = blocks
        .into_iter()
        .enumerate()
        .skip(window.range.start)
        .take(window.range.len())
        .flat_map(|(index, block)| {
            block
                .into_iter()
                .take(window.limit)
                .map(move |line| AnnotatedRow {
                    line,
                    selected: window.clipped || index == params.selected_index,
                })
        })
        .collect();
    if window.indicator {
        output.push(AnnotatedRow {
            line: format!("  ({}/{len})", params.selected_index.saturating_add(1)),
            selected: false,
        });
    }
    output
}

pub(crate) struct BlockWindow {
    pub range: std::ops::Range<usize>,
    pub limit: usize,
    pub clipped: bool,
    pub indicator: bool,
}

pub(crate) fn block_window<T>(
    blocks: &[Vec<T>],
    selected_index: usize,
    max_rows: usize,
) -> BlockWindow {
    if max_rows == 0 || blocks.iter().map(Vec::len).sum::<usize>() <= max_rows {
        return BlockWindow {
            range: 0..blocks.len(),
            limit: usize::MAX,
            clipped: false,
            indicator: false,
        };
    }
    let selected = if selected_index < blocks.len() {
        selected_index
    } else {
        0
    };
    let available = max_rows.saturating_sub(1).max(1);
    let mut used = blocks[selected].len();
    let mut start = selected;
    let mut end = selected + 1;
    let clipped = used >= available;
    if !clipped {
        loop {
            if end < blocks.len() && used + blocks[end].len() <= available {
                used += blocks[end].len();
                end += 1;
            } else if start > 0 && used + blocks[start - 1].len() <= available {
                start -= 1;
                used += blocks[start].len();
            } else {
                break;
            }
        }
    }
    BlockWindow {
        range: start..end,
        limit: available,
        clipped,
        indicator: max_rows > 1,
    }
}

fn prefixed(text: &str, prefix: &str, width: usize) -> Vec<String> {
    let prefix_len = prefix.encode_utf16().count();
    let indent = " ".repeat(prefix_len);
    wrap_text(text, width.saturating_sub(prefix_len).max(8))
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            let mut row = format!("{}{line}", if i == 0 { prefix } else { &indent });
            row.truncate(row.trim_end_matches(js_whitespace).len());
            row
        })
        .collect()
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let mut output = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for word in text.split(js_whitespace).filter(|word| !word.is_empty()) {
        let len = word.encode_utf16().count();
        if used > 0 && used + len < width {
            current.push(' ');
            current.push_str(word);
            used += len + 1;
            continue;
        }
        if used > 0 {
            output.push(std::mem::take(&mut current));
        }
        if len <= width {
            current.push_str(word);
            used = len;
            continue;
        }
        used = 0;
        for chunk in word.encode_utf16().collect::<Vec<_>>().chunks(width) {
            let chunk_text = String::from_utf16_lossy(chunk);
            if chunk.len() == width {
                output.push(chunk_text);
            } else {
                current = chunk_text;
                used = chunk.len();
            }
        }
    }
    if used > 0 || output.is_empty() {
        output.push(current);
    }
    output
}
