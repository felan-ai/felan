use std::{rc::Rc, sync::LazyLock};

use felan_tui_core::{Component, Lines, lines};
use regex::Regex;

use crate::{
    Markdown, MarkdownOptions, MarkdownTheme,
    lexer::{BlockType, lex_blocks, normalize},
};

static WHOLE_DOCUMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|\n) {0,3}(?:<(?:[!?]|(?i-u:script|pre|style|textarea)(?:[\x09-\x0D\x20\xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}>]))|\$\$|\\\[)")
        .expect("Valid whole document markers")
});
static PARTIAL_REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ {0,3}\[(?:\\(?s:.)|[^\[\]\\])*(?:\\?$|\](?::|$))")
        .expect("Valid partial reference pattern")
});

pub struct StreamingMarkdown {
    source: String,
    normalized: String,
    settled: usize,
    settled_source: usize,
    whole_document: bool,
    padding: usize,
    theme: Rc<MarkdownTheme>,
    options: MarkdownOptions,
    blocks: Vec<Markdown>,
    tail: Markdown,
    rendered: Option<(usize, Lines)>,
}

impl StreamingMarkdown {
    pub fn new(
        text: impl Into<String>,
        padding: usize,
        theme: Rc<MarkdownTheme>,
        options: MarkdownOptions,
    ) -> Self {
        let tail = Markdown::new("", padding, 0, theme.clone(), None, options.clone());
        let mut markdown = Self {
            source: String::new(),
            normalized: String::new(),
            settled: 0,
            settled_source: 0,
            whole_document: false,
            padding,
            theme,
            options,
            blocks: Vec::new(),
            tail,
            rendered: None,
        };
        markdown.set_text(text);
        markdown
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        let previous = if self.whole_document {
            self.tail.text()
        } else {
            &self.source
        };
        if text == previous {
            return;
        }
        self.rendered = None;
        let added = if let Some(added) = text.strip_prefix(previous) {
            if self.whole_document {
                self.tail.set_text(text);
                return;
            }
            if previous.ends_with('\r') {
                added.strip_prefix('\n').unwrap_or(added)
            } else {
                added
            }
        } else {
            self.blocks.clear();
            self.normalized.clear();
            self.settled = 0;
            self.settled_source = 0;
            self.whole_document = false;
            &text
        };
        let mut units = 0;
        let scan = self
            .normalized
            .char_indices()
            .rev()
            .take_while(|(_, c)| {
                units += c.len_utf16();
                units <= 16
            })
            .last()
            .map_or(self.normalized.len(), |(i, _)| i);
        self.normalized.push_str(&normalize(added));
        if WHOLE_DOCUMENT.find_at(&self.normalized, scan).is_some() {
            self.use_whole_document(text);
            return;
        }
        let pending = &self.normalized[self.settled..];
        let tokenized = lex_blocks(pending);
        if tokenized.has_definitions {
            self.use_whole_document(text);
            return;
        }
        self.source = text;
        let reconstructed = tokenized
            .blocks
            .iter()
            .try_fold(pending, |remaining, b| remaining.strip_prefix(&b.raw));
        if reconstructed != Some("") {
            self.tail.set_text(&self.source[self.settled_source..]);
            return;
        }
        let mut offset = 0;
        let mut start = 0;
        for (i, token) in tokenized.blocks.iter().enumerate() {
            if token.tag() == BlockType::Paragraph && PARTIAL_REFERENCE.is_match(&pending[offset..])
            {
                break;
            }
            offset += token.raw.len();
            if token.tag() != BlockType::Space
                || i == 0
                || i + 1 == tokenized.blocks.len()
                || !pending[offset..].contains('\n')
            {
                continue;
            }
            let source_end = self.settled_source
                + source_offset(&self.source[self.settled_source..], offset - start);
            self.blocks.push(Markdown::new(
                &self.source[self.settled_source..source_end],
                self.padding,
                0,
                self.theme.clone(),
                None,
                self.options.clone(),
            ));
            self.settled_source = source_end;
            start = offset;
        }
        self.settled += start;
        self.tail.set_text(&self.source[self.settled_source..]);
    }

    pub fn set_hyperlinks(&mut self, enabled: bool) {
        if self.options.hyperlinks != enabled {
            self.options.hyperlinks = enabled;
            self.rendered = None;
            self.tail.set_hyperlinks(enabled);
            for block in &mut self.blocks {
                block.set_hyperlinks(enabled);
            }
        }
    }

    fn use_whole_document(&mut self, text: String) {
        self.blocks.clear();
        self.source = String::new();
        self.normalized = String::new();
        self.settled = 0;
        self.settled_source = 0;
        self.whole_document = true;
        self.tail.set_text(text);
    }
}

impl Component for StreamingMarkdown {
    fn render(&mut self, width: usize) -> Lines {
        if let Some((cached_width, cached)) = &self.rendered
            && width == *cached_width
        {
            return cached.clone();
        }
        if self.blocks.is_empty() {
            return self.tail.render(width);
        }
        let mut rendered = Vec::new();
        for block in self
            .blocks
            .iter_mut()
            .chain(std::iter::once(&mut self.tail))
        {
            rendered.extend(block.render(width).iter().cloned());
        }
        let rendered = lines(rendered);
        self.rendered = Some((width, rendered.clone()));
        rendered
    }

    fn invalidate(&mut self) {
        self.rendered = None;
        for block in &mut self.blocks {
            block.invalidate();
        }
        self.tail.invalidate();
    }
}

fn source_offset(source: &str, normalized: usize) -> usize {
    let mut length = 0;
    let mut chars = source.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if length >= normalized {
            return i;
        }
        length += if c == '\t' { 3 } else { c.len_utf8() };
        if c == '\r' && chars.peek().is_some_and(|(_, c)| *c == '\n') {
            chars.next();
        }
    }
    source.len()
}
