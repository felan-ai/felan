use std::rc::Rc;

use felan_tui_core::{
    Component, Lines, lines,
    utils::{truncate_to_width, visible_width, wrap_text_with_ansi},
};

use crate::{Style, trim};

pub struct Text {
    text: String,
    padding_x: usize,
    padding_y: usize,
    background: Option<Style>,
    cached: Option<(usize, Lines)>,
}

impl Default for Text {
    fn default() -> Self {
        Self::new("", 1, 1, None)
    }
}

impl Text {
    pub fn new(
        text: impl Into<String>,
        padding_x: usize,
        padding_y: usize,
        background: Option<Style>,
    ) -> Self {
        Self {
            text: text.into(),
            padding_x,
            padding_y,
            background,
            cached: None,
        }
    }

    pub fn set_text(&mut self, text: impl AsRef<str>) {
        let text = text.as_ref();
        if self.text != text {
            self.text.clear();
            self.text.push_str(text);
            self.invalidate();
        }
    }

    pub(crate) fn set_text_owned(&mut self, text: String) {
        if self.text != text {
            self.text = text;
            self.invalidate();
        }
    }

    pub fn set_custom_bg_fn(&mut self, background: Option<Style>) {
        self.background = background;
        self.invalidate();
    }

    pub fn set_padding_x(&mut self, padding_x: usize) {
        self.padding_x = padding_x;
        self.invalidate();
    }

    fn render_text(&self, width: usize) -> Lines {
        if trim(&self.text).is_empty() {
            return Lines::default();
        }
        let text = if self.text.contains('\t') {
            std::borrow::Cow::Owned(self.text.replace('\t', "   "))
        } else {
            std::borrow::Cow::Borrowed(self.text.as_str())
        };
        let padding_x = self.padding_x.min(width.saturating_sub(1) / 2);
        let pad = " ".repeat(padding_x);
        let content = wrap_text_with_ansi(&text, (width - padding_x * 2).max(1));
        let padding: Vec<Rc<str>> = (0..self.padding_y)
            .map(|_| padded_line("", "", "", width, self.background.as_ref()).into())
            .collect();
        padding
            .iter()
            .cloned()
            .chain(
                content.iter().map(|line| {
                    padded_line(&pad, line, &pad, width, self.background.as_ref()).into()
                }),
            )
            .chain(padding.iter().cloned())
            .collect()
    }
}

impl Component for Text {
    fn invalidate(&mut self) {
        self.cached = None;
    }

    fn render(&mut self, width: usize) -> Lines {
        if let Some((cached_width, cached)) = &self.cached
            && *cached_width == width
        {
            return cached.clone();
        }
        let result = self.render_text(width);
        self.cached = Some((width, result.clone()));
        result
    }
}

pub(crate) fn padded_line(
    left: &str,
    content: &str,
    right: &str,
    width: usize,
    style: Option<&Style>,
) -> String {
    let mut line = String::with_capacity(width.max(left.len() + content.len() + right.len()));
    line.push_str(left);
    line.push_str(content);
    line.push_str(right);
    let padding = width.saturating_sub(visible_width(&line));
    line.extend(std::iter::repeat_n(' ', padding));
    match style {
        Some(style) => style(&line),
        None => line,
    }
}

pub struct TruncatedText {
    text: String,
    padding_x: usize,
    padding_y: usize,
}

impl TruncatedText {
    pub fn new(text: impl Into<String>, padding_x: usize, padding_y: usize) -> Self {
        Self {
            text: text.into(),
            padding_x,
            padding_y,
        }
    }
}

impl Component for TruncatedText {
    fn render(&mut self, width: usize) -> Lines {
        let blank: Rc<str> = " ".repeat(width).into();
        let pad = " ".repeat(self.padding_x);
        let available = width
            .saturating_sub(self.padding_x.saturating_mul(2))
            .max(1);
        let first = self
            .text
            .split_once('\n')
            .map_or(self.text.as_str(), |(first, _)| first);
        let text = truncate_to_width(first, available, "...", false);
        let row: Rc<str> = padded_line(&pad, &text, &pad, width, None).into();
        std::iter::repeat_n(blank.clone(), self.padding_y)
            .chain(std::iter::once(row))
            .chain(std::iter::repeat_n(blank, self.padding_y))
            .collect()
    }
}

pub struct Spacer(Lines);

impl Default for Spacer {
    fn default() -> Self {
        Self::new(1)
    }
}

impl Spacer {
    pub fn new(count: usize) -> Self {
        let empty: Rc<str> = "".into();
        Self(lines(std::iter::repeat_n(empty, count)))
    }

    pub fn set_lines(&mut self, count: usize) {
        if self.0.len() != count {
            *self = Self::new(count);
        }
    }
}

impl Component for Spacer {
    fn render(&mut self, _width: usize) -> Lines {
        self.0.clone()
    }
}
