//! The Mermaid transform of a transcript, built as `clientMarkdownTransform` builds it in the original.

use std::{cell::RefCell, rc::Rc};

use felan_tui_core::terminal_image::TerminalImagesHandle;
use felan_tui_mermaid::{AnsiTheme, Context, MarkdownTheme, MessageType, Mode, Transformer};
use felan_tui_view::{
    subagents::transcript_components::MermaidTransform,
    theme::{Theme, ThemeColor},
};

/// The parameters of a foreground escape, without its two leading bytes and its final byte.
fn parameters(theme: &Theme, color: ThemeColor) -> &str {
    let ansi = theme.fg_ansi(color);
    ansi.get(2..ansi.len().saturating_sub(1))
        .unwrap_or_default()
}

/// Draws the Mermaid blocks of a reply. The transcript calls the transform only when the `mermaid`
/// preference allows it for the state of the reply, so the mode here follows that state. One cache
/// serves the whole transcript: a block that did not change between two renders is not drawn again.
pub(crate) fn mermaid_transform(images: TerminalImagesHandle) -> MermaidTransform {
    let cache = RefCell::new(Transformer::default());
    Rc::new(move |markdown, width, theme, streaming| {
        let text = parameters(theme, ThemeColor::Text);
        let accent = parameters(theme, ThemeColor::Accent);
        let title = format!("1;{accent}");
        let warning = theme.fg(ThemeColor::Warning, "\0");
        let (warning_prefix, warning_suffix) = warning.split_once('\0').unwrap_or_default();
        let hyperlinks = images
            .borrow()
            .capabilities()
            .is_some_and(|capabilities| capabilities.hyperlinks);
        let context = Context {
            mode: if streaming {
                Mode::Streaming
            } else {
                Mode::Final
            },
            message_type: MessageType::Assistant,
            streaming,
            width,
            theme: Some(MarkdownTheme {
                ansi: AnsiTheme {
                    border: Some(parameters(theme, ThemeColor::BorderMuted)),
                    text: Some(text),
                    edge: Some(accent),
                    edge_label: Some(text),
                    title: Some(&title),
                    none: None,
                },
                warning_prefix,
                warning_suffix,
                hyperlinks,
            }),
        };
        cache.borrow_mut().transform_markdown(markdown, context)
    })
}
