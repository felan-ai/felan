use std::{borrow::Cow, sync::LazyLock};

use super::{
    Block, BlockKind, BlockType, Content, Lexer, List, ListItem, MAX_NESTING, Table, math,
    rules::*, trim, unescape, whitespace,
};

impl Lexer {
    pub(super) fn blocks(&mut self, source: &str, top: bool) -> Vec<Block> {
        let mut blocks = Vec::new();
        self.extend_blocks(&mut blocks, source, top, false);
        blocks
    }

    fn extend_blocks(
        &mut self,
        blocks: &mut Vec<Block>,
        mut source: &str,
        mut top: bool,
        mut clipped: bool,
    ) {
        let source_length = source.len();
        let math_starts = if self.extensions {
            math::BlockStarts::new(source)
        } else {
            math::BlockStarts::default()
        };
        while !source.is_empty() {
            if self.extensions
                && let Some((raw, text, pending)) = math::block(source)
            {
                blocks.push(Block::new(
                    raw,
                    BlockKind::Math {
                        text: text.into(),
                        pending,
                    },
                ));
                source = &source[raw.len()..];
                continue;
            }
            if let Some(c) = BLOCK_NEWLINE
                .captures(source)
                .filter(|c| !c.at(0).is_empty())
            {
                let raw = c.at(0);
                source = &source[raw.len()..];
                if raw.len() == 1
                    && let Some(last) = blocks.last_mut()
                {
                    last.raw.push_str(raw);
                } else {
                    blocks.push(Block::new(raw, BlockKind::Space));
                }
                continue;
            }
            // The renderer expands tabs before it lexes. A caller of the plain lexer does not, and there
            // a tab after at most three spaces indents a code block too.
            let indent = source.len() - source.trim_start_matches(' ').len();
            if (indent >= 4 || source.as_bytes().get(indent) == Some(&b'\t'))
                && let Some(c) = BLOCK_CODE.captures(source)
            {
                let raw = trim_trailing_blank_lines(c.at(0));
                let text = OTHER_CODE_REMOVE_INDENT.replace(raw, |_, _| {});
                if !append_prose(blocks, raw, &text, None) {
                    blocks.push(Block::new(
                        raw,
                        BlockKind::Code {
                            text: text.into_owned(),
                            lang: None,
                        },
                    ));
                }
                source = &source[raw.len()..];
                continue;
            }
            let head = source.trim_start_matches(' ');
            let at = head.as_bytes().first().copied();
            let block = match at {
                Some(b'`' | b'~') => fences(source),
                Some(b'#') => heading(source),
                Some(b'*' | b'_' | b'-') => BLOCK_HR
                    .captures(source)
                    .map(|c| Block::new(c.at(0).trim_end_matches('\n'), BlockKind::Rule)),
                Some(b'>') => self.quote(source),
                _ => None,
            };
            if let Some(block) = block {
                let consumed = block.raw.len();
                if source.is_char_boundary(consumed) && consumed != 0 {
                    source = &source[consumed..];
                    blocks.push(block);
                    continue;
                }
            }
            if matches!(at, Some(b'-' | b'+' | b'*' | b'0'..=b'9'))
                && let Some(block) = self.list(source)
            {
                source = &source[block.raw.len()..];
                blocks.push(block);
                top = true;
                continue;
            }
            if at == Some(b'<')
                && let Some(c) = BLOCK_HTML.captures(source)
            {
                let raw = trim_trailing_blank_lines(c.at(0));
                blocks.push(Block::new(raw, BlockKind::Html));
                source = &source[raw.len()..];
                continue;
            }
            if at == Some(b'[')
                && let Some(c) = BLOCK_DEF.captures(source)
            {
                let raw = c.at(0).trim_end_matches('\n');
                source = &source[raw.len()..];
                if !append_prose(blocks, raw, raw, None) {
                    let label = normalize_label(c.at(1));
                    if let std::collections::hash_map::Entry::Vacant(entry) =
                        self.definitions.entry(label)
                    {
                        let href = c.at(2);
                        let href = href
                            .strip_prefix('<')
                            .and_then(|h| h.strip_suffix('>'))
                            .unwrap_or(href);
                        entry.insert(unescape(href).into_owned());
                        blocks.push(Block::new(raw, BlockKind::Definition));
                    }
                }
                continue;
            }
            if source.contains('\n') {
                if let Some(block) = table(source) {
                    source = &source[block.raw.len()..];
                    blocks.push(block);
                    continue;
                }
                if let Some(c) = BLOCK_LHEADING.captures(source) {
                    let raw = c.at(0).trim_end_matches('\n');
                    source = &source[raw.len()..];
                    let level = if c.at(2).starts_with('=') { 1 } else { 2 };
                    blocks.push(Block::new(
                        raw,
                        BlockKind::Heading {
                            level,
                            content: Content::new(trim(c.at(1))),
                        },
                    ));
                    continue;
                }
            }
            let cut = if self.extensions {
                math_starts
                    .after_first(source, source_length - source.len())
                    .unwrap_or(source.len())
            } else {
                source.len()
            };
            if top && let Some(c) = BLOCK_PARAGRAPH.captures(&source[..cut]) {
                let raw = c.at(0);
                let text = c.at(1).strip_suffix('\n').unwrap_or(c.at(1));
                if !clipped || !append_prose(blocks, raw, text, Some(BlockType::Paragraph)) {
                    blocks.push(Block::new(raw, BlockKind::Paragraph(Content::new(text))));
                }
                clipped = cut != source.len();
                source = &source[raw.len()..];
                continue;
            }
            let raw = BLOCK_TEXT
                .captures(source)
                .map_or_else(|| first_line(source), |c| c.at(0));
            if raw.is_empty() {
                break;
            }
            if !append_prose(blocks, raw, raw, Some(BlockType::Text)) {
                blocks.push(Block::new(raw, BlockKind::Text(Content::new(raw))));
            }
            source = &source[raw.len()..];
        }
    }

    pub(super) fn fill_inline(&mut self, blocks: &mut [Block]) {
        for block in blocks {
            match &mut block.kind {
                BlockKind::Quote(children) => self.fill_inline(children),
                BlockKind::List(list) => {
                    for item in &mut list.items {
                        self.fill_inline(&mut item.blocks);
                    }
                }
                BlockKind::Table(table) => {
                    for content in table
                        .header
                        .iter_mut()
                        .chain(table.rows.iter_mut().flatten())
                    {
                        self.fill(content);
                    }
                }
                BlockKind::Heading { content, .. }
                | BlockKind::Paragraph(content)
                | BlockKind::Text(content) => self.fill(content),
                _ => {}
            }
        }
    }

    fn fill(&mut self, content: &mut Content) {
        content.tokens = self.inline(&std::mem::take(&mut content.source));
    }

    fn quote(&mut self, source: &str) -> Option<Block> {
        if self.depth >= MAX_NESTING {
            return None;
        }
        self.depth += 1;
        let result = self.quote_inner(source);
        self.depth -= 1;
        result
    }

    fn quote_inner(&mut self, source: &str) -> Option<Block> {
        let c = BLOCK_BLOCKQUOTE.captures(source)?;
        let all = c.at(0).trim_end_matches('\n');
        let mut remaining = Cow::Borrowed(all);
        let mut raw = String::new();
        let mut blocks: Vec<Block> = Vec::new();
        while !remaining.is_empty() {
            let mut quoted = false;
            let mut length = 0;
            for line in remaining.split_inclusive('\n') {
                if bounded_indent(line, 3).is_some_and(|s| s.starts_with('>')) {
                    quoted = true;
                } else if quoted {
                    break;
                }
                length += line.len();
            }
            let (current, rest) = remaining.split_at(length);
            let current = current.strip_suffix('\n').unwrap_or(current);
            let padded = OTHER_BLOCKQUOTE_SETEXT_REPLACE.replace(current, |m, s| {
                s.push_str("\n    ");
                s.push_str(m.at(1));
            });
            let inner = OTHER_BLOCKQUOTE_SETEXT_REPLACE2.replace(&padded, |_, _| {});
            if !raw.is_empty() {
                raw.push('\n');
            }
            raw.push_str(current);
            self.extend_blocks(&mut blocks, &inner, true, true);
            if rest.is_empty() {
                break;
            }
            match blocks.last_mut() {
                Some(last) if last.tag() == BlockType::Code => break,
                Some(last) if last.tag() == BlockType::Quote => {
                    let continuation = OTHER_BLOCKQUOTE_SETEXT_REPLACE2.replace(rest, |_, _| {});
                    if let Some(child) = self.quote(&format!("{}\n{continuation}", last.raw)) {
                        *last = child;
                    }
                    raw.push('\n');
                    raw.push_str(rest);
                    break;
                }
                Some(last) if last.tag() == BlockType::List => {
                    let new_source = format!("{}\n{rest}", last.raw);
                    let Some(child) = self.list(&new_source) else {
                        break;
                    };
                    let child_len = child.raw.len();
                    if child_len <= last.raw.len() {
                        break;
                    }
                    let truncate_at = raw.len().saturating_sub(last.raw.len());
                    if !raw.is_char_boundary(truncate_at) {
                        break;
                    }
                    raw.truncate(truncate_at);
                    raw.push_str(&child.raw);
                    *last = child;
                    remaining = Cow::Owned(new_source[child_len..].to_string());
                }
                _ => {
                    remaining = match remaining {
                        Cow::Borrowed(s) => Cow::Borrowed(&s[length..]),
                        Cow::Owned(mut s) => {
                            s.drain(..length);
                            Cow::Owned(s)
                        }
                    };
                }
            }
        }
        Some(Block {
            raw,
            kind: BlockKind::Quote(blocks),
        })
    }

    fn list(&mut self, source: &str) -> Option<Block> {
        if self.depth >= MAX_NESTING {
            return None;
        }
        self.depth += 1;
        let result = self.list_inner(source);
        self.depth -= 1;
        result
    }

    fn list_inner(&mut self, source: &str) -> Option<Block> {
        let cap = BLOCK_LIST.captures(source)?;
        let start_marker = cap.at(1).trim_start_matches(' ');
        let marker = *start_marker.as_bytes().last()?;
        let ordered = start_marker.len() > 1;
        let start = ordered.then(|| {
            start_marker[..start_marker.len() - 1]
                .parse()
                .expect("List marker is numeric")
        });
        let mut remaining = source;
        let mut raw = String::new();
        let mut items = Vec::new();
        let mut loose = false;
        let mut prior_blank = false;
        while let Some(cap) = BLOCK_LIST.captures(remaining) {
            let prefix = cap.at(1);
            let actual = prefix.trim_start_matches(' ');
            if (actual.len() > 1) != ordered
                || actual.as_bytes().last() != Some(&marker)
                || BLOCK_HR.matches(remaining)
            {
                break;
            }
            let mut item_raw = cap.at(0).to_string();
            remaining = &remaining[cap.at(0).len()..];
            let mut line = cap.at(2);
            let mut blank = trim(line).is_empty();
            let leading = line.len() - line.trim_start_matches(' ').len();
            let line_indent = if leading > 4 { 1 } else { leading };
            let indent = prefix.len() + if blank { 1 } else { line_indent };
            let interruption_indent = indent.saturating_sub(1).min(3);
            let mut contents = if blank {
                String::new()
            } else {
                line[line_indent..].to_string()
            };
            let next_line = first_line(remaining);
            if blank && next_line.bytes().all(|b| matches!(b, b' ' | b'\t')) {
                item_raw.push_str(next_line);
                item_raw.push('\n');
                remaining = remaining.get(next_line.len() + 1..).unwrap_or_default();
            } else {
                while !remaining.is_empty() {
                    let next = first_line(remaining);
                    if list_boundary(next, interruption_indent) {
                        break;
                    }
                    let next_blank = trim(next).is_empty();
                    let leading = next.len() - next.trim_start_matches(' ').len();
                    let dedented = after_indent(next, indent);
                    if next_blank || leading >= indent {
                        contents.push('\n');
                        contents.push_str(dedented);
                    } else {
                        if blank
                            || line.starts_with("    ")
                            || previous_boundary(line, interruption_indent)
                        {
                            break;
                        }
                        contents.push('\n');
                        contents.push_str(next);
                    }
                    blank = next_blank;
                    line = dedented;
                    item_raw.push_str(next);
                    item_raw.push('\n');
                    remaining = remaining.get(next.len() + 1..).unwrap_or_default();
                }
            }
            if !loose {
                if prior_blank {
                    loose = true;
                } else if OTHER_DOUBLE_BLANK_LINE.matches(&item_raw) {
                    prior_blank = true;
                }
            }
            raw.push_str(&item_raw);
            items.push((actual.to_string(), item_raw, contents));
        }
        let (_, last_raw, last_contents) = items.last_mut()?;
        last_raw.truncate(last_raw.trim_end_matches(whitespace).len());
        last_contents.truncate(last_contents.trim_end_matches(whitespace).len());
        raw.truncate(raw.trim_end_matches(whitespace).len());
        let mut items: Vec<_> = items
            .into_iter()
            .map(|(marker, raw, contents)| {
                let mut blocks = self.blocks(&contents, false);
                if !loose {
                    loose = blocks
                        .iter()
                        .any(|b| b.tag() == BlockType::Space && OTHER_ANY_LINE.matches(&b.raw));
                }
                let task = if OTHER_LIST_IS_TASK.matches(&contents)
                    && let Some(first) = blocks.first_mut()
                    && let Some(prose) = first.prose()
                {
                    prose.source = OTHER_LIST_REPLACE_TASK
                        .replace(&prose.source, |_, _| {})
                        .into_owned();
                    first.raw = OTHER_LIST_REPLACE_TASK
                        .replace(&first.raw, |_, _| {})
                        .into_owned();
                    OTHER_LIST_TASK_CHECKBOX
                        .captures(&raw)
                        .map(|m| m.at(0) != "[ ]")
                } else {
                    None
                };
                let marker = if !ordered
                    || raw.trim_start_matches(' ')[marker.len()..].starts_with([' ', '\t'])
                {
                    Some(marker)
                } else {
                    None
                };
                ListItem {
                    marker,
                    task,
                    blocks,
                }
            })
            .collect();
        if loose {
            for item in &mut items {
                for block in &mut item.blocks {
                    if let BlockKind::Text(content) = &mut block.kind {
                        let content = std::mem::replace(content, Content::new(""));
                        block.kind = BlockKind::Paragraph(content);
                    }
                }
            }
        }
        Some(Block {
            raw,
            kind: BlockKind::List(List {
                start,
                loose,
                items,
            }),
        })
    }
}

fn append_prose(blocks: &mut [Block], raw: &str, text: &str, only: Option<BlockType>) -> bool {
    let Some(last) = blocks.last_mut() else {
        return false;
    };
    if only.is_some_and(|t| t != last.tag()) {
        return false;
    }
    let Block {
        raw: last_raw,
        kind,
    } = last;
    let (BlockKind::Paragraph(content) | BlockKind::Text(content)) = kind else {
        return false;
    };
    if !last_raw.ends_with('\n') {
        last_raw.push('\n');
    }
    last_raw.push_str(raw);
    content.source.push('\n');
    content.source.push_str(text);
    true
}

fn heading(source: &str) -> Option<Block> {
    let c = BLOCK_HEADING.captures(source)?;
    let text = trim(c.at(2));
    let trailing = text.trim_end_matches('#');
    let text = if trailing.is_empty() || trailing.ends_with(' ') {
        trim(trailing)
    } else {
        text
    };
    Some(Block::new(
        c.at(0).trim_end_matches('\n'),
        BlockKind::Heading {
            level: c.at(1).len(),
            content: Content::new(text),
        },
    ))
}

fn fences(source: &str) -> Option<Block> {
    let c = BLOCK_FENCES.captures(source)?;
    let raw = c.at(0);
    let text = c.at(3);
    let text = if let Some(indent) = OTHER_INDENT_CODE_COMPENSATION.captures(raw) {
        let n = indent.at(1).encode_utf16().count();
        text.split('\n')
            .map(|line| {
                if OTHER_BEGINNING_SPACE
                    .captures(line)
                    .is_some_and(|m| m.at(0).encode_utf16().count() >= n)
                {
                    after_indent(line, n)
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        text.to_string()
    };
    let lang = c.group(2).map(|s| unescape(trim(s)).into_owned());
    Some(Block::new(raw, BlockKind::Code { text, lang }))
}

fn table(source: &str) -> Option<Block> {
    let c = BLOCK_TABLE.captures(source)?;
    let delimiter = c.at(2);
    if !delimiter.contains([':', '|']) {
        return None;
    }
    let header = cells(c.at(1), None);
    let columns = OTHER_TABLE_ALIGN_CHARS
        .replace(delimiter, |_, _| {})
        .split('|')
        .count();
    if header.len() != columns {
        return None;
    }
    let body = c.at(3);
    let rows = if trim(body).is_empty() {
        Vec::new()
    } else {
        OTHER_TABLE_ROW_BLANK_LINE
            .replace(body, |_, _| {})
            .split('\n')
            .map(|line| cells(line, Some(columns)))
            .collect()
    };
    Some(Block::new(
        c.at(0).trim_end_matches('\n'),
        BlockKind::Table(Table { header, rows }),
    ))
}

fn cells(line: &str, count: Option<usize>) -> Vec<Content> {
    let mut slices = Vec::new();
    let mut begin = 0;
    let mut escaped = false;
    for (i, b) in line.bytes().enumerate() {
        if b == b'\\' {
            escaped = !escaped;
        } else {
            if b == b'|' && !escaped {
                slices.push(&line[begin..i]);
                begin = i + 1;
            }
            escaped = false;
        }
    }
    slices.push(&line[begin..]);
    let start = usize::from(slices.first().is_some_and(|s| trim(s).is_empty()));
    let end = slices.len()
        - usize::from(slices.len() > start && trim(slices[slices.len() - 1]).is_empty());
    let mut result: Vec<_> = slices[start..end]
        .iter()
        .take(count.unwrap_or(usize::MAX))
        .map(|s| Content {
            source: trim(s).replace("\\|", "|"),
            tokens: Vec::new(),
        })
        .collect();
    if let Some(n) = count {
        result.resize_with(n, || Content::new(""));
    }
    result
}

pub(super) fn normalize_label(label: &str) -> String {
    OTHER_MULTIPLE_SPACE_GLOBAL
        .replace(&label.to_lowercase(), |_, s| s.push(' '))
        .into_owned()
}

fn bounded_indent(line: &str, max: usize) -> Option<&str> {
    let body = line.trim_start_matches(' ');
    (line.len() - body.len() <= max).then_some(body)
}

fn list_boundary(line: &str, indent: usize) -> bool {
    static HTML: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^<(?:[A-Za-z][^\n\r\x{2028}\x{2029}]*>|!--)")
            .expect("Valid HTML opener")
    });
    if let Some(body) = bounded_indent(line, indent) {
        body.starts_with("```")
            || body.starts_with("~~~")
            || body.starts_with(['#', '>'])
            || (body.starts_with('<') && HTML.is_match(body))
            || BLOCK_LIST.matches(body)
            || list_rule(body)
    } else {
        false
    }
}

fn previous_boundary(line: &str, indent: usize) -> bool {
    bounded_indent(line, indent).is_some_and(|body| {
        body.starts_with("```")
            || body.starts_with("~~~")
            || body.starts_with('#')
            || list_rule(body)
    })
}

fn list_rule(body: &str) -> bool {
    let Some(marker @ (b'-' | b'_' | b'*')) = body.as_bytes().first().copied() else {
        return false;
    };
    let mut count = 0;
    for b in body.bytes() {
        if b == marker {
            count += 1;
        } else if b != b' ' {
            return false;
        }
    }
    count >= 3
}

fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or_default()
}

fn after_indent(s: &str, indent: usize) -> &str {
    if s.as_bytes()
        .get(..indent)
        .is_some_and(|b| b.iter().all(u8::is_ascii))
    {
        return &s[indent..];
    }
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if units >= indent {
            return &s[i..];
        }
        units += c.len_utf16();
    }
    ""
}

fn trim_trailing_blank_lines(s: &str) -> &str {
    let mut lines = s.rsplit('\n');
    let mut count = 0;
    let mut end = s.len();
    for line in &mut lines {
        if line.bytes().any(|b| !matches!(b, b' ' | b'\t')) {
            break;
        }
        count += 1;
        end = end.saturating_sub(line.len() + 1);
    }
    if count > 1 { &s[..end] } else { s }
}
