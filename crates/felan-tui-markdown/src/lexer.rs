use std::{borrow::Cow, collections::HashMap};

mod block;
mod inline;
mod math;
mod rules;

pub(crate) struct Document {
    pub(crate) blocks: Vec<Block>,
    pub(crate) has_definitions: bool,
}

pub(crate) struct Block {
    pub(crate) raw: String,
    pub(crate) kind: BlockKind,
}

pub(crate) enum BlockKind {
    Space,
    Heading { level: usize, content: Content },
    Paragraph(Content),
    Text(Content),
    Math { text: String, pending: bool },
    Code { text: String, lang: Option<String> },
    List(List),
    Table(Table),
    Quote(Vec<Block>),
    Rule,
    Html,
    Definition,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockType {
    Space,
    Heading,
    Paragraph,
    Text,
    Math,
    Code,
    List,
    Table,
    Quote,
    Rule,
    Html,
    Definition,
}

impl Block {
    pub(crate) fn tag(&self) -> BlockType {
        match self.kind {
            BlockKind::Space => BlockType::Space,
            BlockKind::Heading { .. } => BlockType::Heading,
            BlockKind::Paragraph(_) => BlockType::Paragraph,
            BlockKind::Text(_) => BlockType::Text,
            BlockKind::Math { .. } => BlockType::Math,
            BlockKind::Code { .. } => BlockType::Code,
            BlockKind::List(_) => BlockType::List,
            BlockKind::Table(_) => BlockType::Table,
            BlockKind::Quote(_) => BlockType::Quote,
            BlockKind::Rule => BlockType::Rule,
            BlockKind::Html => BlockType::Html,
            BlockKind::Definition => BlockType::Definition,
        }
    }

    fn new(raw: &str, kind: BlockKind) -> Self {
        Self {
            raw: raw.into(),
            kind,
        }
    }

    fn prose(&mut self) -> Option<&mut Content> {
        match &mut self.kind {
            BlockKind::Paragraph(c) | BlockKind::Text(c) => Some(c),
            _ => None,
        }
    }
}

pub(crate) struct Content {
    source: String,
    pub(crate) tokens: Vec<Inline>,
}

impl Content {
    fn new(source: &str) -> Self {
        Self {
            source: source.into(),
            tokens: Vec::new(),
        }
    }
}

pub(crate) struct List {
    pub(crate) start: Option<usize>,
    pub(crate) loose: bool,
    pub(crate) items: Vec<ListItem>,
}

pub(crate) struct ListItem {
    pub(crate) marker: Option<String>,
    pub(crate) task: Option<bool>,
    pub(crate) blocks: Vec<Block>,
}

pub(crate) struct Table {
    pub(crate) header: Vec<Content>,
    pub(crate) rows: Vec<Vec<Content>>,
}

pub(crate) struct Inline {
    pub(crate) raw: String,
    pub(crate) kind: InlineKind,
}

pub(crate) enum InlineKind {
    Text,
    Escape,
    Code(String),
    Html,
    Break,
    Emphasis(Vec<Inline>),
    Strong(Vec<Inline>),
    Delete(Vec<Inline>),
    Link {
        text: String,
        href: String,
        content: Vec<Inline>,
    },
    Image(String),
    Math {
        text: String,
        pending: bool,
    },
}

impl Inline {
    fn new(raw: &str, kind: InlineKind) -> Self {
        Self {
            raw: raw.into(),
            kind,
        }
    }
}

const MAX_NESTING: usize = 128;

struct Lexer {
    definitions: HashMap<String, String>,
    extensions: bool,
    in_link: bool,
    link_emitted: bool,
    depth: usize,
}

pub(crate) fn lex(source: &str, extensions: bool) -> Document {
    let mut lexer = Lexer {
        definitions: HashMap::new(),
        extensions,
        in_link: false,
        link_emitted: false,
        depth: 0,
    };
    let mut blocks = lexer.blocks(source, true);
    if extensions {
        lexer.fill_inline(&mut blocks);
    }
    Document {
        blocks,
        has_definitions: !lexer.definitions.is_empty(),
    }
}

pub(crate) fn prepare(blocks: &mut Vec<Block>) {
    trim_partial_fence(blocks);
    remove_comments(blocks);
}

fn trim_partial_fence(blocks: &mut [Block]) {
    let Some(last) = blocks.last_mut() else {
        return;
    };
    match &mut last.kind {
        BlockKind::List(list) => {
            if let Some(item) = list.items.last_mut() {
                trim_partial_fence(&mut item.blocks);
            }
        }
        BlockKind::Quote(children) => trim_partial_fence(children),
        BlockKind::Code { text, .. } => {
            let Some(marker @ (b'`' | b'~')) = last.raw.as_bytes().first() else {
                return;
            };
            let opener_len = last.raw.bytes().take_while(|b| b == marker).count();
            let last_line = last.raw.rsplit('\n').next().unwrap_or_default();
            if opener_len >= 3
                && !last_line.is_empty()
                && last_line.len() < opener_len
                && last_line.bytes().all(|b| b == *marker)
            {
                let mut end = text.len().saturating_sub(last_line.len());
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.truncate(end);
                if text.ends_with('\n') {
                    text.pop();
                }
            }
        }
        _ => {}
    }
}

fn remove_comments(blocks: &mut Vec<Block>) {
    let mut i = blocks.len();
    while i > 0 {
        i -= 1;
        let Block { raw, kind } = &mut blocks[i];
        match kind {
            BlockKind::List(list) => {
                for item in &mut list.items {
                    remove_comments(&mut item.blocks);
                }
            }
            BlockKind::Quote(children) => remove_comments(children),
            BlockKind::Html if trim(&strip_comments(raw)).is_empty() => {
                blocks.remove(i);
                let previous_is_space = i > 0 && blocks[i - 1].tag() == BlockType::Space;
                if blocks.get(i).is_some_and(|b| b.tag() == BlockType::Space)
                    && (i == 0 || previous_is_space)
                {
                    blocks.remove(i);
                } else if i == blocks.len() && previous_is_space {
                    i -= 1;
                    blocks.remove(i);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn strip_comments(text: &str) -> Cow<'_, str> {
    let Some(first) = text.find("<!--") else {
        return text.into();
    };
    let mut result = String::with_capacity(text.len());
    result.push_str(&text[..first]);
    let mut rest = &text[first..];
    while let Some(end) = rest.find("-->") {
        rest = &rest[end + 3..];
        if let Some(start) = rest.find("<!--") {
            result.push_str(&rest[..start]);
            rest = &rest[start..];
        } else {
            result.push_str(rest);
            break;
        }
    }
    result.into()
}

pub(crate) fn whitespace(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn trim(text: &str) -> &str {
    text.trim_matches(whitespace)
}

pub(crate) fn normalize(source: &str) -> Cow<'_, str> {
    if !source.contains(['\t', '\r']) {
        return source.into();
    }
    let mut result = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\t' => result.push_str("   "),
            '\r' => {
                result.push('\n');
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            c => result.push(c),
        }
    }
    result.into()
}

fn unescape(source: &str) -> Cow<'_, str> {
    if !source.contains('\\') {
        return source.into();
    }
    rules::INLINE_ANY_PUNCTUATION.replace(source, |m, s| s.push_str(m.at(1)))
}
