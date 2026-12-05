use std::{collections::HashMap, rc::Rc};

use felan_protocol::{Execution, ExecutionState};
use felan_tui_core::{
    Component, Focusable, Lines, MouseEvent, MouseResponse, TuiHostHandle, lines,
};
use felan_tui_editor::Editor;
use felan_tui_input::{SharedKeybindings, matches_key};
use felan_tui_view::subagents::transcript_components::ThemeSource;

use crate::{Clock, row::AgentRow};

pub struct AgentRailEditorOptions {
    pub host: TuiHostHandle,
    pub clock: Clock,
    pub theme: ThemeSource,
    pub keybindings: SharedKeybindings,
    pub open_agent: Rc<dyn Fn(&str)>,
    pub render_rail_in_editor: bool,
}

pub struct AgentRailEditor {
    editor: Editor,
    options: AgentRailEditorOptions,
    records: Vec<AgentRow>,
    rail_focused: bool,
    selected_index: usize,
}

impl AgentRailEditor {
    pub fn new(editor: Editor, options: AgentRailEditorOptions) -> Self {
        Self {
            editor,
            options,
            records: Vec::new(),
            rail_focused: false,
            selected_index: 0,
        }
    }

    pub fn editor(&self) -> &Editor {
        &self.editor
    }
    pub fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }
    pub fn is_rail_focused(&self) -> bool {
        self.rail_focused
    }
    pub fn rail_len(&self) -> usize {
        self.records.len()
    }

    pub fn set_activity(&mut self, id: &str, activity: Option<Rc<str>>) {
        if let Some(row) = self.records.iter_mut().find(|row| row.id() == id)
            && row.set_activity(activity)
        {
            self.options.host.request_render();
        }
    }

    pub fn set_records(&mut self, records: &[Rc<Execution>]) {
        let active = || {
            records
                .iter()
                .filter(|row| matches!(row.state, ExecutionState::Queued | ExecutionState::Running))
        };
        if self.records.len() == active().count()
            && self
                .records
                .iter()
                .zip(active())
                .all(|(row, execution)| Rc::ptr_eq(&row.execution, execution))
        {
            return;
        }
        let selected = self
            .records
            .get(self.selected_index)
            .map(|row| row.id().to_owned());
        let mut old: HashMap<_, _> = self
            .records
            .drain(..)
            .map(|row| (row.id().to_owned(), row))
            .collect();
        for execution in active() {
            let row = old
                .remove(&execution.id)
                .filter(|row| Rc::ptr_eq(execution, &row.execution))
                .unwrap_or_else(|| AgentRow::new(execution.clone()));
            self.records.push(row);
        }
        if self.records.is_empty() {
            self.rail_focused = false;
            self.selected_index = 0;
        } else {
            self.selected_index = self
                .records
                .iter()
                .position(|row| Some(row.id()) == selected.as_deref())
                .unwrap_or(self.selected_index.min(self.records.len() - 1));
        }
        self.options.host.request_render();
    }

    pub fn render_rail(&mut self, width: usize) -> Lines {
        if width == 0 {
            return lines(std::iter::empty::<String>());
        }
        let theme = (self.options.theme)();
        let now = (self.options.clock)();
        lines(self.records.iter_mut().enumerate().map(|(index, row)| {
            row.render(
                width,
                self.rail_focused && index == self.selected_index,
                &theme,
                now,
            )
        }))
    }
}

impl Component for AgentRailEditor {
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        self.editor.focusable()
    }
    fn captures_viewport_input(&self) -> bool {
        self.editor.captures_viewport_input()
    }
    fn invalidate(&mut self) {
        self.editor.invalidate();
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        self.editor.handle_mouse(event)
    }

    fn handle_input(&mut self, data: &str) {
        let (up, down, clipboard, exit) = {
            let keys = self
                .options
                .keybindings
                .read()
                .unwrap_or_else(|error| error.into_inner());
            let matches = |id| keys.matches(data.as_bytes(), id);
            (
                matches("tui.editor.cursorUp"),
                matches("tui.editor.cursorDown"),
                matches("app.clipboard.pasteImage"),
                matches("app.exit"),
            )
        };
        let key = |id| matches_key(data.as_bytes(), id);
        if self.rail_focused {
            if up {
                if self.selected_index == 0 {
                    self.rail_focused = false;
                } else {
                    self.selected_index -= 1;
                }
                self.options.host.request_render();
                return;
            }
            if down {
                self.selected_index = (self.selected_index + 1).min(self.records.len() - 1);
                self.options.host.request_render();
                return;
            }
            if key("enter") {
                (self.options.open_agent)(self.records[self.selected_index].id());
                return;
            }
            self.rail_focused = false;
            if key("escape") {
                self.options.host.request_render();
                return;
            }
        }

        let autocomplete = self.editor.is_showing_autocomplete();
        let menu_page_keys = autocomplete && {
            let keys = self
                .options
                .keybindings
                .read()
                .unwrap_or_else(|error| error.into_inner());
            ["tui.select.pageUp", "tui.select.pageDown"]
                .iter()
                .any(|id| keys.matches(data.as_bytes(), id))
        };
        let blocked = !menu_page_keys
            && (clipboard || exit && matches!(self.editor.lines(), [line] if line.is_empty()));
        if down && !autocomplete && !self.records.is_empty() {
            let cursor = self.editor.cursor();
            let previous = self.editor.lines().to_vec();
            if !blocked {
                self.editor.handle_input(data);
            }
            if self.editor.cursor() == cursor && self.editor.lines() == previous {
                self.rail_focused = true;
                self.selected_index = 0;
                self.options.host.request_render();
            }
        } else if !blocked {
            self.editor.handle_input(data);
        }
    }

    fn render(&mut self, width: usize) -> Lines {
        let Some(focus) = self.editor.focusable() else {
            return self.editor.render(width);
        };
        let focused = focus.focused();
        if self.rail_focused {
            focus.set_focused(false);
        }
        let content = self.editor.render(width);
        if let Some(focus) = self.editor.focusable() {
            focus.set_focused(focused);
        }
        let mut content = if self.rail_focused {
            hide_editor_cursor(content)
        } else {
            content
        };
        if self.options.render_rail_in_editor && !self.records.is_empty() {
            let rail = self.render_rail(width);
            content = lines(content.iter().chain(rail.iter()).cloned());
        }
        content
    }
}

fn hide_editor_cursor(content: Lines) -> Lines {
    for (index, line) in content.iter().enumerate() {
        let Some(start) = line.find("\x1b[7m") else {
            continue;
        };
        if let Some(end) = line[start + 4..].find("\x1b[0m") {
            let end = start + 4 + end;
            let mut rows = content.to_vec();
            rows[index] = format!(
                "{}{}{}",
                &line[..start],
                &line[start + 4..end],
                &line[end + 4..]
            )
            .into();
            return rows.into();
        }
        break;
    }
    content
}
