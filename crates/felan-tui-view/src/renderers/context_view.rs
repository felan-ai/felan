use std::rc::Rc;

use felan_client::ui::decode_ui_markdown;
use felan_tui_core::{
    Component, Lines, lines,
    terminal_image::TerminalImagesHandle,
    utils::{strip_terminal_sequences, truncate_to_width},
};
use felan_tui_input::matches_key;
use felan_tui_markdown::{Markdown, MarkdownTheme, Style};
use serde_json::{Value, json};

use crate::{
    markdown_view::MarkdownView,
    theme::{Theme, ThemeColor, client_markdown_theme},
    transcript::{items, string},
};

pub struct ContextDocument {
    body: MarkdownView,
    heading: String,
    rows: Rc<dyn Fn() -> usize>,
    close: Box<dyn FnMut(Value)>,
    action: Value,
    request: Rc<dyn Fn()>,
    offset: usize,
}

impl ContextDocument {
    pub fn new(
        element: &Value,
        theme: Rc<Theme>,
        rows: Rc<dyn Fn() -> usize>,
        request: Rc<dyn Fn()>,
        close: impl FnMut(Value) + 'static,
        offset: usize,
    ) -> Result<Self, &'static str> {
        if element["kind"] != "document" {
            return Err("Expected a context report document.");
        }
        let action = items(&element["actions"])
            .find(|action| {
                action["id"] == "close"
                    && action["target"] == "element"
                    && action["outcome"] == "cancel"
            })
            .ok_or("Context report is missing its close action.")?;
        let action = json!({"elementId": element["id"], "revision": element["revision"], "actionId": action["id"], "outcome": action["outcome"], "values": {}});
        let color = |token| -> Style {
            let theme = theme.clone();
            Rc::new(move |text| theme.fg(token, text))
        };
        use ThemeColor::*;
        let theme_source = theme.clone();
        let markdown = MarkdownTheme {
            heading: color(Accent),
            link: color(Accent),
            link_url: color(Dim),
            code: color(Success),
            code_block: color(Text),
            code_block_border: color(Border),
            quote: color(Muted),
            quote_border: color(Border),
            hr: color(Border),
            list_bullet: color(Accent),
            ..client_markdown_theme(move || theme_source.clone())
        };
        let body = MarkdownView::new(Markdown::new(
            safe(&decode_ui_markdown(string(&element["markdown"]), false)),
            1,
            0,
            Rc::new(markdown),
            None,
            Default::default(),
        ));
        let heading = theme.fg(Accent, &theme.bold(&safe(string(&element["title"]))));
        Ok(Self {
            body,
            heading,
            rows,
            close: Box::new(close),
            action,
            request,
            offset,
        })
    }

    pub fn with_terminal_images(mut self, images: TerminalImagesHandle) -> Self {
        self.body.set_terminal_images(Some(images));
        self
    }

    pub fn offset(&self) -> usize {
        self.offset
    }
    fn height(&self) -> usize {
        (self.rows)().saturating_sub(6).max(1)
    }
}

fn safe(text: &str) -> String {
    strip_terminal_sequences(text)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n'))
        .collect()
}

impl Component for ContextDocument {
    fn render(&mut self, width: usize) -> Lines {
        let height = self.height();
        let body = self.body.render(width);
        self.offset = self.offset.min(body.len().saturating_sub(height));
        lines(
            [Rc::from(self.heading.as_str()), Rc::from("")]
                .into_iter()
                .chain(body.iter().skip(self.offset).take(height).cloned())
                .chain([Rc::from(truncate_to_width(
                    "↑↓ scroll · PgUp/PgDn page · Enter/Esc close",
                    width,
                    "...",
                    false,
                ))]),
        )
    }
    fn invalidate(&mut self) {
        self.body.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn handle_input(&mut self, data: &str) {
        let is = |key| matches_key(data.as_bytes(), key);
        if is("escape") || data == "q" || is("enter") {
            (self.close)(self.action.clone());
            return;
        }
        if is("up") {
            self.offset = self.offset.saturating_sub(1);
        }
        if is("down") {
            self.offset = self.offset.saturating_add(1);
        }
        if is("pageUp") {
            self.offset = self.offset.saturating_sub(self.height());
        }
        if is("pageDown") {
            self.offset = self.offset.saturating_add(self.height());
        }
        if is("home") {
            self.offset = 0;
        }
        if is("end") {
            self.offset = usize::MAX;
        }
        (self.request)();
    }
}
