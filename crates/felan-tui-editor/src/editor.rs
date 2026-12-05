mod completion;
mod navigation;

pub use completion::AutocompleteTimer;

use std::{borrow::Cow, rc::Rc, sync::LazyLock};

use felan_tui_core::{
    CURSOR_MARKER, Component, Focusable, Lines, MouseButton, MouseEvent, MouseEventType,
    MouseResponse, MouseResult, TuiHostHandle, lines, render_fake_cursor,
    utils::{cjk_break, is_whitespace_char, visible_width},
};
use felan_tui_input::{
    KillRing, KillRingPushOptions, UndoStack, decode_printable_key, get_keybindings, matches_key,
};
use felan_tui_widgets::{SelectListTheme, Style};
use regex::Regex;

use self::completion::CompletionState;
use crate::{
    Cursor, EditorLines,
    layout::{
        LayoutCache, MARKER, Pastes, VisualLine, find_visual, first, last, marker_id,
        scroll_border, segments,
    },
    settings_list::focus_mouse,
    text::{Action, Paste, PasteBuffer, TextCallback, trim, units},
};

#[derive(Clone)]
pub struct EditorTheme {
    pub border_color: Style,
    pub select_list: SelectListTheme,
}

impl Default for EditorTheme {
    fn default() -> Self {
        Self {
            border_color: Rc::new(str::to_owned),
            select_list: SelectListTheme::default(),
        }
    }
}

#[derive(Default)]
pub struct EditorOptions {
    pub padding_x: usize,
    pub autocomplete_max_visible: Option<usize>,
}

pub trait EditorComponent: Component {
    fn text(&self) -> String;
    fn set_text(&mut self, text: &str);
    fn expanded_text(&self) -> String {
        self.text()
    }
    fn add_to_history(&mut self, _text: &str) {}
    fn insert_text_at_cursor(&mut self, _text: &str) {}
    fn set_autocomplete_provider(
        &mut self,
        _provider: Option<Rc<dyn crate::AutocompleteProvider>>,
    ) {
    }
    fn set_on_submit(&mut self, _callback: Option<TextCallback>) {}
    fn set_on_change(&mut self, _callback: Option<TextCallback>) {}
    fn set_border_color(&mut self, _style: Style) {}
    fn set_padding_x(&mut self, _padding: usize) {}
    fn set_autocomplete_max_visible(&mut self, _max: usize) {}
}

#[derive(Clone, PartialEq, Eq)]
struct State {
    lines: EditorLines,
    line: usize,
    col: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            lines: vec![Rc::default()],
            line: 0,
            col: 0,
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    state: State,
    pastes: Pastes,
    paste_counter: usize,
}

pub struct Editor {
    host: TuiHostHandle,
    theme: EditorTheme,
    state: State,
    focused: bool,
    padding_x: usize,
    width: usize,
    visible_count: usize,
    autocomplete_height: usize,
    scroll: usize,
    layout: LayoutCache,
    completion: CompletionState,
    pastes: Pastes,
    paste_counter: usize,
    paste: PasteBuffer,
    history: Vec<Rc<str>>,
    history_index: Option<usize>,
    draft: Option<State>,
    ring: KillRing,
    action: Action,
    jump: Option<bool>,
    preferred_col: Option<usize>,
    snapped_from: Option<usize>,
    undo: UndoStack<Snapshot>,
    pub border_color: Style,
    pub on_submit: Option<TextCallback>,
    pub on_change: Option<TextCallback>,
    pub disable_submit: bool,
}

impl Editor {
    pub fn new(host: TuiHostHandle, theme: EditorTheme, options: EditorOptions) -> Self {
        let border_color = theme.border_color.clone();
        Self {
            host,
            theme,
            state: State::default(),
            focused: false,
            padding_x: options.padding_x,
            width: 80,
            visible_count: 1,
            autocomplete_height: 0,
            scroll: 0,
            layout: LayoutCache::default(),
            completion: CompletionState::new(
                options.autocomplete_max_visible.unwrap_or(5).clamp(3, 20),
            ),
            pastes: Pastes::new(),
            paste_counter: 0,
            paste: PasteBuffer::default(),
            history: Vec::new(),
            history_index: None,
            draft: None,
            ring: KillRing::new(),
            action: Action::None,
            jump: None,
            preferred_col: None,
            snapped_from: None,
            undo: UndoStack::new(),
            border_color,
            on_submit: None,
            on_change: None,
            disable_submit: false,
        }
    }

    pub fn padding_x(&self) -> usize {
        self.padding_x
    }

    pub fn cursor(&self) -> Cursor {
        Cursor {
            line: self.state.line,
            col: units(&self.current_line()[..self.state.col]),
        }
    }

    pub fn lines(&self) -> &[Rc<String>] {
        &self.state.lines
    }

    fn current_line(&self) -> &str {
        &self.state.lines[self.state.line]
    }

    fn before_cursor(&self) -> &str {
        &self.current_line()[..self.state.col]
    }

    fn set_col(&mut self, col: usize) {
        self.state.col = col;
        self.preferred_col = None;
        self.snapped_from = None;
    }

    fn visual(&mut self) -> Vec<VisualLine> {
        self.layout
            .visual(self.width, &self.state.lines, &self.pastes)
    }

    fn cursor_visual(&self, visual: &[VisualLine]) -> usize {
        find_visual(visual, self.state.line, self.state.col)
    }

    fn page_size(&self) -> usize {
        (self.host.terminal_rows() * 3 / 10).max(5)
    }

    fn exit_history(&mut self) {
        self.history_index = None;
        self.draft = None;
    }

    fn navigate_history(&mut self, backward: bool) {
        self.action = Action::None;
        if backward {
            let index = self.history_index.map_or(0, |i| i + 1);
            let Some(text) = self.history.get(index).cloned() else {
                return;
            };
            if self.history_index.is_none() {
                self.snapshot();
                self.draft = Some(self.state.clone());
            }
            self.history_index = Some(index);
            self.set_text_internal(&text, true);
        } else if let Some(index) = self.history_index {
            if index > 0 {
                self.history_index = Some(index - 1);
                let text = self.history[index - 1].clone();
                self.set_text_internal(&text, false);
            } else {
                self.history_index = None;
                if let Some(draft) = self.draft.take() {
                    self.state = draft;
                    self.set_col(self.state.col);
                    self.scroll = 0;
                    self.changed();
                } else {
                    self.set_text_internal("", false);
                }
            }
        }
    }

    fn set_text_internal(&mut self, text: &str, at_start: bool) {
        self.state.lines = text.split('\n').map(|s| Rc::new(s.to_owned())).collect();
        self.state.line = if at_start {
            0
        } else {
            self.state.lines.len() - 1
        };
        self.set_col(if at_start {
            0
        } else {
            self.current_line().len()
        });
        self.scroll = 0;
        self.changed();
    }

    fn snapshot(&mut self) {
        self.undo.push(&Snapshot {
            state: self.state.clone(),
            pastes: self.pastes.clone(),
            paste_counter: self.paste_counter,
        });
    }

    fn undo(&mut self) {
        self.exit_history();
        if let Some(s) = self.undo.pop() {
            self.state = s.state;
            self.pastes = s.pastes;
            self.paste_counter = s.paste_counter;
            self.layout.clear();
            self.action = Action::None;
            self.preferred_col = None;
            self.changed();
        }
    }

    fn changed(&mut self) {
        if let Some(cb) = &mut self.on_change {
            match self.state.lines.as_slice() {
                [line] => cb(line),
                lines => cb(&join_lines(lines)),
            }
        }
    }

    fn insertion(&mut self, text: &str) {
        let State { lines, line, col } = &mut self.state;
        let mut parts = text.split('\n');
        let head = parts.next().unwrap_or("");
        let new_col = if let Some(second) = parts.next() {
            let current = Rc::make_mut(&mut lines[*line]);
            let tail = current.split_off(*col);
            current.push_str(head);
            let mut inserted: EditorLines = std::iter::once(second)
                .chain(parts)
                .map(|p| Rc::new(p.to_owned()))
                .collect();
            let Some(last) = inserted.last_mut() else {
                return;
            };
            let last = Rc::make_mut(last);
            let new_col = last.len();
            last.push_str(&tail);
            let count = inserted.len();
            lines.splice((*line + 1)..(*line + 1), inserted);
            *line += count;
            new_col
        } else {
            Rc::make_mut(&mut lines[*line]).insert_str(*col, text);
            *col + text.len()
        };
        self.set_col(new_col);
        self.changed();
    }

    fn type_text(&mut self, text: &str) {
        self.exit_history();
        if is_whitespace_char(text) || self.action != Action::TypeWord {
            self.snapshot();
        }
        self.action = Action::TypeWord;
        let col = self.state.col;
        Rc::make_mut(&mut self.state.lines[self.state.line]).insert_str(col, text);
        self.set_col(col + text.len());
        self.changed();
        if self.is_showing_autocomplete() {
            self.update_autocomplete();
        } else {
            let before = self.before_cursor();
            let slash_start =
                text == "/" && self.state.line == 0 && matches!(trim(before), "" | "/");
            let candidate = text
                .chars()
                .any(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                || cjk_break(text);
            let trigger = text.chars().next().is_some_and(|c| {
                c.len_utf8() == text.len() && self.completion.triggers.contains(&c)
            });
            if slash_start
                || candidate && self.slash_context()
                || (candidate || trigger) && self.completion.matches_trigger(before)
            {
                self.request_autocomplete(false, false);
            }
        }
    }

    fn paste_text(&mut self, text: String) {
        self.cancel_autocomplete();
        self.exit_history();
        self.action = Action::None;
        self.snapshot();
        static PASTE_CTRL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\x1b\[([0-9]+);5u").expect("valid Kitty pattern"));
        let decoded =
            PASTE_CTRL.replace_all(&text, |c: &regex::Captures<'_>| match c[1].parse::<u8>() {
                Ok(code @ (b'a'..=b'z' | b'A'..=b'Z')) => {
                    char::from(code.to_ascii_lowercase() - b'a' + 1).to_string()
                }
                _ => c[0].to_owned(),
            });
        let mut filtered = match normalize(&decoded) {
            Cow::Owned(normalized) => normalized,
            Cow::Borrowed(_) => match decoded {
                Cow::Borrowed(_) => text,
                Cow::Owned(decoded) => decoded,
            },
        };
        filtered.retain(|c| c == '\n' || c >= ' ');
        if filtered.starts_with(['/', '~', '.'])
            && self
                .before_cursor()
                .as_bytes()
                .last()
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            filtered.insert(0, ' ');
        }
        let line_count = filtered.bytes().filter(|&b| b == b'\n').count() + 1;
        let len = units(&filtered);
        if line_count > 10 || len > 1000 {
            self.paste_counter += 1;
            let id = self.paste_counter;
            self.pastes.insert(id, Rc::new(filtered));
            self.layout.clear();
            let marker = if line_count > 10 {
                format!("[paste #{id} +{line_count} lines]")
            } else {
                format!("[paste #{id} {len} chars]")
            };
            self.insertion(&marker);
        } else if !filtered.is_empty() {
            self.insertion(&filtered);
        }
    }

    fn add_new_line(&mut self) {
        self.cancel_autocomplete();
        self.exit_history();
        self.action = Action::None;
        self.snapshot();
        self.insertion("\n");
    }

    fn submit(&mut self) {
        self.cancel_autocomplete();
        let text = self.expanded_text();
        self.state = State::default();
        self.pastes.clear();
        self.paste_counter = 0;
        self.exit_history();
        self.scroll = 0;
        self.undo.clear();
        self.action = Action::None;
        self.changed();
        if let Some(cb) = &mut self.on_submit {
            cb(trim(&text));
        }
    }

    fn remove(&mut self, backward: bool, mode: Delete) {
        self.exit_history();
        let kill = mode != Delete::Grapheme;
        if !kill {
            self.action = Action::None;
        }
        let line = self.state.line;
        let col = self.state.col;
        let boundary = if backward {
            col == 0
        } else {
            col == self.current_line().len()
        };
        if !boundary {
            let other = match mode {
                Delete::Line => {
                    if backward {
                        0
                    } else {
                        self.current_line().len()
                    }
                }
                Delete::Word => self.word_col(backward),
                Delete::Grapheme => {
                    if backward {
                        col - last(self.before_cursor(), &self.pastes).len()
                    } else {
                        col + first(&self.current_line()[col..], &self.pastes).len()
                    }
                }
            };
            self.snapshot();
            let start = col.min(other);
            let end = col.max(other);
            if kill {
                self.kill(&self.state.lines[line].clone()[start..end], backward);
            }
            let paste_id = if backward && !kill {
                marker_id(&self.current_line()[start..end])
            } else {
                None
            };
            Rc::make_mut(&mut self.state.lines[line]).replace_range(start..end, "");
            if backward || mode == Delete::Word {
                self.set_col(start);
            }
            if let Some(id) = paste_id {
                self.remove_paste(id);
            }
        } else if (backward && line > 0) || (!backward && line + 1 < self.state.lines.len()) {
            self.snapshot();
            if kill {
                self.kill("\n", backward);
            }
            let first = if backward { line - 1 } else { line };
            let next = self.state.lines.remove(first + 1);
            let current = Rc::make_mut(&mut self.state.lines[first]);
            let old_len = current.len();
            current.push_str(&next);
            if backward {
                self.state.line = first;
                self.set_col(old_len);
            }
        }
        self.changed();
        if !kill {
            if self.is_showing_autocomplete() {
                self.update_autocomplete();
            } else if self.slash_context() || self.completion.matches_trigger(self.before_cursor())
            {
                self.request_autocomplete(false, false);
            }
        }
    }

    fn remove_paste(&mut self, id: usize) {
        self.pastes.remove(&id);
        self.paste_counter = self.paste_counter.saturating_sub(1);
        self.pastes = std::mem::take(&mut self.pastes)
            .into_iter()
            .map(|(key, value)| (key - usize::from(key > id), value))
            .collect();
        let renumber = |c: &regex::Captures<'_>| {
            let key = c[1].parse::<usize>().unwrap_or(0);
            if key > id {
                format!(
                    "[paste #{}{}]",
                    key - 1,
                    c.get(2).map_or("", |m| m.as_str())
                )
            } else {
                c[0].to_owned()
            }
        };
        for (i, line) in self.state.lines.iter_mut().enumerate() {
            if i == self.state.line {
                self.state.col = MARKER.replace_all(&line[..self.state.col], renumber).len();
            }
            if let std::borrow::Cow::Owned(new) = MARKER.replace_all(line, renumber) {
                *line = Rc::new(new);
            }
        }
        self.layout.clear();
    }

    fn kill(&mut self, text: &str, backward: bool) {
        self.ring.push(
            text,
            KillRingPushOptions {
                prepend: backward,
                accumulate: self.action == Action::Kill,
            },
        );
        self.action = Action::Kill;
    }

    fn yank(&mut self, pop: bool) {
        if pop && (self.action != Action::Yank || self.ring.len() <= 1) {
            return;
        }
        let Some(old) = self.ring.peek() else { return };
        let mut lines = old.split('\n');
        let first = lines.next().unwrap_or("").len();
        let extra = lines.count();
        self.snapshot();
        if pop {
            let end = self.state.line;
            let start = end.saturating_sub(extra);
            let col = if extra == 0 {
                self.state.col.saturating_sub(first)
            } else {
                self.state.lines[start].len().saturating_sub(first)
            };
            if self.state.lines[start].is_char_boundary(col) {
                if start == end {
                    Rc::make_mut(&mut self.state.lines[start])
                        .replace_range(col..self.state.col, "");
                } else {
                    let text = format!(
                        "{}{}",
                        &self.state.lines[start][..col],
                        &self.current_line()[self.state.col..]
                    );
                    self.state.lines.splice(start..=end, [Rc::new(text)]);
                }
                self.state.line = start;
                self.set_col(col);
            }
            self.changed();
            self.ring.rotate();
        }
        self.exit_history();
        // Moving the ring out for the insertion avoids copying a large kill twice.
        let ring = std::mem::take(&mut self.ring);
        if let Some(text) = ring.peek() {
            self.insertion(text);
        }
        self.ring = ring;
        self.action = Action::Yank;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Delete {
    Line,
    Word,
    Grapheme,
}

fn normalize(text: &str) -> Cow<'_, str> {
    if !text.contains(['\r', '\t']) {
        return Cow::Borrowed(text);
    }
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                normalized.push('\n');
            }
            '\t' => normalized.push_str("    "),
            _ => normalized.push(c),
        }
    }
    Cow::Owned(normalized)
}

fn join_lines(lines: &[Rc<String>]) -> String {
    let total = lines.iter().map(|line| line.len()).sum::<usize>() + lines.len().saturating_sub(1);
    let mut text = String::with_capacity(total);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            text.push('\n');
        }
        text.push_str(line);
    }
    text
}

impl EditorComponent for Editor {
    fn text(&self) -> String {
        join_lines(&self.state.lines)
    }

    fn expanded_text(&self) -> String {
        self.pastes
            .iter()
            .fold(self.text(), |text, (&id, content)| {
                let id = id.to_string();
                MARKER
                    .replace_all(&text, |c: &regex::Captures<'_>| {
                        if c[1] == id {
                            content.to_string()
                        } else {
                            c[0].to_owned()
                        }
                    })
                    .into_owned()
            })
    }

    fn set_text(&mut self, text: &str) {
        self.cancel_autocomplete();
        self.action = Action::None;
        self.exit_history();
        let normalized = normalize(text);
        if !self
            .state
            .lines
            .iter()
            .map(|line| line.as_str())
            .eq(normalized.split('\n'))
        {
            self.snapshot();
        }
        self.pastes.clear();
        self.paste_counter = 0;
        self.set_text_internal(&normalized, false);
    }

    fn insert_text_at_cursor(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.cancel_autocomplete();
        self.snapshot();
        self.action = Action::None;
        self.exit_history();
        self.insertion(&normalize(text));
    }

    fn add_to_history(&mut self, text: &str) {
        let text = trim(text);
        if text.is_empty() {
            return;
        }
        if let Some(i) = self.history.iter().position(|old| &**old == text) {
            self.history.remove(i);
        }
        self.history.insert(0, Rc::from(text));
        self.history.truncate(100);
    }

    fn set_autocomplete_provider(&mut self, provider: Option<Rc<dyn crate::AutocompleteProvider>>) {
        self.replace_provider(provider);
    }

    fn set_on_submit(&mut self, callback: Option<TextCallback>) {
        self.on_submit = callback;
    }

    fn set_on_change(&mut self, callback: Option<TextCallback>) {
        self.on_change = callback;
    }

    fn set_border_color(&mut self, style: Style) {
        self.border_color = style;
    }

    fn set_padding_x(&mut self, padding: usize) {
        if self.padding_x != padding {
            self.padding_x = padding;
            self.host.request_render();
        }
    }

    fn set_autocomplete_max_visible(&mut self, max: usize) {
        let max = max.clamp(3, 20);
        if self.completion.max_visible != max {
            self.completion.max_visible = max;
            self.host.request_render();
        }
    }
}

impl Focusable for Editor {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }
}

impl Component for Editor {
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
    fn captures_viewport_input(&self) -> bool {
        self.is_showing_autocomplete()
    }

    fn render(&mut self, width: usize) -> Lines {
        let padding = self.padding_x.min(width.saturating_sub(1) / 2);
        let content = width.saturating_sub(2 * padding).max(1);
        self.width = content.saturating_sub(usize::from(padding == 0)).max(1);
        let visual = self.visual();
        let cursor = self.cursor_visual(&visual);
        let page = self.page_size();
        if cursor < self.scroll {
            self.scroll = cursor;
        } else if cursor >= self.scroll + page {
            self.scroll = cursor + 1 - page;
        }
        self.scroll = self.scroll.min(visual.len().saturating_sub(page));
        let end = (self.scroll + page).min(visual.len());
        self.visible_count = end - self.scroll;
        let mut result = Vec::with_capacity(self.visible_count + 2);
        result.push((self.border_color)(&scroll_border(width, '↑', self.scroll)));
        let marker = if self.focused { CURSOR_MARKER } else { "" };
        let pad = " ".repeat(padding);
        for (i, v) in visual[self.scroll..end].iter().enumerate() {
            let text = &self.state.lines[v.line][v.start..v.end];
            let mut used = visible_width(text);
            let mut row = pad.clone();
            if i + self.scroll == cursor {
                let offset = self.state.col.saturating_sub(v.start).min(text.len());
                let (before, after) = text.split_at(offset);
                let first = first(after, &self.pastes);
                row.push_str(before);
                row.push_str(marker);
                if after.is_empty() {
                    used += 1;
                    row.push_str(&render_fake_cursor(" "));
                } else {
                    row.push_str(&render_fake_cursor(first));
                    row.push_str(&after[first.len()..]);
                }
            } else {
                row.push_str(text);
            }
            let right = padding.saturating_sub(usize::from(
                i + self.scroll == cursor && used > content && self.state.col == v.end,
            ));
            row.extend(std::iter::repeat_n(
                ' ',
                content.saturating_sub(used) + right,
            ));
            result.push(row);
        }
        result.push((self.border_color)(&scroll_border(
            width,
            '↓',
            visual.len() - end,
        )));
        self.autocomplete_height = 0;
        if let Some(menu) = &mut self.completion.menu {
            let rows = menu.list.render(content);
            self.autocomplete_height = rows.len();
            result.extend(rows.iter().map(|row| {
                format!(
                    "{pad}{row}{}{pad}",
                    " ".repeat(content.saturating_sub(visible_width(row)))
                )
            }));
        }
        lines(result)
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        let start = self.visible_count as isize + 2;
        let padding = self.padding_x.min(event.width.saturating_sub(1) / 2);
        if (start..start + self.autocomplete_height as isize).contains(&event.y)
            && let Some(menu) = &mut self.completion.menu
        {
            let response = menu.list.handle_mouse(MouseEvent {
                x: event.x - padding as isize,
                y: event.y - start,
                width: event.width.saturating_sub(padding * 2).max(1),
                height: self.autocomplete_height,
                ..event
            });
            let accepted = menu.mouse_selected.borrow_mut().take();
            if let Some(item) = accepted {
                self.apply_mouse_completion(&item);
            }
            return response.map(focus_mouse);
        }
        if event.kind != MouseEventType::Click || event.button != MouseButton::Left {
            return None;
        }
        if event.y > 0 && event.y <= self.visible_count as isize {
            let visual = self.visual();
            if let Some(v) = visual.get(self.scroll + event.y as usize - 1) {
                let chunk = &self.state.lines[v.line][v.start..v.end];
                let column = (event.x - padding as isize).max(0) as usize;
                let mut used = 0;
                let mut end = 0;
                let mut last = 0;
                for (pos, segment) in segments(chunk, &self.pastes) {
                    last = pos;
                    used += visible_width(segment);
                    if used > column {
                        break;
                    }
                    end = pos + segment.len();
                }
                if !v.last && end == chunk.len() {
                    end = last;
                }
                self.state.line = v.line;
                self.set_col(v.start + end);
                self.action = Action::None;
                self.exit_history();
                self.update_autocomplete();
            }
        }
        Some(MouseResponse::Direct(MouseResult {
            handled: true,
            focus: true,
            ..MouseResult::default()
        }))
    }

    fn handle_input(&mut self, data: &str) {
        let shared = get_keybindings();
        let kb = shared.read().unwrap_or_else(|e| e.into_inner());
        let key = data.as_bytes();
        let m = |id| kb.matches(key, id);
        if let Some(backward) = self.jump.take() {
            if m("tui.editor.jumpForward") || m("tui.editor.jumpBackward") {
                return;
            }
            let mut encoded = [0; 4];
            if let Some(text) = decode_printable_key(key)
                .map(|c| &*c.encode_utf8(&mut encoded))
                .or_else(|| begins_printable(data).then_some(data))
            {
                drop(kb);
                self.jump_to(text, backward);
                return;
            }
        }
        match self.paste.feed(data) {
            Paste::Key => {}
            Paste::Incomplete => return,
            Paste::Complete { text, remaining } => {
                drop(kb);
                if !text.is_empty() {
                    self.paste_text(text);
                }
                if !remaining.is_empty() {
                    self.handle_input(&remaining);
                }
                return;
            }
        }
        if m("tui.input.copy") {
            return;
        }
        if m("tui.editor.undo") {
            drop(kb);
            self.undo();
            return;
        }
        let tab = m("tui.input.tab");
        let confirm = m("tui.select.confirm");
        let menu_key = if self.is_showing_autocomplete() {
            if m("tui.select.cancel") {
                MenuKey::Cancel
            } else if [
                "tui.select.up",
                "tui.select.down",
                "tui.select.pageUp",
                "tui.select.pageDown",
            ]
            .into_iter()
            .any(m)
            {
                MenuKey::Move
            } else if tab {
                MenuKey::Apply(false)
            } else if confirm {
                MenuKey::Apply(true)
            } else {
                MenuKey::Other
            }
        } else {
            MenuKey::Other
        };
        let newline = m("tui.input.newLine")
            || data.starts_with('\n')
            || data == "\x1b[13;2~"
            || data.len() > 1 && data.contains('\x1b') && data.contains('\r');
        let submit_after_backslash = newline
            && matches_key(key, "enter")
            && kb
                .get_keys("tui.input.submit")
                .iter()
                .any(|k| matches!(k.as_str(), "shift+enter" | "shift+return"));
        let command = [
            "tui.editor.deleteToLineEnd",
            "tui.editor.deleteToLineStart",
            "tui.editor.deleteWordBackward",
            "tui.editor.deleteWordForward",
            "tui.editor.deleteCharBackward",
            "tui.editor.deleteCharForward",
            "tui.editor.yank",
            "tui.editor.yankPop",
            "tui.editor.historyPrevious",
            "tui.editor.historyNext",
            "tui.editor.cursorLineStart",
            "tui.editor.cursorLineEnd",
            "tui.editor.cursorWordLeft",
            "tui.editor.cursorWordRight",
            "tui.input.newLine",
            "tui.input.submit",
            "tui.editor.cursorUp",
            "tui.editor.cursorDown",
            "tui.editor.cursorRight",
            "tui.editor.cursorLeft",
            "tui.editor.pageUp",
            "tui.editor.pageDown",
            "tui.editor.jumpForward",
            "tui.editor.jumpBackward",
        ]
        .into_iter()
        .find(|id| {
            m(id)
                || match *id {
                    "tui.editor.deleteCharBackward" => matches_key(key, "shift+backspace"),
                    "tui.editor.deleteCharForward" => matches_key(key, "shift+delete"),
                    "tui.input.newLine" => newline,
                    _ => false,
                }
        });
        drop(kb);
        match menu_key {
            MenuKey::Cancel => {
                self.cancel_autocomplete();
                return;
            }
            MenuKey::Move => {
                if let Some(menu) = &mut self.completion.menu {
                    menu.list.handle_input(data);
                }
                return;
            }
            MenuKey::Apply(false) => {
                if self.apply_selected_completion() {
                    self.changed();
                }
                return;
            }
            MenuKey::Apply(true) => {
                let should_submit = self.slash_name_context()
                    && self
                        .completion
                        .menu
                        .as_ref()
                        .is_some_and(|menu| menu.prefix.starts_with('/'));
                if self.apply_selected_completion() && !should_submit {
                    self.changed();
                    return;
                }
            }
            MenuKey::Other => {}
        }
        if tab {
            self.request_autocomplete(!self.slash_name_context(), true);
            return;
        }
        match command {
            Some("tui.editor.deleteToLineEnd") => self.remove(false, Delete::Line),
            Some("tui.editor.deleteToLineStart") => self.remove(true, Delete::Line),
            Some("tui.editor.deleteWordBackward") => self.remove(true, Delete::Word),
            Some("tui.editor.deleteWordForward") => self.remove(false, Delete::Word),
            Some("tui.editor.deleteCharBackward") => self.remove(true, Delete::Grapheme),
            Some("tui.editor.deleteCharForward") => self.remove(false, Delete::Grapheme),
            Some("tui.editor.yank") => self.yank(false),
            Some("tui.editor.yankPop") => self.yank(true),
            Some("tui.editor.historyPrevious") => {
                self.cancel_autocomplete();
                self.navigate_history(true);
            }
            Some("tui.editor.historyNext") => {
                self.cancel_autocomplete();
                self.navigate_history(false);
            }
            Some("tui.editor.cursorLineStart") => self.line_boundary(true),
            Some("tui.editor.cursorLineEnd") => self.line_boundary(false),
            Some("tui.editor.cursorWordLeft") => self.move_word(true),
            Some("tui.editor.cursorWordRight") => self.move_word(false),
            Some("tui.input.newLine") => {
                if !self.disable_submit
                    && submit_after_backslash
                    && self.before_cursor().ends_with('\\')
                {
                    self.remove(true, Delete::Grapheme);
                    self.submit();
                } else {
                    self.add_new_line();
                }
            }
            Some("tui.input.submit") => {
                if !self.disable_submit {
                    if self.before_cursor().ends_with('\\') {
                        self.remove(true, Delete::Grapheme);
                        self.add_new_line();
                    } else {
                        self.submit();
                    }
                }
            }
            Some("tui.editor.cursorUp") => self.move_up_down(true),
            Some("tui.editor.cursorDown") => self.move_up_down(false),
            Some("tui.editor.cursorRight") => self.move_horizontal(false),
            Some("tui.editor.cursorLeft") => self.move_horizontal(true),
            Some("tui.editor.pageUp") => self.page_scroll(true),
            Some("tui.editor.pageDown") => self.page_scroll(false),
            Some("tui.editor.jumpForward") => self.jump = Some(false),
            Some("tui.editor.jumpBackward") => self.jump = Some(true),
            _ if matches_key(key, "shift+space") => self.type_text(" "),
            _ => {
                if let Some(c) = decode_printable_key(key) {
                    self.type_text(c.encode_utf8(&mut [0; 4]));
                } else if begins_printable(data) {
                    self.type_text(data);
                }
            }
        }
    }
}

fn begins_printable(data: &str) -> bool {
    data.as_bytes().first().is_some_and(|&n| n >= 32)
}

enum MenuKey {
    Cancel,
    Move,
    Apply(bool),
    Other,
}
