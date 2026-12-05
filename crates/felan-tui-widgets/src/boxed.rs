use std::rc::Rc;

use felan_tui_core::{
    ChildLines, Component, ComponentHandle, Lines, MouseEvent, MouseResponse,
    dispatch_mouse_to_child_lines, render_child_lines, utils::apply_background_to_line,
};

use crate::{Style, text::padded_line};

struct BoxCache {
    child_lines: Lines,
    width: usize,
    bg_sample: Option<String>,
    lines: Lines,
}

pub struct Box {
    pub children: Vec<ComponentHandle>,
    padding_x: usize,
    padding_y: usize,
    background: Option<Style>,
    cache: Option<BoxCache>,
    child_lines: Option<Rc<ChildLines>>,
}

impl Default for Box {
    fn default() -> Self {
        Self::new(1, 1, None)
    }
}

impl Box {
    pub fn new(padding_x: usize, padding_y: usize, background: Option<Style>) -> Self {
        Self {
            children: Vec::new(),
            padding_x,
            padding_y,
            background,
            cache: None,
            child_lines: None,
        }
    }

    pub fn add_child(&mut self, child: ComponentHandle) {
        self.children.push(child);
        self.invalidate_cache();
    }

    pub fn remove_child(&mut self, child: &ComponentHandle) {
        if let Some(index) = self
            .children
            .iter()
            .position(|item| Rc::ptr_eq(item, child))
        {
            self.children.remove(index);
            self.invalidate_cache();
        }
    }

    pub fn clear(&mut self) {
        self.children.clear();
        self.invalidate_cache();
    }

    pub fn set_bg_fn(&mut self, background: Option<Style>) {
        self.background = background;
    }

    pub fn set_padding_x(&mut self, padding_x: usize) {
        self.padding_x = padding_x;
        self.invalidate_cache();
    }

    fn content_width(&self, width: usize) -> usize {
        width
            .saturating_sub(self.padding_x.saturating_mul(2))
            .max(1)
    }

    fn invalidate_cache(&mut self) {
        self.cache = None;
        self.child_lines = None;
    }
}

impl Component for Box {
    fn invalidate(&mut self) {
        self.invalidate_cache();
        for child in &self.children {
            child.borrow_mut().invalidate();
        }
    }

    fn handle_mouse(&mut self, mut event: MouseEvent) -> Option<MouseResponse> {
        event.width = self.content_width(event.width);
        event.y -= self.padding_y as isize;
        event.x -= self.padding_x as isize;
        if event.y < 0 || event.x < 0 || event.x as usize >= event.width {
            return None;
        }
        let layout = match self.child_lines.as_ref() {
            Some(layout) if layout.width == event.width => layout.clone(),
            _ => render_child_lines(&self.children, event.width, None),
        };
        dispatch_mouse_to_child_lines(&layout, event).map(MouseResponse::Forwarded)
    }

    fn render(&mut self, width: usize) -> Lines {
        if self.children.is_empty() {
            return Lines::default();
        }
        let layout = render_child_lines(
            &self.children,
            self.content_width(width),
            self.child_lines.take(),
        );
        let child_lines = layout.lines.clone();
        self.child_lines = Some(layout);
        if child_lines.is_empty() {
            return child_lines;
        }
        let bg_sample = self.background.as_ref().map(|style| style("test"));
        if let Some(cache) = &self.cache
            && Rc::ptr_eq(&cache.child_lines, &child_lines)
            && cache.width == width
            && cache.bg_sample == bg_sample
        {
            return cache.lines.clone();
        }
        let make_pad = || -> Rc<str> {
            match &self.background {
                Some(style) => apply_background_to_line("", width, |line| style(line)).into(),
                None => " ".repeat(width).into(),
            }
        };
        let pad = " ".repeat(self.padding_x);
        let result: Lines =
            (0..self.padding_y)
                .map(|_| make_pad())
                .chain(child_lines.iter().map(|line| {
                    padded_line(&pad, line, "", width, self.background.as_ref()).into()
                }))
                .chain((0..self.padding_y).map(|_| make_pad()))
                .collect();
        self.cache = Some(BoxCache {
            child_lines,
            width,
            bg_sample,
            lines: result.clone(),
        });
        result
    }
}
