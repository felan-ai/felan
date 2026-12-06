use std::rc::Rc;

use felan_tui_core::{
    CURSOR_MARKER, Component, Focusable, Lines, MouseButton, MouseEvent, MouseEventType,
    MouseResponse, MouseResult, lines, render_fake_cursor,
    utils::{
        get_grapheme_segmenter, is_whitespace_char, slice_by_column, truncate_to_width,
        visible_width,
    },
    word_navigation::{find_word_backward, find_word_forward},
};
use felan_tui_input::{
    KillRing, KillRingPushOptions, UndoStack, decode_printable_key, get_keybindings,
};
use felan_tui_widgets::Style;

use crate::text::{
    Action, Paste, PasteBuffer, TextCallback, byte, grapheme_after, grapheme_before, units,
};

pub struct InputOptions {
    pub prompt: String,
    pub placeholder: String,
    pub placeholder_style: Style,
}

impl Default for InputOptions {
    fn default() -> Self {
        Self {
            prompt: "> ".into(),
            placeholder: String::new(),
            placeholder_style: Rc::new(str::to_owned),
        }
    }
}

pub struct Input {
    options: InputOptions,
    value: Rc<String>,
    col: usize,
    focused: bool,
    rendered_start: usize,
    paste: PasteBuffer,
    ring: KillRing,
    undo: UndoStack<(Rc<String>, usize)>,
    action: Action,
    pub on_submit: Option<TextCallback>,
    pub on_escape: Option<Box<dyn FnMut()>>,
}

impl Default for Input {
    fn default() -> Self {
        Self::new(InputOptions::default())
    }
}

impl Input {
    pub fn new(options: InputOptions) -> Self {
        Self {
            options,
            value: Rc::default(),
            col: 0,
            focused: false,
            rendered_start: 0,
            paste: PasteBuffer::default(),
            ring: KillRing::new(),
            undo: UndoStack::new(),
            action: Action::None,
            on_submit: None,
            on_escape: None,
        }
    }

    pub(crate) fn shared_value(&self) -> Rc<String> {
        self.value.clone()
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, value: &str) {
        self.action = Action::None;
        if self.value.as_str() != value {
            self.snapshot();
            self.value = Rc::new(value.to_owned());
        }
        self.col = self.value.len();
    }

    pub fn cursor(&self) -> usize {
        units(&self.value[..self.col])
    }

    fn snapshot(&mut self) {
        self.undo.push(&(self.value.clone(), self.col));
    }

    fn insert(&mut self, text: &str) {
        Rc::make_mut(&mut self.value).insert_str(self.col, text);
        self.col += text.len();
    }

    fn type_text(&mut self, text: &str) {
        if is_whitespace_char(text) || self.action != Action::TypeWord {
            self.snapshot();
        }
        self.action = Action::TypeWord;
        self.insert(text);
    }

    fn word(&self, backward: bool) -> usize {
        let col = self.cursor();
        byte(
            &self.value,
            if backward {
                find_word_backward(&self.value, col, Default::default())
            } else {
                find_word_forward(&self.value, col, Default::default())
            },
        )
    }

    fn remove(&mut self, other: usize, kill: bool) {
        if self.col == other {
            return;
        }
        self.snapshot();
        let (start, end) = (self.col.min(other), self.col.max(other));
        if kill {
            self.ring.push(
                &self.value[start..end],
                KillRingPushOptions {
                    prepend: other < self.col,
                    accumulate: self.action == Action::Kill,
                },
            );
            self.action = Action::Kill;
        }
        Rc::make_mut(&mut self.value).replace_range(start..end, "");
        self.col = start;
    }

    fn yank(&mut self, pop: bool) {
        if pop && (self.action != Action::Yank || self.ring.len() <= 1) {
            return;
        }
        let Some(current) = self.ring.peek() else {
            return;
        };
        let start = if pop {
            byte(&self.value, self.cursor().saturating_sub(units(current)))
        } else {
            self.col
        };
        self.snapshot();
        if pop {
            Rc::make_mut(&mut self.value).replace_range(start..self.col, "");
            self.col = start;
            self.ring.rotate();
        }
        if let Some(text) = self.ring.peek() {
            Rc::make_mut(&mut self.value).insert_str(self.col, text);
            self.col += text.len();
            self.action = Action::Yank;
        }
    }
}

impl Focusable for Input {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }
}

impl Component for Input {
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }

    fn handle_input(&mut self, data: &str) {
        match self.paste.feed(data) {
            Paste::Key => {}
            Paste::Incomplete => return,
            Paste::Complete { text, remaining } => {
                self.action = Action::None;
                self.snapshot();
                self.insert(&text.replace(['\n', '\r'], "").replace('\t', "    "));
                if !remaining.is_empty() {
                    self.handle_input(&remaining);
                }
                return;
            }
        }
        let shared = get_keybindings();
        let kb = shared.read().unwrap_or_else(|e| e.into_inner());
        let m = |id| kb.matches(data.as_bytes(), id);
        let action = [
            "tui.select.cancel",
            "tui.editor.undo",
            "tui.input.submit",
            "tui.editor.deleteCharBackward",
            "tui.editor.deleteCharForward",
            "tui.editor.deleteWordBackward",
            "tui.editor.deleteWordForward",
            "tui.editor.deleteToLineStart",
            "tui.editor.deleteToLineEnd",
            "tui.editor.yank",
            "tui.editor.yankPop",
            "tui.editor.cursorLeft",
            "tui.editor.cursorRight",
            "tui.editor.cursorLineStart",
            "tui.editor.cursorLineEnd",
            "tui.editor.cursorWordLeft",
            "tui.editor.cursorWordRight",
        ]
        .into_iter()
        .find(|id| (*id == "tui.input.submit" && data == "\n") || m(id));
        drop(kb);
        match action {
            Some("tui.select.cancel") => {
                if let Some(cb) = &mut self.on_escape {
                    cb();
                }
            }
            Some("tui.editor.undo") => {
                if let Some((value, col)) = self.undo.pop() {
                    self.value = value;
                    self.col = col;
                    self.action = Action::None;
                }
            }
            Some("tui.input.submit") => {
                if let Some(cb) = &mut self.on_submit {
                    cb(&self.value);
                }
            }
            Some("tui.editor.deleteCharBackward") => {
                self.action = Action::None;
                self.remove(
                    self.col - grapheme_before(&self.value[..self.col]).len(),
                    false,
                );
            }
            Some("tui.editor.deleteCharForward") => {
                self.action = Action::None;
                self.remove(
                    self.col + grapheme_after(&self.value[self.col..]).len(),
                    false,
                );
            }
            Some("tui.editor.deleteWordBackward") => self.remove(self.word(true), true),
            Some("tui.editor.deleteWordForward") => self.remove(self.word(false), true),
            Some("tui.editor.deleteToLineStart") => self.remove(0, true),
            Some("tui.editor.deleteToLineEnd") => self.remove(self.value.len(), true),
            Some("tui.editor.yank") => self.yank(false),
            Some("tui.editor.yankPop") => self.yank(true),
            Some(id) => {
                let other = match id {
                    "tui.editor.cursorLeft" => {
                        self.col - grapheme_before(&self.value[..self.col]).len()
                    }
                    "tui.editor.cursorRight" => {
                        self.col + grapheme_after(&self.value[self.col..]).len()
                    }
                    "tui.editor.cursorLineStart" => 0,
                    "tui.editor.cursorLineEnd" => self.value.len(),
                    "tui.editor.cursorWordLeft" if self.col > 0 => self.word(true),
                    "tui.editor.cursorWordRight" if self.col < self.value.len() => self.word(false),
                    _ => return,
                };
                self.col = other;
                self.action = Action::None;
            }
            None => {
                if let Some(c) = decode_printable_key(data.as_bytes()) {
                    self.type_text(c.encode_utf8(&mut [0; 4]));
                } else if !data.chars().any(char::is_control) {
                    self.type_text(data);
                }
            }
        }
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if event.kind != MouseEventType::Press || event.button != MouseButton::Left || event.y != 0
        {
            return None;
        }
        let target = self.rendered_start + (event.x - 2).max(0) as usize;
        let mut current = 0;
        let mut offset = 0;
        for g in get_grapheme_segmenter(&self.value) {
            current += visible_width(g);
            if target < current {
                break;
            }
            offset += g.len();
        }
        self.col = offset;
        self.action = Action::None;
        Some(MouseResponse::Direct(MouseResult {
            handled: true,
            focus: true,
            ..Default::default()
        }))
    }

    fn render(&mut self, width: usize) -> Lines {
        let available = width.saturating_sub(visible_width(&self.options.prompt));
        if available == 0 {
            return lines([truncate_to_width(&self.options.prompt, width, "", false)]);
        }
        let marker = if self.focused { CURSOR_MARKER } else { "" };
        let mut line = self.options.prompt.clone();
        if self.value.is_empty() && !self.options.placeholder.is_empty() {
            let placeholder = truncate_to_width(&self.options.placeholder, available, "", false);
            let first = grapheme_after(&placeholder);
            let style = &self.options.placeholder_style;
            line.push_str(marker);
            line.push_str(&render_fake_cursor(&style(if first.is_empty() {
                " "
            } else {
                first
            })));
            line.push_str(&style(&placeholder[first.len()..]));
        } else {
            self.rendered_start = 0;
            let total = visible_width(&self.value);
            let (before, after, window);
            if total < available {
                (before, after) = self.value.split_at(self.col);
            } else {
                let scroll_width = available - usize::from(self.col == self.value.len());
                let cursor_col = visible_width(&self.value[..self.col]);
                let half = scroll_width / 2;
                let start = if scroll_width == 0 {
                    0
                } else if cursor_col > total - half {
                    total - scroll_width
                } else {
                    cursor_col.saturating_sub(half)
                };
                self.rendered_start = start;
                window = slice_by_column(&self.value, start, scroll_width, true);
                let prior = units(&slice_by_column(
                    &self.value,
                    start,
                    if scroll_width == 0 {
                        0
                    } else {
                        cursor_col.saturating_sub(start)
                    },
                    true,
                ));
                (before, after) = window.split_at(byte(&window, prior));
            }
            let first = grapheme_after(after);
            line.push_str(before);
            line.push_str(marker);
            line.push_str(&render_fake_cursor(if first.is_empty() {
                " "
            } else {
                first
            }));
            line.push_str(&after[first.len()..]);
        }
        line.extend(std::iter::repeat_n(
            ' ',
            width.saturating_sub(visible_width(&line)),
        ));
        lines([line])
    }
}
