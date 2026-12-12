use std::{borrow::Cow, cell::OnceCell, collections::HashMap, rc::Rc};

use felan_tui_core::{
    Component, Lines, lines,
    terminal_image::{hyperlink, is_image_line},
    utils::{apply_background_to_line, visible_width, wrap_text_with_ansi},
};

use crate::{
    lexer::{self, Block, BlockKind, BlockType, Inline, InlineKind, List, Table, trim, whitespace},
    render_latex,
};

pub type Style = Rc<dyn Fn(&str) -> String>;
pub type HighlightCode = Rc<dyn Fn(&str, Option<&str>) -> Vec<String>>;
pub type MarkdownTransform = Rc<dyn Fn(&str, usize) -> String>;

#[derive(Clone)]
pub struct MarkdownTheme {
    pub heading: Style,
    pub link: Style,
    pub link_url: Style,
    pub code: Style,
    pub code_block: Style,
    pub code_block_border: Style,
    pub quote: Style,
    pub quote_border: Style,
    pub hr: Style,
    pub list_bullet: Style,
    pub bold: Style,
    pub italic: Style,
    pub strikethrough: Style,
    pub underline: Style,
    pub highlight_code: Option<HighlightCode>,
    pub code_block_indent: Option<String>,
}

impl Default for MarkdownTheme {
    fn default() -> Self {
        let identity: Style = Rc::new(str::to_string);
        Self {
            heading: identity.clone(),
            link: identity.clone(),
            link_url: identity.clone(),
            code: identity.clone(),
            code_block: identity.clone(),
            code_block_border: identity.clone(),
            quote: identity.clone(),
            quote_border: identity.clone(),
            hr: identity.clone(),
            list_bullet: identity.clone(),
            bold: identity.clone(),
            italic: identity.clone(),
            strikethrough: identity.clone(),
            underline: identity,
            highlight_code: None,
            code_block_indent: None,
        }
    }
}

#[derive(Clone, Default)]
pub struct DefaultTextStyle {
    pub color: Option<Style>,
    pub bg_color: Option<Style>,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub underline: bool,
}

#[derive(Clone)]
pub struct MarkdownOptions {
    pub preserve_ordered_list_markers: bool,
    pub preserve_backslash_escapes: bool,
    pub transform: Option<MarkdownTransform>,
    pub render_latex: bool,
    pub hyperlinks: bool,
}

impl Default for MarkdownOptions {
    fn default() -> Self {
        Self {
            preserve_ordered_list_markers: false,
            preserve_backslash_escapes: false,
            transform: None,
            render_latex: true,
            hyperlinks: false,
        }
    }
}

type Highlighted = HashMap<String, HashMap<String, Vec<String>>>;

#[derive(Default)]
struct CachedBlock {
    width: Option<usize>,
    next: Option<BlockType>,
    lines: Vec<Rc<str>>,
    highlighted: Highlighted,
}

pub struct Markdown {
    text: String,
    padding_x: usize,
    padding_y: usize,
    theme: Rc<MarkdownTheme>,
    default_style: Option<DefaultTextStyle>,
    options: MarkdownOptions,
    rendered: Option<(usize, Lines)>,
    blocks: HashMap<String, CachedBlock>,
    inline_cache: lexer::InlineCache,
    default_prefix: OnceCell<String>,
}

impl Markdown {
    pub fn new(
        text: impl Into<String>,
        padding_x: usize,
        padding_y: usize,
        theme: Rc<MarkdownTheme>,
        default_style: Option<DefaultTextStyle>,
        options: MarkdownOptions,
    ) -> Self {
        Self {
            text: text.into(),
            padding_x,
            padding_y,
            theme,
            default_style,
            options,
            rendered: None,
            blocks: HashMap::new(),
            inline_cache: lexer::InlineCache::new(),
            default_prefix: OnceCell::new(),
        }
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.rendered = None;
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub fn set_hyperlinks(&mut self, enabled: bool) {
        if enabled != self.options.hyperlinks {
            self.options.hyperlinks = enabled;
            self.invalidate();
        }
    }
}

impl Component for Markdown {
    fn invalidate(&mut self) {
        self.rendered = None;
        self.blocks.clear();
        self.default_prefix.take();
    }

    fn render(&mut self, width: usize) -> Lines {
        if let Some((cached_width, cached_lines)) = &self.rendered
            && width == *cached_width
        {
            return cached_lines.clone();
        }
        let content_width = width
            .saturating_sub(self.padding_x.saturating_mul(2))
            .max(1);
        let text = if let Some(transform) = &self.options.transform {
            Cow::Owned(transform(&self.text, content_width))
        } else {
            Cow::Borrowed(self.text.as_str())
        };
        if trim(&text).is_empty() {
            self.blocks.clear();
            self.inline_cache.clear();
            let empty = lines(std::iter::empty::<Rc<str>>());
            self.rendered = Some((width, empty.clone()));
            return empty;
        }
        let source = lexer::normalize(&text);
        let lexer::Document {
            blocks,
            has_definitions,
        } = lexer::lex_for_rendering(&source, &mut self.inline_cache);
        let mut previous = std::mem::take(&mut self.blocks);
        let mut rendered = Vec::new();
        let mut blocks = blocks.into_iter().peekable();
        let margin = " ".repeat(self.padding_x);
        while let Some(block) = blocks.next() {
            let next = blocks.peek().map(|block| block.tag());
            let mut cached = if has_definitions {
                CachedBlock::default()
            } else {
                self.blocks
                    .remove(&block.raw)
                    .or_else(|| previous.remove(&block.raw))
                    .unwrap_or_default()
            };
            if cached.width != Some(width) || cached.next != next {
                let mut renderer = Renderer {
                    highlighted: &mut cached.highlighted,
                    theme: &self.theme,
                    default_style: self.default_style.as_ref(),
                    options: &self.options,
                    default_prefix: &self.default_prefix,
                };
                cached.lines = renderer.render_block(&block, next, width, content_width, &margin);
                cached.width = Some(width);
                cached.next = next;
            }
            rendered.extend(cached.lines.iter().cloned());
            if !has_definitions {
                self.blocks.insert(block.raw.clone(), cached);
            }
        }
        let bg = self
            .default_style
            .as_ref()
            .and_then(|s| s.bg_color.as_ref());
        let mut result = Vec::with_capacity(rendered.len() + self.padding_y.saturating_mul(2));
        let empty = " ".repeat(width);
        for _ in 0..self.padding_y {
            let padded = if let Some(bg) = bg {
                apply_background_to_line(&empty, width, |s| bg(s))
            } else {
                empty.clone()
            };
            result.push(Rc::<str>::from(padded));
        }
        result.append(&mut rendered);
        result.extend_from_within(..self.padding_y);
        let result = lines(result);
        self.rendered = Some((width, result.clone()));
        if result.is_empty() {
            lines([""])
        } else {
            result
        }
    }
}

#[derive(Clone, Copy)]
enum StyleKind {
    Default,
    Plain,
    Heading(usize),
}

#[derive(Clone, Copy)]
struct Context<'a> {
    style: StyleKind,
    prefix: &'a str,
}

struct Renderer<'a> {
    theme: &'a MarkdownTheme,
    default_style: Option<&'a DefaultTextStyle>,
    options: &'a MarkdownOptions,
    default_prefix: &'a OnceCell<String>,
    highlighted: &'a mut Highlighted,
}

impl Renderer<'_> {
    fn render_block(
        &mut self,
        block: &Block,
        next: Option<BlockType>,
        width: usize,
        content_width: usize,
        margin: &str,
    ) -> Vec<Rc<str>> {
        let raw_lines = self.block(block, content_width, next, None);
        let bg = self.default_style.and_then(|s| s.bg_color.as_ref());
        let mut lines = Vec::new();
        let mut append = |part: &str| {
            if is_image_line(part) {
                lines.push(Rc::from(part));
                return;
            }
            for wrapped in wrap_text_with_ansi(part, content_width) {
                let mut padded = format!("{margin}{wrapped}{margin}");
                if let Some(bg) = bg {
                    padded = apply_background_to_line(&padded, width, |s| bg(s));
                } else {
                    pad(&mut padded, width);
                }
                lines.push(Rc::from(padded));
            }
        };
        for line in raw_lines {
            if is_image_line(&line) {
                for part in line.split('\n') {
                    append(part);
                }
            } else {
                append(&line);
            }
        }
        lines
    }

    fn context(&self) -> Context<'_> {
        Context {
            style: StyleKind::Default,
            prefix: self
                .default_prefix
                .get_or_init(|| prefix(|text| self.style(text, StyleKind::Default))),
        }
    }

    fn style(&self, text: &str, kind: StyleKind) -> String {
        let theme = self.theme;
        match kind {
            StyleKind::Plain => text.to_string(),
            StyleKind::Heading(n) => {
                let styled = if n == 1 {
                    (theme.bold)(&(theme.underline)(text))
                } else {
                    (theme.bold)(text)
                };
                (theme.heading)(&styled)
            }
            StyleKind::Default => {
                let Some(style) = self.default_style else {
                    return text.to_string();
                };
                let mut text = if let Some(color) = &style.color {
                    color(text)
                } else {
                    text.to_string()
                };
                if style.bold {
                    text = (theme.bold)(&text);
                }
                if style.italic {
                    text = (theme.italic)(&text);
                }
                if style.strikethrough {
                    text = (theme.strikethrough)(&text);
                }
                if style.underline {
                    text = (theme.underline)(&text);
                }
                text
            }
        }
    }

    fn styled_segments(&self, out: &mut String, text: &str, kind: StyleKind) {
        if matches!(kind, StyleKind::Plain)
            || (matches!(kind, StyleKind::Default) && self.default_style.is_none())
        {
            out.push_str(text);
            return;
        }
        for (i, segment) in text.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&self.style(segment, kind));
        }
    }

    fn inline(&self, tokens: &[Inline], ctx: Context<'_>) -> String {
        let mut result = String::new();
        let mut drop_space = false;
        for (i, token) in tokens.iter().enumerate() {
            let raw = &token.raw;
            let drop_space_before = std::mem::take(&mut drop_space);
            match &token.kind {
                InlineKind::Text => {
                    let text = if drop_space_before {
                        raw.trim_start_matches([' ', '\t'])
                    } else {
                        raw
                    };
                    self.styled_segments(&mut result, text, ctx.style);
                }
                InlineKind::Escape => self.styled_segments(
                    &mut result,
                    if self.options.preserve_backslash_escapes {
                        raw
                    } else {
                        &raw[1..]
                    },
                    ctx.style,
                ),
                InlineKind::Math { text, pending } => {
                    let formatted = (!*pending && self.options.render_latex)
                        .then(|| render_latex(text, false))
                        .flatten();
                    self.styled_segments(
                        &mut result,
                        formatted.as_deref().unwrap_or(raw),
                        ctx.style,
                    );
                }
                InlineKind::Strong(content)
                | InlineKind::Emphasis(content)
                | InlineKind::Delete(content) => {
                    let style = match token.kind {
                        InlineKind::Strong(_) => &self.theme.bold,
                        InlineKind::Emphasis(_) => &self.theme.italic,
                        _ => &self.theme.strikethrough,
                    };
                    result.push_str(&style(&self.inline(content, ctx)));
                    result.push_str(ctx.prefix);
                }
                InlineKind::Code(text) => {
                    result.push_str(&(self.theme.code)(text));
                    result.push_str(ctx.prefix);
                }
                InlineKind::Link {
                    text,
                    href,
                    content,
                } => {
                    let styled =
                        (self.theme.link)(&(self.theme.underline)(&self.inline(content, ctx)));
                    if self.options.hyperlinks {
                        result.push_str(&hyperlink(&styled, href));
                    } else {
                        result.push_str(&styled);
                        if text != href && text != href.strip_prefix("mailto:").unwrap_or(href) {
                            result.push_str(&(self.theme.link_url)(&format!(" ({href})")));
                        }
                    }
                    result.push_str(ctx.prefix);
                }
                InlineKind::Break => result.push('\n'),
                InlineKind::Html if raw.starts_with("<!--") => {
                    drop_space = i == 0 || tokens[i - 1].raw.ends_with([' ', '\t']);
                }
                InlineKind::Html => self.styled_segments(&mut result, raw, ctx.style),
                InlineKind::Image(text) => self.styled_segments(&mut result, text, ctx.style),
            }
        }
        if !ctx.prefix.is_empty() {
            while result.ends_with(ctx.prefix) {
                result.truncate(result.len() - ctx.prefix.len());
            }
        }
        result
    }

    fn block(
        &mut self,
        block: &Block,
        width: usize,
        next: Option<BlockType>,
        context: Option<Context<'_>>,
    ) -> Vec<String> {
        let block_style = context.map_or(StyleKind::Default, |ctx| ctx.style);
        let mut lines = match &block.kind {
            BlockKind::Heading { level, content } => {
                let style = StyleKind::Heading(*level);
                let prefix = prefix(|text| self.style(text, style));
                let mut line = if *level >= 3 {
                    self.style(&format!("{} ", "#".repeat(*level)), style)
                } else {
                    String::new()
                };
                line.push_str(&self.inline(
                    &content.tokens,
                    Context {
                        style,
                        prefix: &prefix,
                    },
                ));
                vec![line]
            }
            BlockKind::Paragraph(content) | BlockKind::Text(content) => {
                vec![self.inline(&content.tokens, context.unwrap_or_else(|| self.context()))]
            }
            BlockKind::Math { text, pending } => {
                let formatted = (!*pending && self.options.render_latex)
                    .then(|| render_latex(text, true))
                    .flatten()
                    .filter(|s| s.split('\n').all(|line| visible_width(line) <= width));
                formatted
                    .as_deref()
                    .unwrap_or_else(|| trim(&block.raw))
                    .split('\n')
                    .map(|line| self.style(line, block_style))
                    .collect()
            }
            BlockKind::Code { text, lang } => self.code(text, lang.as_deref()),
            BlockKind::List(list) => self.list(list, 0, width, context),
            BlockKind::Table(table) => self.table(table, &block.raw, width, context),
            BlockKind::Quote(children) => self.quote(children, width, context),
            BlockKind::Rule => vec![(self.theme.hr)(&"─".repeat(width.min(80)))],
            BlockKind::Html => {
                vec![self.style(trim(&lexer::strip_comments(&block.raw)), block_style)]
            }
            BlockKind::Space => vec![String::new()],
            BlockKind::Definition => Vec::new(),
        };
        let separator = match block.kind {
            BlockKind::Paragraph(_) => {
                !matches!(next, None | Some(BlockType::Space | BlockType::List))
            }
            BlockKind::Quote(_) if width < 3 => false,
            BlockKind::Heading { .. }
            | BlockKind::Math { .. }
            | BlockKind::Code { .. }
            | BlockKind::Quote(_)
            | BlockKind::Rule
            | BlockKind::Table(_) => !matches!(next, None | Some(BlockType::Space)),
            _ => false,
        };
        if separator {
            lines.push(String::new());
        }
        lines
    }

    fn code(&mut self, text: &str, lang: Option<&str>) -> Vec<String> {
        let indent = self.theme.code_block_indent.as_deref().unwrap_or("  ");
        let mut lines = vec![(self.theme.code_block_border)(&format!(
            "```{}",
            lang.unwrap_or_default()
        ))];
        if let Some(highlight) = &self.theme.highlight_code {
            let highlight_lines = self
                .highlighted
                .get(lang.unwrap_or_default())
                .and_then(|by_text| by_text.get(text));
            let highlighted = if let Some(highlight_lines) = highlight_lines {
                highlight_lines
            } else {
                self.highlighted
                    .entry(lang.unwrap_or_default().into())
                    .or_default()
                    .entry(text.into())
                    .or_insert_with(|| highlight(text, lang))
            };
            lines.extend(highlighted.iter().map(|line| format!("{indent}{line}")));
        } else {
            lines.extend(
                text.split('\n')
                    .map(|line| format!("{indent}{}", (self.theme.code_block)(line))),
            );
        }
        lines.push((self.theme.code_block_border)("```"));
        lines
    }

    fn quote(
        &mut self,
        children: &[Block],
        width: usize,
        context: Option<Context<'_>>,
    ) -> Vec<String> {
        if width < 3 {
            return children
                .iter()
                .enumerate()
                .flat_map(|(i, b)| {
                    self.block(b, width, children.get(i + 1).map(Block::tag), context)
                })
                .collect();
        }
        let theme = self.theme;
        let style = |text: &str| (theme.quote)(&(theme.italic)(text));
        let quote_prefix = prefix(style);
        let context = Context {
            style: StyleKind::Plain,
            prefix: &quote_prefix,
        };
        let width = width - 2;
        let mut rendered = Vec::new();
        for (i, child) in children.iter().enumerate() {
            rendered.extend(self.block(
                child,
                width,
                children.get(i + 1).map(Block::tag),
                Some(context),
            ));
        }
        while rendered.last().is_some_and(String::is_empty) {
            rendered.pop();
        }
        let mut result = Vec::new();
        for line in rendered {
            let styled = if quote_prefix.is_empty() {
                style(&line)
            } else {
                style(&line.replace("\x1b[0m", &format!("\x1b[0m{quote_prefix}")))
            };
            for wrapped in wrap_text_with_ansi(&styled, width) {
                result.push(format!("{}{wrapped}", (self.theme.quote_border)("│ ")));
            }
        }
        result
    }

    fn list(
        &mut self,
        list: &List,
        depth: usize,
        width: usize,
        ctx: Option<Context<'_>>,
    ) -> Vec<String> {
        let indent = "    ".repeat(depth);
        let mut lines = Vec::new();
        for (i, item) in list.items.iter().enumerate() {
            let mut marker = if self.options.preserve_ordered_list_markers
                && let Some(marker) = &item.marker
            {
                format!("{marker} ")
            } else if let Some(start) = list.start {
                format!("{}. ", start + i)
            } else {
                "- ".to_string()
            };
            if let Some(checked) = item.task {
                marker.push_str(if checked { "[x] " } else { "[ ] " });
            }
            let style_prefix = ctx.map_or("", |ctx| ctx.prefix);
            let first = format!(
                "{indent}{}{style_prefix}",
                (self.theme.list_bullet)(&marker)
            );
            let continuation = format!("{indent}{}", " ".repeat(visible_width(&marker)));
            let item_width = width.saturating_sub(visible_width(&first)).max(1);
            let mut any = false;
            for token in &item.blocks {
                if let BlockKind::List(nested) = &token.kind {
                    lines.extend(self.list(nested, depth + 1, width, ctx));
                    any = true;
                } else {
                    for rendered in self.block(token, item_width, None, ctx) {
                        for line in wrap_text_with_ansi(&rendered, item_width) {
                            lines.push(format!(
                                "{}{line}",
                                if any { &continuation } else { &first }
                            ));
                            any = true;
                        }
                    }
                }
            }
            if !any {
                lines.push(first);
            }
            if list.loose && i + 1 < list.items.len() {
                lines.push(String::new());
            }
        }
        lines
    }

    fn table(
        &self,
        table: &Table,
        raw: &str,
        width: usize,
        ctx: Option<Context<'_>>,
    ) -> Vec<String> {
        let num_cols = table.header.len();
        if num_cols == 0 {
            return Vec::new();
        }
        let overhead = 3 * num_cols + 1;
        let available = width.saturating_sub(overhead);
        if available < num_cols {
            return wrap_text_with_ansi(raw, width);
        }
        let inline_ctx = ctx.unwrap_or_else(|| self.context());
        let render = |cells: &[crate::lexer::Content]| {
            cells
                .iter()
                .map(|c| self.inline(&c.tokens, inline_ctx))
                .collect::<Vec<_>>()
        };
        let header = render(&table.header);
        let rows: Vec<_> = table.rows.iter().map(|row| render(row)).collect();
        let mut natural = vec![0; num_cols];
        let mut mins = vec![1; num_cols];
        for row in std::iter::once(&header).chain(&rows) {
            for (i, cell) in row.iter().enumerate() {
                natural[i] = natural[i].max(visible_width(cell));
                mins[i] = mins[i].max(
                    cell.split(whitespace)
                        .map(visible_width)
                        .max()
                        .unwrap_or(0)
                        .min(30),
                );
            }
        }
        let widths = columns(&natural, mins, available);
        let bars: Vec<_> = widths.iter().map(|w| "─".repeat(*w)).collect();
        let mut lines = vec![format!("┌─{}─┐", bars.join("─┬─"))];
        let separator = format!("├─{}─┤", bars.join("─┼─"));
        let style_prefix = ctx.map_or("", |c| c.prefix);
        for (index, row) in std::iter::once(&header).chain(&rows).enumerate() {
            if index != 0 {
                lines.push(separator.clone());
            }
            let cells: Vec<_> = row
                .iter()
                .zip(&widths)
                .map(|(text, width)| {
                    let mut wrapped = wrap_text_with_ansi(text, *width);
                    let len = wrapped.len();
                    for (i, line) in wrapped.iter_mut().enumerate() {
                        if i + 1 < len {
                            line.push_str("\x1b[22;23;24;25;27;28;29;39m");
                        }
                        line.push_str(style_prefix);
                    }
                    wrapped
                })
                .collect();
            let row_height = cells.iter().map(Vec::len).max().unwrap_or_default();
            for line_index in 0..row_height {
                let mut line = String::from("│ ");
                for (i, (cell, width)) in cells.iter().zip(&widths).enumerate() {
                    if i != 0 {
                        line.push_str(" │ ");
                    }
                    let mut cell = cell.get(line_index).cloned().unwrap_or_default();
                    pad(&mut cell, *width);
                    if index == 0 {
                        line.push_str(&(self.theme.bold)(&cell));
                    } else {
                        line.push_str(&cell);
                    }
                }
                line.push_str(" │");
                lines.push(line);
            }
        }
        if rows.is_empty() {
            lines.push(separator);
        }
        lines.push(format!("└─{}─┘", bars.join("─┴─")));
        lines
    }
}

fn prefix(style: impl FnOnce(&str) -> String) -> String {
    let mut text = style("\0");
    let end = text.find('\0').unwrap_or_default();
    text.truncate(end);
    text
}

fn pad(text: &mut String, width: usize) {
    text.extend(std::iter::repeat_n(
        ' ',
        width.saturating_sub(visible_width(text)),
    ));
}

fn columns(natural: &[usize], mut minimum: Vec<usize>, available: usize) -> Vec<usize> {
    fn fraction(weight: usize, total: usize, amount: usize) -> usize {
        if total == 0 {
            0
        } else {
            ((weight as f64 / total as f64) * amount as f64).floor() as usize
        }
    }
    let n = minimum.len();
    let mut min_sum: usize = minimum.iter().sum();
    if min_sum > available {
        let remaining = available - n;
        let weight = min_sum - n;
        for w in &mut minimum {
            *w = 1 + fraction(*w - 1, weight, remaining);
        }
        let leftover = available - minimum.iter().sum::<usize>();
        for w in minimum.iter_mut().take(leftover) {
            *w += 1;
        }
        min_sum = minimum.iter().sum();
    }
    if natural.iter().sum::<usize>() <= available {
        return natural
            .iter()
            .zip(minimum)
            .map(|(n, m)| (*n).max(m))
            .collect();
    }
    let potential: usize = natural
        .iter()
        .zip(&minimum)
        .map(|(n, m)| n.saturating_sub(*m))
        .sum();
    for (m, n) in minimum.iter_mut().zip(natural) {
        *m += fraction(n.saturating_sub(*m), potential, available - min_sum);
    }
    let mut left = available - minimum.iter().sum::<usize>();
    while left > 0 {
        let before = left;
        for (width, natural) in minimum.iter_mut().zip(natural) {
            if left == 0 {
                break;
            }
            if *width < *natural {
                *width += 1;
                left -= 1;
            }
        }
        if left == before {
            break;
        }
    }
    minimum
}
