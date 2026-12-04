//! Markdown and LaTeX line rendering for the Felan TUI.

mod latex;
mod lexer;
mod markdown;
mod streaming;

pub use latex::render_latex;
pub use markdown::{
    DefaultTextStyle, HighlightCode, Markdown, MarkdownOptions, MarkdownTheme, MarkdownTransform,
    Style,
};
pub use streaming::StreamingMarkdown;

/// One top-level block of a document, cut as the plain lexer cuts it, without the renderer's extensions.
pub struct TopLevelBlock {
    /// The source of the block. The blocks of a document joined give its normalized source.
    pub raw: String,
    /// The language tag and the body, when the block is a code block.
    pub code: Option<(Option<String>, String)>,
}

/// Cuts a document into its top-level blocks. A caller that rewrites single blocks, such as a diagram
/// transform, uses this so that it sees the same blocks as the renderer.
pub fn top_level_blocks(source: &str) -> Vec<TopLevelBlock> {
    // The plain lexer turns every line ending into a line feed and leaves tabs alone.
    let source = if source.contains('\r') {
        std::borrow::Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(source)
    };
    lexer::lex(&source, false)
        .blocks
        .into_iter()
        .map(|block| TopLevelBlock {
            raw: block.raw,
            code: match block.kind {
                lexer::BlockKind::Code { text, lang } => Some((lang, text)),
                _ => None,
            },
        })
        .collect()
}
