use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use felan_protocol::{Execution, ExecutionState};
use felan_tui_core::{
    Component, Focusable, Lines, MouseEvent, MouseEventType, MouseResponse, MouseResult,
    TuiHostHandle, lines,
    utils::{truncate_to_width, visible_width, wrap_text_with_ansi},
};
use felan_tui_editor::Input;
use felan_tui_input::{SharedKeybindings, matches_key};
use felan_tui_screen::{OverlayAnchor, OverlayOptions, SizeValue};
use felan_tui_view::{
    subagents::{
        agent_transcript::{AgentTranscript, ToolPresentation},
        transcript_components::TranscriptStyle,
        types::AgentViewTranscript,
    },
    theme::{Theme, ThemeColor},
};

use crate::{
    Clock,
    row::{AgentRow, activity_line, js_trim, transcript_text},
};

const MAX_RAIL_ROWS: usize = 5;

pub fn navigator_overlay_options() -> OverlayOptions {
    OverlayOptions {
        anchor: OverlayAnchor::TopLeft,
        width: Some(SizeValue::Percent(100.0)),
        max_height: Some(SizeValue::Percent(100.0)),
        ..Default::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavigatorEvent {
    Select(Option<String>),
    Close,
    Control {
        token: u64,
        execution_id: String,
        action: AgentControl,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentControl {
    Cancel { reason: &'static str },
    Steer { message: String },
}

pub type TranscriptSetup = Rc<dyn Fn(&mut AgentTranscript)>;

pub struct AgentNavigatorOptions {
    pub host: TuiHostHandle,
    pub clock: Clock,
    pub style: TranscriptStyle,
    pub keybindings: SharedKeybindings,
    pub darwin: bool,
    pub tool_presentation: ToolPresentation,
    pub setup_transcript: Option<TranscriptSetup>,
    pub on_event: Rc<dyn Fn(NavigatorEvent)>,
}

pub struct AgentNavigator {
    options: AgentNavigatorOptions,
    records: Vec<AgentRow>,
    indices: HashMap<String, usize>,
    selected: Option<usize>,
    transcript: Option<AgentTranscript>,
    projection: Option<Rc<AgentViewTranscript>>,
    transcript_status: Option<String>,
    transcript_lines: Option<(usize, Lines)>,
    focused: bool,
    input_focused: bool,
    input: Input,
    submitted: Rc<RefCell<Option<String>>>,
    input_cancelled: Rc<Cell<bool>>,
    host_status: Option<String>,
    status: String,
    closed: bool,
    scroll_offset: usize,
    auto_scroll: bool,
    content_length: usize,
    viewport_height: usize,
    control: Option<PendingControl>,
    control_token: u64,
}

struct PendingControl {
    token: u64,
    id: String,
    label: String,
    draft: Option<String>,
}

impl AgentNavigator {
    pub fn new(
        options: AgentNavigatorOptions,
        records: &[Rc<Execution>],
        initial: Option<&str>,
    ) -> Self {
        let submitted = Rc::<RefCell<Option<String>>>::default();
        let submit = submitted.clone();
        let input_cancelled = Rc::<Cell<bool>>::default();
        let cancel = input_cancelled.clone();
        let mut input = Input::default();
        input.on_submit = Some(Box::new(move |value| {
            *submit.borrow_mut() = Some(value.to_owned())
        }));
        input.on_escape = Some(Box::new(move || cancel.set(true)));
        let mut view = Self {
            options,
            records: Vec::new(),
            indices: HashMap::new(),
            selected: None,
            transcript: None,
            projection: None,
            transcript_status: None,
            transcript_lines: None,
            focused: false,
            input_focused: false,
            input,
            submitted,
            input_cancelled,
            host_status: None,
            status: String::new(),
            closed: false,
            scroll_offset: 0,
            auto_scroll: true,
            content_length: 0,
            viewport_height: 1,
            control: None,
            control_token: 0,
        };
        view.replace_records(records);
        view.select(
            initial
                .and_then(|id| view.indices.get(id).copied())
                .or_else(|| view.initial_selection()),
        );
        view
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected.map(|index| self.records[index].id())
    }

    pub fn set_records(&mut self, records: &[Rc<Execution>]) {
        if self.closed
            || (self.records.len() == records.len()
                && self
                    .records
                    .iter()
                    .zip(records)
                    .all(|(row, execution)| Rc::ptr_eq(&row.execution, execution)))
        {
            return;
        }
        let previous = self
            .selected
            .map(|index| self.records[index].execution.clone());
        let index = self.selected.unwrap_or_default();
        self.replace_records(records);
        let previous_id = previous.as_ref().map(|execution| execution.id.as_str());
        let selected = match previous_id {
            Some(id) => self.indices.get(id).copied().or_else(|| {
                self.records
                    .len()
                    .checked_sub(1)
                    .map(|last| index.min(last))
            }),
            None => self.initial_selection(),
        };
        self.selected = selected;
        if self.selected_id() != previous_id {
            self.selection_changed();
        } else if self.input_focused && !self.can_steer() {
            self.focus_navigation(true);
        }
        if self.projection.is_none()
            && let (Some(previous), Some(index)) = (&previous, self.selected)
            && !Rc::ptr_eq(previous, &self.records[index].execution)
        {
            self.transcript_lines = None;
        }
        self.request_render();
    }

    fn replace_records(&mut self, records: &[Rc<Execution>]) {
        let mut old: HashMap<_, _> = self
            .records
            .drain(..)
            .map(|row| (row.id().to_owned(), row))
            .collect();
        self.indices.clear();
        for execution in records {
            if self.indices.contains_key(&execution.id) {
                continue;
            }
            self.indices
                .insert(execution.id.clone(), self.records.len());
            let row = match old.remove(&execution.id) {
                Some(row) if Rc::ptr_eq(&row.execution, execution) => row,
                previous => {
                    let mut row = AgentRow::new(execution.clone());
                    row.activity = previous.and_then(|previous| previous.activity);
                    row
                }
            };
            self.records.push(row);
        }
    }

    pub fn set_activity(&mut self, id: &str, activity: Option<Rc<str>>) {
        if !self.closed
            && let Some(&index) = self.indices.get(id)
            && self.records[index].set_activity(activity)
            && self.records[index].is_active()
        {
            self.request_render();
        }
    }

    pub fn set_status(&mut self, status: Option<&str>) {
        let status = status
            .filter(|status| !status.is_empty())
            .map(|status| activity_line(status).into_owned());
        if !self.closed && status != self.host_status {
            self.host_status = status;
            self.request_render();
        }
    }

    pub fn set_transcript(
        &mut self,
        id: &str,
        projection: Option<Rc<AgentViewTranscript>>,
        status: Option<&str>,
    ) {
        if self.closed || self.selected_id() != Some(id) {
            return;
        }
        let status = status
            .filter(|text| !text.is_empty())
            .map(|text| activity_line(text).into_owned());
        let changed = match (&self.projection, &projection) {
            (None, None) => false,
            (Some(old), Some(new)) => !Rc::ptr_eq(old, new),
            _ => true,
        };
        if !changed && self.transcript_status == status {
            return;
        }
        self.transcript_status = status;
        self.transcript_lines = None;
        if changed {
            self.projection = projection;
            match self.projection.clone() {
                Some(projection) if projection.agent_id == id => {
                    let options = &self.options;
                    let transcript = self.transcript.get_or_insert_with(|| {
                        let host = options.host.clone();
                        let mut transcript = AgentTranscript::new(
                            options.style.clone(),
                            options.keybindings.clone(),
                            options.darwin,
                            Rc::new(move || host.request_render()),
                            options.tool_presentation.clone(),
                        );
                        if let Some(setup) = &options.setup_transcript {
                            setup(&mut transcript);
                        }
                        transcript
                    });
                    transcript.show_projection(projection, (options.clock)() as f64);
                }
                Some(_) => {
                    self.transcript = None;
                    self.status =
                        "Unable to render transcript: Transcript identity mismatch.".into();
                }
                None => self.transcript = None,
            }
        }
        self.request_render();
    }

    pub fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            (self.options.on_event)(NavigatorEvent::Close);
        }
    }

    pub fn dispose(&mut self) {
        self.closed = true;
        self.focus_navigation(true);
        self.transcript = None;
        self.projection = None;
        self.transcript_lines = None;
        self.control = None;
        if self.selected.take().is_some() {
            (self.options.on_event)(NavigatorEvent::Select(None));
        }
    }

    pub fn complete_control(&mut self, token: u64, result: Result<(), &str>) {
        if self.closed
            || self
                .control
                .as_ref()
                .is_none_or(|pending| pending.token != token)
        {
            return;
        }
        let Some(pending) = self.control.take() else {
            return;
        };
        self.status = match (result, &pending.draft) {
            (Err(error), _) => activity_line(error).into_owned(),
            (Ok(()), None) => format!("Stopped {}.", pending.label),
            (Ok(()), Some(draft)) => {
                if self.selected_id() == Some(&pending.id) && self.input.value() == draft {
                    self.input.set_value("");
                }
                format!("Message sent to {}.", pending.label)
            }
        };
        self.request_render();
    }

    fn initial_selection(&self) -> Option<usize> {
        self.records
            .iter()
            .position(AgentRow::is_active)
            .or_else(|| (!self.records.is_empty()).then_some(0))
    }

    fn select(&mut self, next: Option<usize>) {
        if next != self.selected {
            self.selected = next;
            self.selection_changed();
        }
    }

    fn selection_changed(&mut self) {
        self.focus_navigation(true);
        self.status.clear();
        self.transcript = None;
        self.projection = None;
        self.transcript_status = None;
        self.transcript_lines = None;
        self.scroll_offset = 0;
        self.auto_scroll = true;
        (self.options.on_event)(NavigatorEvent::Select(
            self.selected_id().map(str::to_owned),
        ));
    }

    fn request_render(&self) {
        self.options.host.request_render();
    }

    fn can_steer(&self) -> bool {
        self.selected
            .is_some_and(|index| self.records[index].execution.state == ExecutionState::Running)
    }

    fn move_selection(&mut self, delta: isize) {
        if let Some(index) = self.selected {
            self.select(Some(
                index
                    .saturating_add_signed(delta)
                    .min(self.records.len() - 1),
            ));
        }
    }

    fn focus_input(&mut self) {
        if self.can_steer() && self.options.host.terminal_rows() >= 5 {
            self.input_focused = true;
            self.input.set_focused(self.focused);
        }
    }

    fn focus_navigation(&mut self, clear: bool) {
        self.input_focused = false;
        self.input.set_focused(false);
        if clear {
            self.input.set_value("");
        }
    }

    fn stop_selected(&mut self) {
        if self.control.is_some() {
            return;
        }
        let Some(index) = self.selected else {
            self.status = "Select a running or queued subagent first.".into();
            return;
        };
        if !self.records[index].is_active() {
            self.status = format!(
                "Subagent is {}.",
                self.records[index].execution.state.as_str()
            );
            return;
        }
        self.start_control(
            index,
            None,
            AgentControl::Cancel {
                reason: "Stopped from the agent navigator",
            },
        );
    }

    fn submit_steer(&mut self, draft: String) {
        let message = js_trim(&draft);
        if self.control.is_some() || !self.can_steer() || message.is_empty() {
            return;
        }
        if let Some(index) = self.selected {
            let message = message.to_owned();
            self.start_control(index, Some(draft), AgentControl::Steer { message });
        }
    }

    fn start_control(&mut self, index: usize, draft: Option<String>, action: AgentControl) {
        let row = &self.records[index];
        let (id, label) = (row.id().to_owned(), row.label().to_owned());
        self.status = if draft.is_some() {
            format!("Sending message to {label}…")
        } else {
            format!("Stopping {label}…")
        };
        self.control_token = self.control_token.wrapping_add(1);
        let token = self.control_token;
        self.control = Some(PendingControl {
            token,
            id: id.clone(),
            label,
            draft,
        });
        (self.options.on_event)(NavigatorEvent::Control {
            token,
            execution_id: id,
            action,
        });
    }

    fn scroll_by(&mut self, delta: isize) {
        let max = self.content_length.saturating_sub(self.viewport_height);
        self.scroll_offset = self.scroll_offset.saturating_add_signed(delta).min(max);
        self.auto_scroll = self.scroll_offset >= max;
    }

    fn content(&mut self, width: usize, theme: &Theme) -> Lines {
        if let Some((cached_width, content)) = &self.transcript_lines
            && *cached_width == width
        {
            return content.clone();
        }
        let content = match (self.selected, &mut self.transcript) {
            (Some(_), Some(transcript)) => transcript.render(width),
            (Some(index), None) if self.projection.is_none() => {
                let selected = &self.records[index].execution;
                if let Some(status) = &self.transcript_status {
                    lines([theme.fg(ThemeColor::Dim, status)])
                } else if let Some(result) = &selected.result {
                    if let Some(error) = &result.error
                        && !error.is_empty()
                        && result.text.is_empty()
                    {
                        lines([theme.fg(ThemeColor::Error, &transcript_text(error))])
                    } else {
                        lines(
                            transcript_text(&result.text)
                                .split('\n')
                                .flat_map(|line| wrap_text_with_ansi(line, width)),
                        )
                    }
                } else {
                    let message = if selected.state == ExecutionState::Queued {
                        "Waiting for an execution slot…".into()
                    } else {
                        format!("Session unavailable ({}).", selected.state.as_str())
                    };
                    lines([theme.fg(ThemeColor::Dim, &message)])
                }
            }
            (None, _) => lines([theme.fg(
                ThemeColor::Dim,
                "No subagents to show. Press Esc/q to close.",
            )]),
            (Some(_), None) => lines(std::iter::empty::<String>()),
        };
        let content = if content.is_empty() {
            lines([theme.fg(ThemeColor::Dim, "Waiting for the first message…")])
        } else {
            content
        };
        self.transcript_lines = Some((width, content.clone()));
        content
    }

    fn render_rail(
        &mut self,
        width: usize,
        count: usize,
        theme: &Rc<Theme>,
        now: i64,
        lines: &mut Vec<Rc<str>>,
    ) {
        if count == 0 {
            return;
        }
        let selected = self.selected.unwrap_or_default();
        let start = selected
            .saturating_sub(count / 2)
            .min(self.records.len() - count);
        let end = start + count;
        let below = self.records.len() - end;
        for (offset, record) in self.records[start..end].iter_mut().enumerate() {
            let index = start + offset;
            let mut indicators = String::new();
            if index == start && start > 0 {
                indicators = format!("↑{start} ");
            }
            if index + 1 == end && below > 0 {
                indicators.push_str(&format!("↓{below} "));
            }
            let indicator = if indicators.is_empty() {
                indicators
            } else {
                theme.fg(ThemeColor::Dim, &indicators)
            };
            let row = record.render(
                width.saturating_sub(visible_width(&indicator)),
                index == selected,
                theme,
                now,
            );
            lines.push(if indicator.is_empty() {
                row
            } else {
                (indicator + &row).into()
            });
        }
    }

    fn render_hints(&self, theme: &Theme) -> String {
        let hint = |key, label| {
            format!(
                "{} {}",
                theme.fg(ThemeColor::Accent, key),
                theme.fg(ThemeColor::Dim, label)
            )
        };
        let mut hints = vec![
            hint("↑↓", "select"),
            hint("Enter/Tab", "view/message"),
            hint("wheel/PgUp/PgDn", "scroll"),
        ];
        if let Some(transcript) = &self.transcript {
            let (tools, thinking) = transcript.toggle_hints();
            hints.extend([tools, thinking]);
        }
        hints.extend([hint("x", "stop"), hint("q/Esc", "close")]);
        hints.join(&theme.fg(ThemeColor::Dim, " · "))
    }
}

impl Focusable for AgentNavigator {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, value: bool) {
        self.focused = value;
        self.input.set_focused(value && self.input_focused);
    }
}

impl Component for AgentNavigator {
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }

    fn handle_input(&mut self, data: &str) {
        if self.closed {
            return;
        }
        let key = |id| matches_key(data.as_bytes(), id);
        if key("escape") {
            self.close();
            return;
        }
        if self.input_focused {
            if key("tab") {
                self.focus_navigation(false);
            } else {
                self.input.handle_input(data);
                if self.input_cancelled.replace(false) {
                    self.close();
                }
                let submitted = self.submitted.borrow_mut().take();
                if let Some(value) = submitted {
                    self.submit_steer(value);
                }
            }
        } else if let Some(transcript) = &mut self.transcript
            && {
                let keys = self
                    .options
                    .keybindings
                    .read()
                    .unwrap_or_else(|error| error.into_inner());
                ["app.tools.expand", "app.thinking.toggle"]
                    .iter()
                    .any(|id| keys.matches(data.as_bytes(), id))
            }
        {
            transcript.handle_input(data);
            self.transcript_lines = None;
            return;
        } else if key("up") || key("k") {
            self.move_selection(-1);
        } else if key("down") || key("j") {
            self.move_selection(1);
        } else if key("pageUp") {
            self.scroll_by(-(self.viewport_height as isize));
        } else if key("pageDown") {
            self.scroll_by(self.viewport_height as isize);
        } else if key("home") {
            self.auto_scroll = false;
            self.scroll_offset = 0;
        } else if key("end") {
            self.auto_scroll = true;
        } else if key("enter") || key("tab") {
            self.focus_input();
        } else if key("q") {
            self.close();
        } else if key("x") || key("s") {
            self.stop_selected();
        } else {
            return;
        }
        self.request_render();
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if self.closed || event.kind != MouseEventType::Wheel {
            return None;
        }
        self.scroll_by(event.wheel_delta.unwrap_or(0).signum());
        Some(MouseResponse::Direct(MouseResult {
            handled: true,
            ..Default::default()
        }))
    }

    fn invalidate(&mut self) {
        if let Some(transcript) = &mut self.transcript {
            transcript.invalidate();
        }
        self.transcript_lines = None;
    }

    fn render(&mut self, width: usize) -> Lines {
        if width == 0 {
            return lines(std::iter::empty::<String>());
        }
        let theme = (self.options.style.theme)();
        let now = (self.options.clock)();
        let content_width = width.saturating_sub(2).max(1);
        let rows = self.options.host.terminal_rows().saturating_sub(2).max(1);
        if self.input_focused && rows < 5 {
            self.focus_navigation(true);
        }
        let can_steer = self.can_steer();
        let status = if self.status.is_empty() {
            self.host_status.as_deref()
        } else {
            Some(&*self.status)
        };
        let show_status = status.is_some() && rows >= 7;
        let show_prompt = can_steer && rows >= 5;
        let show_divider = rows >= 6;
        let show_hints = rows >= 4;
        let budget = rows
            - 1
            - usize::from(show_status)
            - usize::from(show_prompt)
            - usize::from(show_divider)
            - usize::from(show_hints);
        let rail_rows = MAX_RAIL_ROWS
            .min(self.records.len())
            .min(budget.saturating_sub(1));
        let viewport = budget - rail_rows;
        self.viewport_height = viewport.max(1);
        let header = self.selected.map_or_else(
            || {
                theme.bold("Agent navigator")
                    + &theme.fg(ThemeColor::Dim, " · no subagents · Esc closes")
            },
            |index| self.records[index].header(content_width, &theme, now),
        );
        let mut body: Vec<Rc<str>> = Vec::with_capacity(rows);
        body.push(header.into());
        if let Some(status) = status.filter(|_| show_status) {
            body.push(theme.fg(ThemeColor::Warning, status).into());
        }
        if viewport > 0 {
            let content = self.content(content_width, &theme);
            self.content_length = content.len();
            let max_scroll = content.len().saturating_sub(viewport);
            self.scroll_offset = if self.auto_scroll {
                max_scroll
            } else {
                self.scroll_offset.min(max_scroll)
            };
            let view =
                &content[self.scroll_offset..(self.scroll_offset + viewport).min(content.len())];
            body.extend(view.iter().cloned());
            body.extend(std::iter::repeat_n(Rc::from(""), viewport - view.len()));
        }
        if show_divider {
            body.push(
                theme
                    .fg(ThemeColor::Border, &"─".repeat(content_width))
                    .into(),
            );
        }
        if show_prompt && let Some(index) = self.selected {
            let full = format!("Message {}… ", self.records[index].label());
            let label = if visible_width(&full) <= content_width.saturating_sub(4).max(1) {
                &full
            } else {
                "> "
            };
            let label = theme.fg(ThemeColor::Accent, label);
            let input_width = content_width.saturating_sub(visible_width(&label)).max(1);
            let input = self.input.render(input_width);
            body.push((label + input.first().map_or("", Rc::as_ref)).into());
        }
        self.render_rail(content_width, rail_rows, &theme, now, &mut body);
        if show_hints {
            body.push(self.render_hints(&theme).into());
        }
        let bar = theme.fg(ThemeColor::Border, "│");
        let edge = "─".repeat(content_width);
        let top = theme.fg(ThemeColor::Border, &format!("╭{edge}╮"));
        let bottom = theme.fg(ThemeColor::Border, &format!("╰{edge}╯"));
        lines(
            std::iter::once(top)
                .chain(body.into_iter().map(|line| {
                    let fitted = truncate_to_width(&line, content_width, "...", true);
                    let framed = truncate_to_width(&fitted, content_width, "", true);
                    format!("{bar}{framed}{bar}")
                }))
                .chain(std::iter::once(bottom)),
        )
    }
}
