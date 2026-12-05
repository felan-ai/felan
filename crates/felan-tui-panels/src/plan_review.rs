use std::{cell::RefCell, rc::Rc};

use felan_tui_core::{
    CURSOR_MARKER, Component, Focusable, Lines, MouseEvent, MouseEventType, MouseResponse,
    MouseResult, TuiHostHandle, lines,
    terminal_image::TerminalImagesHandle,
    utils::{strip_terminal_sequences, truncate_to_width, visible_width},
};
use felan_tui_editor::{Editor, EditorComponent, EditorOptions, EditorTheme};
use felan_tui_input::SharedKeybindings;
use felan_tui_markdown::{Markdown, MarkdownOptions};
use felan_tui_view::markdown_view::MarkdownView;
use felan_tui_view::theme::{
    Theme, ThemeColor::*, client_markdown_theme, client_select_list_theme,
};
use serde::Serialize;

use crate::key;

pub const PLAN_REVIEW_OPTIONS: [&str; 3] = ["Approve plan", "Provide feedback", "Cancel Prewalk"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlanResult {
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feedback: Option<String>,
}

type Validate = Rc<dyn Fn(&PlanResult) -> Option<String>>;

struct EditorLayout {
    top: usize,
    width: usize,
    height: usize,
    offset: usize,
    full_height: usize,
}

pub struct PlanReview {
    host: TuiHostHandle,
    theme: Rc<Theme>,
    keys: SharedKeybindings,
    done: Rc<dyn Fn(Option<PlanResult>)>,
    validate: Option<Validate>,
    markdown: MarkdownView,
    editor: Editor,
    submission: Rc<RefCell<Option<String>>>,
    layout: Option<EditorLayout>,
    editing: bool,
    focused: bool,
    selected: usize,
    scroll: usize,
    length: usize,
    viewport: usize,
    anchored: bool,
    closed: bool,
    error: Option<String>,
}

impl PlanReview {
    pub fn new(
        host: TuiHostHandle,
        theme: Rc<Theme>,
        keys: SharedKeybindings,
        plan: &str,
        done: Rc<dyn Fn(Option<PlanResult>)>,
        validate: Option<Validate>,
    ) -> Self {
        let t = theme.clone();
        let markdown = MarkdownView::new(Markdown::new(
            sanitize_plan(plan),
            0,
            0,
            Rc::new(client_markdown_theme(move || t.clone())),
            None,
            MarkdownOptions {
                preserve_ordered_list_markers: true,
                ..Default::default()
            },
        ));
        let t = theme.clone();
        let t2 = theme.clone();
        let mut editor = Editor::new(
            host.clone(),
            EditorTheme {
                border_color: Rc::new(move |s| t.fg(Accent, s)),
                select_list: client_select_list_theme(move || t2.clone()),
            },
            EditorOptions::default(),
        );
        let submission = Rc::new(RefCell::new(None));
        let result = submission.clone();
        editor.set_on_submit(Some(Box::new(move |s| {
            if !s.trim().is_empty() {
                *result.borrow_mut() = Some(s.to_owned());
            }
        })));
        Self {
            host,
            theme,
            keys,
            done,
            validate,
            markdown,
            editor,
            submission,
            layout: None,
            editing: false,
            focused: false,
            selected: 0,
            scroll: 0,
            length: 0,
            viewport: 1,
            anchored: false,
            closed: false,
            error: None,
        }
    }

    pub fn with_terminal_images(mut self, images: TerminalImagesHandle) -> Self {
        self.markdown.set_terminal_images(Some(images));
        self
    }

    pub fn dispose(&mut self) {
        self.closed = true;
    }

    fn finish(&mut self, result: Option<PlanResult>) {
        if let Some(error) = result
            .as_ref()
            .and_then(|r| self.validate.as_ref().and_then(|v| v(r)))
            .filter(|s| !s.is_empty())
        {
            self.error = Some(error);
            self.host.request_render();
        } else {
            self.closed = true;
            (self.done)(result);
        }
    }

    fn editing(&mut self, editing: bool) {
        self.editing = editing;
        self.layout = None;
        self.editor.set_focused(editing && self.focused);
        self.host.request_render();
    }

    fn scroll_by(&mut self, delta: isize) {
        let max = self.max_scroll();
        let next = self.scroll.saturating_add_signed(delta).min(max);
        if next != self.scroll {
            self.scroll = next;
            self.anchored = next == max;
            self.host.request_render();
        }
    }

    fn max_scroll(&self) -> usize {
        self.length.saturating_sub(self.viewport)
    }

    fn matches(&self, data: &str, id: &str) -> bool {
        self.keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .matches(data.as_bytes(), id)
    }

    fn label(&self, id: &str, fallback: &str) -> String {
        let keys = self
            .keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let keys = keys.get_keys(id);
        if keys.is_empty() {
            fallback.to_owned()
        } else {
            keys.join("/")
        }
    }

    fn hints(&self) -> String {
        if let Some(error) = &self.error {
            return self.theme.fg(Error, error);
        }
        let cancel = self.label("tui.select.cancel", "escape");
        if self.editing {
            let submit = self.label("tui.input.submit", "enter");
            let new_line = self.label("tui.input.newLine", "shift+enter/ctrl+j");
            self.theme.fg(
                Dim,
                &format!("{submit} send · {new_line} newline · {cancel} back"),
            )
        } else {
            let up = self.label("tui.select.pageUp", "pageUp");
            let down = self.label("tui.select.pageDown", "pageDown");
            let select_up = self.label("tui.select.up", "up");
            let select_down = self.label("tui.select.down", "down");
            let confirm = self.label("tui.select.confirm", "enter");
            self.theme.fg(Dim, &format!("wheel or {up}/{down} scroll · home/end limits · {select_up}/{select_down} choose · {confirm} select · {cancel} dismiss"))
        }
    }

    fn actions(&self, width: usize, rows: usize) -> impl Iterator<Item = Rc<str>> {
        let start = (self.selected + 1)
            .saturating_sub(rows)
            .min(PLAN_REVIEW_OPTIONS.len() - rows);
        PLAN_REVIEW_OPTIONS
            .iter()
            .enumerate()
            .skip(start)
            .take(rows)
            .map(move |(i, label)| {
                let label = if i == self.selected {
                    self.theme.fg(Accent, "→ ") + &self.theme.fg(Accent, &self.theme.bold(label))
                } else {
                    format!("  {}", self.theme.fg(Text, label))
                };
                Rc::from(fit(&label, width))
            })
    }

    fn feedback(&mut self, width: usize, rows: usize) -> (Vec<Rc<str>>, Option<EditorLayout>) {
        if rows == 0 {
            return (Vec::new(), None);
        }
        if width == 0 {
            return (vec![Rc::from("")], None);
        }
        let mut output = Vec::new();
        if rows >= 2 {
            let up = self.label("tui.select.pageUp", "pageUp");
            let down = self.label("tui.select.pageDown", "pageDown");
            output.push(Rc::from(
                self.theme.fg(Accent, &self.theme.bold("Feedback"))
                    + &self
                        .theme
                        .fg(Dim, &format!(" · wheel/{up}/{down} scroll plan")),
            ));
        }
        let top = output.len();
        let editor_rows = rows - top;
        let lines = self.editor.render(width);
        let (visible, offset) = if lines.len() > editor_rows {
            let content = &lines[1..lines.len() - 1];
            let start = content
                .iter()
                .position(|line| line.contains(CURSOR_MARKER))
                .unwrap_or_default()
                .min(content.len().saturating_sub(editor_rows));
            (
                &content[start..(start + editor_rows).min(content.len())],
                start + 1,
            )
        } else {
            (&lines[..], 0)
        };
        output.extend(visible.iter().cloned());
        (
            output,
            Some(EditorLayout {
                top,
                width,
                height: visible.len(),
                offset,
                full_height: lines.len(),
            }),
        )
    }
}

impl Focusable for PlanReview {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, value: bool) {
        self.focused = value;
        self.editor.set_focused(value && self.editing);
    }
}

impl Component for PlanReview {
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
    fn invalidate(&mut self) {
        self.markdown.invalidate();
        self.editor.invalidate();
    }

    fn handle_input(&mut self, data: &str) {
        if self.closed {
            return;
        }
        self.error = None;
        if self.matches(data, "tui.select.cancel") {
            if self.editing {
                self.editing(false);
            } else {
                self.finish(None);
            }
            return;
        }
        for (binding, shortcut, sign) in [
            ("tui.select.pageUp", "ctrl+u", -1),
            ("tui.select.pageDown", "ctrl+d", 1),
        ] {
            if self.matches(data, binding) || !self.editing && key(data, shortcut) {
                self.scroll_by(self.viewport as isize * sign);
                return;
            }
        }
        if self.editing {
            self.editor.handle_input(data);
            let result = self.submission.borrow_mut().take();
            if let Some(feedback) = result {
                self.finish(Some(PlanResult {
                    action: PLAN_REVIEW_OPTIONS[1],
                    feedback: Some(feedback.clone()),
                }));
                if self.error.is_some() {
                    self.editor.set_text(&feedback);
                }
            }
            self.host.request_render();
            return;
        }
        if key(data, "home") || key(data, "end") {
            let anchored = key(data, "end");
            let scroll = if anchored { self.max_scroll() } else { 0 };
            if (self.anchored, self.scroll) != (anchored, scroll) {
                self.anchored = anchored;
                self.scroll = scroll;
                self.host.request_render();
            }
        } else if self.matches(data, "tui.select.up")
            || self.matches(data, "tui.select.down")
            || matches!(data, "k" | "j")
        {
            let up = self.matches(data, "tui.select.up") || data == "k";
            let next = self
                .selected
                .saturating_add_signed(if up { -1 } else { 1 })
                .min(2);
            if next != self.selected {
                self.selected = next;
                self.host.request_render();
            }
        } else if self.matches(data, "tui.select.confirm") || key(data, "enter") {
            if self.selected == 1 {
                self.editing(true);
            } else {
                self.finish(Some(PlanResult {
                    action: PLAN_REVIEW_OPTIONS[self.selected],
                    feedback: None,
                }));
            }
        }
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if self.closed {
            return None;
        }
        if event.kind == MouseEventType::Wheel {
            self.scroll_by(event.wheel_delta.unwrap_or_default().signum());
            return Some(MouseResponse::Direct(MouseResult {
                handled: true,
                ..Default::default()
            }));
        }
        let l = self.layout.as_ref().filter(|l| {
            self.editing
                && event.x >= 1
                && (event.x as usize) <= l.width
                && event.y >= l.top as isize
                && (event.y as usize) < l.top + l.height
        })?;
        self.editor.handle_mouse(MouseEvent {
            x: event.x - 1,
            y: event.y - l.top as isize + l.offset as isize,
            width: l.width,
            height: l.full_height,
            ..event
        })
    }

    fn render(&mut self, width: usize) -> Lines {
        self.layout = None;
        let width = width.max(1);
        let rows = self.host.terminal_rows().max(1);
        if rows == 1 {
            return lines([fit(&self.theme.fg(Border, &"─".repeat(width)), width)]);
        }
        let inner = width.saturating_sub(2);
        let inner_rows = rows - 2;
        let feedback = self
            .editing
            .then(|| self.feedback(inner, inner_rows.min(inner_rows.saturating_sub(3).max(1))));
        let action_rows = feedback.as_ref().map_or_else(
            || PLAN_REVIEW_OPTIONS.len().min(inner_rows),
            |(lines, _)| lines.len(),
        );
        let mut viewport = inner_rows.saturating_sub(action_rows);
        let header = viewport >= 2;
        viewport -= usize::from(header);
        let divider = !self.editing && viewport >= 2;
        viewport -= usize::from(divider);
        let hints = viewport >= 2;
        viewport -= usize::from(hints);
        let at_end = self.anchored && self.scroll == self.max_scroll();
        let content = if inner > 0 {
            self.markdown.render(inner)
        } else {
            lines(std::iter::empty::<String>())
        };
        self.length = content.len();
        self.viewport = viewport.max(1);
        self.scroll = if at_end {
            self.max_scroll()
        } else {
            self.scroll.min(self.max_scroll())
        };
        let t = &self.theme;
        let mut body: Vec<Rc<str>> = Vec::new();
        if header {
            let start = if self.length == 0 { 0 } else { self.scroll + 1 };
            let end = (self.scroll + self.viewport).min(self.length);
            body.push(Rc::from(
                t.fg(Accent, &t.bold("Review Prewalk plan"))
                    + &t.fg(Dim, &format!("  lines {start}-{end}/{}", self.length)),
            ));
        }
        body.extend(content.iter().skip(self.scroll).take(viewport).cloned());
        body.resize(usize::from(header) + viewport, Rc::from(""));
        if divider {
            body.push(Rc::from(t.fg(Border, &"─".repeat(inner))));
        }
        let feedback_top = body.len() + 1;
        if let Some((lines, layout)) = feedback {
            body.extend(lines);
            self.layout = layout;
        } else {
            body.extend(self.actions(inner, action_rows));
        }
        if hints {
            body.push(Rc::from(self.hints()));
        }
        let blanks = inner_rows.saturating_sub(body.len());
        if let Some(layout) = &mut self.layout {
            layout.top += feedback_top + blanks;
        }
        let body = std::iter::repeat_n("", blanks).chain(body.iter().map(AsRef::as_ref));
        if width == 1 {
            lines(
                std::iter::once(t.fg(Border, "╭"))
                    .chain(body.map(|s| fit(s, 1)))
                    .chain(std::iter::once(t.fg(Border, "╰"))),
            )
        } else {
            let rule = "─".repeat(inner);
            let edge = t.fg(Border, "│");
            lines(
                std::iter::once(t.fg(Border, &format!("╭{rule}╮")))
                    .chain(body.map(|s| format!("{edge}{}{edge}", fit(s, inner))))
                    .chain(std::iter::once(t.fg(Border, &format!("╰{rule}╯")))),
            )
        }
    }
}

pub fn sanitize_plan(s: &str) -> String {
    strip_terminal_sequences(s).replace("\r\n", "\n").replace('\r', "\n").replace(|c| matches!(c, '\x00'..='\x08' | '\x0b'..='\x0c' | '\x0e'..='\x1f' | '\x7f'..='\u{9f}'), " ")
}

fn fit(s: &str, width: usize) -> String {
    let mut line = truncate_to_width(s, width, "", true);
    line.extend(std::iter::repeat_n(
        ' ',
        width.saturating_sub(visible_width(&line)),
    ));
    line
}
