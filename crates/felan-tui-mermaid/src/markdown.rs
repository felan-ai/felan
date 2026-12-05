use std::{collections::HashMap, fmt::Write as _};

use crate::{AnsiTheme, Art, Role, ansi::ansi_with_links, labels::words, render};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Final,
    Streaming,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    User,
    Assistant,
    Summary,
    Other,
}

pub enum MarkdownToken<'a> {
    Other(&'a str),
    Code {
        raw: &'a str,
        lang: Option<&'a str>,
        source: &'a str,
    },
}

#[derive(Clone, Copy)]
pub struct MarkdownTheme<'a> {
    pub ansi: AnsiTheme<'a>,
    pub warning_prefix: &'a str,
    pub warning_suffix: &'a str,
    pub hyperlinks: bool,
}

#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub mode: Mode,
    pub message_type: MessageType,
    pub streaming: bool,
    pub width: usize,
    pub theme: Option<MarkdownTheme<'a>>,
}

impl Context<'_> {
    pub fn applies(self) -> bool {
        self.mode != Mode::Off
            && self.message_type != MessageType::Other
            && (!self.streaming || self.mode == Mode::Streaming)
    }
}

struct ThemeKey {
    roles: [Option<Box<str>>; 6],
    links: bool,
}

impl ThemeKey {
    fn new(theme: MarkdownTheme<'_>) -> Self {
        Self {
            roles: parameters(theme.ansi).map(|p| p.map(Box::from)),
            links: theme.hyperlinks,
        }
    }

    fn matches(&self, theme: MarkdownTheme<'_>) -> bool {
        self.links == theme.hyperlinks
            && self.roles.each_ref().map(|p| p.as_deref()) == parameters(theme.ansi)
    }
}

fn parameters(theme: AnsiTheme<'_>) -> [Option<&str>; 6] {
    [
        theme.border,
        theme.text,
        theme.edge,
        theme.edge_label,
        theme.title,
        theme.none,
    ]
}

struct RenderedBlock {
    art: Option<Art>,
    markdown: Option<(Option<ThemeKey>, String)>,
    used: bool,
}

impl RenderedBlock {
    fn new(source: &str) -> Self {
        Self {
            art: render(source),
            markdown: None,
            used: false,
        }
    }

    fn write(&mut self, out: &mut String, raw: &str, context: Context<'_>) {
        self.used = true;
        let Some(art) = &self.art else {
            out.push_str(raw);
            return;
        };
        if !context.streaming
            && let Some(warning) = art.warnings.first()
        {
            let mut warning = format!("Mermaid diagram not rendered: {warning}");
            if art.warnings.len() > 1 {
                let _ = write!(warning, " (+{} more)", art.warnings.len() - 1);
            }
            write_warning(out, raw, &warning, context.theme);
            return;
        }
        if art.width > context.width {
            if context.streaming {
                out.push_str(raw);
            } else {
                write_warning(
                    out,
                    raw,
                    &format!(
                        "Mermaid diagram not rendered: needs {} columns, {} available",
                        art.width, context.width
                    ),
                    context.theme,
                );
            }
            return;
        }
        if let Some((key, markdown)) = &self.markdown {
            let same = match (key, context.theme) {
                (Some(key), Some(theme)) => key.matches(theme),
                (None, None) => true,
                _ => false,
            };
            if same {
                out.push_str(markdown);
                return;
            }
        }
        let mut markdown = String::new();
        if let Some(theme) = context.theme {
            let rows = ansi_with_links(art, theme.ansi, |role| {
                theme.hyperlinks && role == Role::Text
            });
            write_rows(&mut markdown, &rows);
        } else {
            write_rows(&mut markdown, &art.plain);
        }
        out.push_str(&markdown);
        self.markdown = Some((context.theme.map(ThemeKey::new), markdown));
    }
}

/// One cache per Markdown document. Pass only the lexer's top-level tokens.
#[derive(Default)]
pub struct Transformer {
    blocks: HashMap<String, RenderedBlock>,
}

impl Transformer {
    /// Replaces the top-level Mermaid blocks of a document, cut by the lexer the Markdown renderer uses.
    pub fn transform_markdown(&mut self, markdown: &str, context: Context<'_>) -> String {
        if !context.applies() {
            return markdown.to_owned();
        }
        let blocks = felan_tui_markdown::top_level_blocks(markdown);
        let tokens = blocks.iter().map(|block| match &block.code {
            Some((lang, source)) => MarkdownToken::Code {
                raw: &block.raw,
                lang: lang.as_deref(),
                source,
            },
            None => MarkdownToken::Other(&block.raw),
        });
        self.transform(markdown, tokens, context)
    }

    pub fn transform<'a>(
        &mut self,
        markdown: &str,
        tokens: impl IntoIterator<Item = MarkdownToken<'a>>,
        context: Context<'_>,
    ) -> String {
        if !context.applies() {
            return markdown.to_owned();
        }
        let mut out = String::with_capacity(markdown.len());
        for block in self.blocks.values_mut() {
            block.used = false;
        }
        for token in tokens {
            match token {
                MarkdownToken::Code { raw, lang, source }
                    if lang
                        .and_then(|lang| words(lang).next())
                        .is_some_and(|lang| lang.eq_ignore_ascii_case("mermaid")) =>
                {
                    if let Some(block) = self.blocks.get_mut(source) {
                        block.write(&mut out, raw, context);
                    } else {
                        let mut block = RenderedBlock::new(source);
                        block.write(&mut out, raw, context);
                        self.blocks.insert(source.to_owned(), block);
                    }
                }
                MarkdownToken::Code { raw, .. } | MarkdownToken::Other(raw) => out.push_str(raw),
            }
        }
        self.blocks.retain(|_, block| block.used);
        out
    }
}

fn write_rows(out: &mut String, rows: &[String]) {
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            out.push_str("  \n");
        }
        code_span(out, row);
    }
    out.push('\n');
}

fn write_warning(out: &mut String, raw: &str, warning: &str, theme: Option<MarkdownTheme<'_>>) {
    out.push_str(raw);
    out.push('\n');
    if let Some(theme) = theme {
        code_span(
            out,
            &format!("{}{warning}{}", theme.warning_prefix, theme.warning_suffix),
        );
    } else {
        code_span(out, warning);
    }
    out.push_str("  \n");
}

fn code_span(out: &mut String, line: &str) {
    let content = if line.is_empty() { "\u{a0}" } else { line };
    let mut longest = 0;
    let mut run = 0;
    for b in content.bytes() {
        if b == b'`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let pad = content.starts_with('`') || content.ends_with('`');
    out.extend(std::iter::repeat_n('`', longest + 1));
    if pad {
        out.push(' ');
    }
    out.push_str(content);
    if pad {
        out.push(' ');
    }
    out.extend(std::iter::repeat_n('`', longest + 1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_retains_unchanged_sources_and_discards_replaced_prefixes() {
        let mut cache = Transformer::default();
        let context = Context {
            mode: Mode::Streaming,
            message_type: MessageType::Assistant,
            streaming: true,
            width: 80,
            theme: None,
        };
        let fixed = "flowchart LR\nA-->B";
        let first = "sequenceDiagram\nA->>";
        let second = "sequenceDiagram\nA->>B: Hello";
        let pair = |partial| {
            [
                MarkdownToken::Code {
                    raw: fixed,
                    lang: Some("mermaid"),
                    source: fixed,
                },
                MarkdownToken::Code {
                    raw: partial,
                    lang: Some("mermaid"),
                    source: partial,
                },
            ]
        };
        cache.transform("", pair(first), context);
        assert_eq!(cache.blocks.len(), 2);
        let mut art = cache.blocks.remove(fixed).expect("first render");
        art.art
            .as_mut()
            .expect("flowchart")
            .warnings
            .push("cache marker".into());
        cache.blocks.insert(fixed.into(), art);
        cache.transform(
            "",
            pair(second),
            Context {
                width: 40,
                ..context
            },
        );
        assert!(
            cache.blocks[fixed]
                .art
                .as_ref()
                .is_some_and(|art| art.warnings.iter().any(|w| w == "cache marker"))
        );
        assert!(!cache.blocks.contains_key(first));
        assert!(cache.blocks.contains_key(second));
    }
}
