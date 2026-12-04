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
