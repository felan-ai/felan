use felan_tui_core::{Component, Lines, terminal_image::TerminalImagesHandle};
use felan_tui_markdown::{Markdown, StreamingMarkdown};

pub struct MarkdownView<M = Markdown> {
    body: M,
    images: Option<TerminalImagesHandle>,
    set_hyperlinks: fn(&mut M, bool),
}

impl MarkdownView {
    pub fn new(body: Markdown) -> Self {
        Self {
            body,
            images: None,
            set_hyperlinks: Markdown::set_hyperlinks,
        }
    }
}

impl MarkdownView<StreamingMarkdown> {
    pub fn streaming(body: StreamingMarkdown) -> Self {
        Self {
            body,
            images: None,
            set_hyperlinks: StreamingMarkdown::set_hyperlinks,
        }
    }

    pub fn set_text(&mut self, text: &str) {
        self.body.set_text(text);
    }
}

impl<M> MarkdownView<M> {
    pub fn with_terminal_images(mut self, images: Option<TerminalImagesHandle>) -> Self {
        self.set_terminal_images(images);
        self
    }

    pub fn set_terminal_images(&mut self, images: Option<TerminalImagesHandle>) {
        self.images = images;
    }
}

impl<M: Component> Component for MarkdownView<M> {
    fn render(&mut self, width: usize) -> Lines {
        if let Some(images) = &self.images {
            let hyperlinks = images
                .borrow()
                .capabilities()
                .is_some_and(|caps| caps.hyperlinks);
            (self.set_hyperlinks)(&mut self.body, hyperlinks);
        }
        self.body.render(width)
    }

    fn invalidate(&mut self) {
        self.body.invalidate();
    }
}
