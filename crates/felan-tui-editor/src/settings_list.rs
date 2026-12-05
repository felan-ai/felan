use std::{cell::RefCell, ops::Range, rc::Rc};

use felan_tui_core::{
    Component, ComponentHandle, Lines, MouseButton, MouseEvent, MouseEventType, MouseResponse,
    MouseResult,
    fuzzy::fuzzy_filter,
    lines,
    utils::{truncate_to_width, visible_width, wrap_text_with_ansi},
};
use felan_tui_input::{get_keybindings, get_select_page_index};
use felan_tui_widgets::Style;

use crate::Input;

pub type SettingStyle = Rc<dyn Fn(&str, bool) -> String>;
pub type SettingChange = Box<dyn FnMut(&str, &str)>;
pub type SettingSubmenu = Rc<dyn Fn(&str, SubmenuDone) -> ComponentHandle>;
pub type SubmenuDone = Box<dyn FnOnce(SubmenuClose)>;

#[derive(Default)]
pub struct SubmenuClose {
    pub selected_value: Option<String>,
    pub navigate_to: Option<String>,
}

pub struct SettingItem {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub current_value: String,
    pub values: Vec<String>,
    pub submenu: Option<SettingSubmenu>,
}

impl SettingItem {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        current_value: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: None,
            current_value: current_value.into(),
            values: Vec::new(),
            submenu: None,
        }
    }
}

pub struct SettingsListTheme {
    pub cursor: String,
    pub label: SettingStyle,
    pub value: SettingStyle,
    pub description: Style,
    pub hint: Style,
}

impl Default for SettingsListTheme {
    fn default() -> Self {
        Self {
            cursor: "> ".into(),
            label: Rc::new(|s, _| s.to_owned()),
            value: Rc::new(|s, _| s.to_owned()),
            description: Rc::new(str::to_owned),
            hint: Rc::new(str::to_owned),
        }
    }
}

struct OpenSubmenu {
    child: ComponentHandle,
    close: Rc<RefCell<Option<SubmenuClose>>>,
    item: usize,
    selected: usize,
}

pub struct SettingsList {
    items: Vec<SettingItem>,
    filtered: Vec<usize>,
    theme: SettingsListTheme,
    selected: usize,
    pressed: Option<usize>,
    max_visible: usize,
    search: Option<Input>,
    submenu: Option<OpenSubmenu>,
    pub on_change: SettingChange,
    pub on_cancel: Box<dyn FnMut()>,
}

impl SettingsList {
    pub fn new(
        items: Vec<SettingItem>,
        max_visible: usize,
        theme: SettingsListTheme,
        on_change: SettingChange,
        on_cancel: Box<dyn FnMut()>,
        enable_search: bool,
    ) -> Self {
        Self {
            filtered: (0..items.len()).collect(),
            items,
            theme,
            selected: 0,
            pressed: None,
            max_visible,
            search: enable_search.then(Input::default),
            submenu: None,
            on_change,
            on_cancel,
        }
    }

    pub fn update_value(&mut self, id: &str, value: &str) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.current_value = value.to_owned();
        }
    }

    pub fn select_item(&mut self, id: &str) {
        if let Some(i) = self.filtered.iter().position(|&i| self.items[i].id == id) {
            self.selected = i;
        }
    }

    pub fn selected_item(&self) -> Option<&SettingItem> {
        self.filtered.get(self.selected).map(|&i| &self.items[i])
    }

    pub fn search_cursor(&self) -> Option<usize> {
        self.search.as_ref().map(Input::cursor)
    }

    pub fn query(&self) -> Option<&str> {
        self.search.as_ref().map(Input::value)
    }

    fn visible_range(&self) -> Range<usize> {
        let count = self.filtered.len();
        let start = self
            .selected
            .saturating_sub(self.max_visible / 2)
            .min(count.saturating_sub(self.max_visible));
        start..(start + self.max_visible).min(count)
    }

    fn activate(&mut self) {
        let Some(&i) = self.filtered.get(self.selected) else {
            return;
        };
        let item = &mut self.items[i];
        if let Some(submenu) = &item.submenu {
            let close = Rc::new(RefCell::new(None));
            let pending = close.clone();
            let child = submenu(
                &item.current_value,
                Box::new(move |result| {
                    *pending.borrow_mut() = Some(result);
                }),
            );
            self.submenu = Some(OpenSubmenu {
                child,
                close,
                item: i,
                selected: self.selected,
            });
        } else if !item.values.is_empty() {
            let next = item
                .values
                .iter()
                .position(|value| *value == item.current_value)
                .map_or(0, |i| (i + 1) % item.values.len());
            item.current_value.clone_from(&item.values[next]);
            (self.on_change)(&item.id, &item.current_value);
        }
    }

    fn finish_submenu(&mut self) {
        let Some(open) = &self.submenu else { return };
        let Some(close) = open.close.borrow_mut().take() else {
            return;
        };
        let item = &mut self.items[open.item];
        if let Some(value) = close.selected_value {
            item.current_value = value;
            (self.on_change)(&item.id, &item.current_value);
        }
        let selected = open.selected;
        self.submenu = None;
        if let Some(id) = close.navigate_to {
            self.select_item(&id);
            self.activate();
        } else {
            self.selected = selected;
        }
    }

    fn hint(&self, result: &mut Vec<Rc<str>>, width: usize) {
        let kb = get_keybindings();
        let kb = kb.read().unwrap_or_else(|e| e.into_inner());
        let mut confirm = kb.get_keys("tui.select.confirm").to_vec();
        confirm.push("space".into());
        let intro = if self.search.is_some() {
            "  Type to search · "
        } else {
            "  "
        };
        let text = format!(
            "{intro}{} to change · {} to cancel",
            confirm.join("/"),
            kb.get_keys("tui.select.cancel").join("/")
        );
        drop(kb);
        result.push(Rc::from(""));
        result.push(truncate_to_width(&(self.theme.hint)(&text), width, "...", false).into());
    }
}

impl Component for SettingsList {
    fn handles_input(&self) -> bool {
        true
    }
    fn captures_viewport_input(&self) -> bool {
        true
    }

    fn invalidate(&mut self) {
        if let Some(open) = &self.submenu {
            open.child.borrow_mut().invalidate();
        }
    }

    fn render(&mut self, width: usize) -> Lines {
        self.finish_submenu();
        if let Some(open) = &self.submenu {
            return open.child.borrow_mut().render(width);
        }
        let mut result = Vec::new();
        if let Some(search) = &mut self.search {
            result.extend(search.render(width).iter().cloned());
            result.push(Rc::from(""));
        }
        if self.items.is_empty() {
            result.push((self.theme.hint)("  No settings available").into());
            if self.search.is_some() {
                self.hint(&mut result, width);
            }
            return lines(result);
        }
        if self.filtered.is_empty() {
            result.push(
                truncate_to_width(
                    &(self.theme.hint)("  No matching settings"),
                    width,
                    "...",
                    false,
                )
                .into(),
            );
            self.hint(&mut result, width);
            return lines(result);
        }
        let range = self.visible_range();
        let label_width = self
            .items
            .iter()
            .map(|item| visible_width(&item.label))
            .max()
            .unwrap_or(0)
            .min(36);
        for (i, &index) in self.filtered[range.clone()].iter().enumerate() {
            let selected = i + range.start == self.selected;
            let item = &self.items[index];
            let prefix = if selected { &self.theme.cursor } else { "  " };
            let pad = " ".repeat(label_width.saturating_sub(visible_width(&item.label)));
            let label = (self.theme.label)(&format!("{}{pad}", item.label), selected);
            let value_width = width.saturating_sub(visible_width(prefix) + label_width + 4);
            let value = (self.theme.value)(
                &truncate_to_width(&item.current_value, value_width, "", false),
                selected,
            );
            result.push(
                truncate_to_width(&format!("{prefix}{label}  {value}"), width, "...", false).into(),
            );
        }
        if range.start > 0 || range.end < self.filtered.len() {
            let scroll = format!("  ({}/{})", self.selected + 1, self.filtered.len());
            result.push(
                (self.theme.hint)(&truncate_to_width(
                    &scroll,
                    width.saturating_sub(2),
                    "",
                    false,
                ))
                .into(),
            );
        }
        if let Some(desc) = self
            .selected_item()
            .and_then(|item| item.description.as_ref())
            .filter(|s| !s.is_empty())
        {
            result.push(Rc::from(""));
            result.extend(
                wrap_text_with_ansi(desc, width.saturating_sub(4))
                    .iter()
                    .map(|line| Rc::from((self.theme.description)(&format!("  {line}")))),
            );
        }
        self.hint(&mut result, width);
        lines(result)
    }

    fn handle_input(&mut self, data: &str) {
        self.finish_submenu();
        if let Some(open) = &self.submenu {
            open.child.borrow_mut().handle_input(data);
            self.finish_submenu();
            return;
        }
        let count = self.filtered.len();
        let kb = get_keybindings();
        let kb = kb.read().unwrap_or_else(|e| e.into_inner());
        let m = |id| kb.matches(data.as_bytes(), id);
        let next = if m("tui.select.up") {
            if self.selected == 0 {
                count.saturating_sub(1)
            } else {
                self.selected - 1
            }
        } else if m("tui.select.down") {
            if self.selected + 1 >= count {
                0
            } else {
                self.selected + 1
            }
        } else if let Some(next) = get_select_page_index(
            &kb,
            data.as_bytes(),
            self.selected as f64,
            count as f64,
            self.max_visible as f64,
        ) {
            next as usize
        } else {
            let confirm = m("tui.select.confirm");
            let cancel = m("tui.select.cancel");
            drop(kb);
            if confirm || (data == " " && self.query().is_none_or(str::is_empty)) {
                self.activate();
            } else if cancel {
                (self.on_cancel)();
            } else if let Some(search) = &mut self.search {
                let prev = search.shared_value();
                search.handle_input(data);
                if &**prev != search.value() {
                    let indexed: Vec<_> = self.items.iter().enumerate().collect();
                    self.filtered = fuzzy_filter(&indexed, search.value(), |(_, item)| &item.label)
                        .into_iter()
                        .map(|&(i, _)| i)
                        .collect();
                    self.selected = 0;
                }
            }
            return;
        };
        if count > 0 {
            self.selected = next;
        }
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        self.finish_submenu();
        if let Some(open) = &self.submenu {
            let response = open.child.borrow_mut().handle_mouse(event);
            self.finish_submenu();
            return response.map(focus_mouse);
        }
        if let Some(search) = &mut self.search {
            if event.y == 0 {
                return search.handle_mouse(event).map(focus_mouse);
            }
            if event.y == 1 {
                return None;
            }
        }
        if self.filtered.is_empty() {
            return None;
        }
        let mut result = MouseResult {
            handled: true,
            ..MouseResult::default()
        };
        if event.kind == MouseEventType::Wheel
            && let Some(delta) = event.wheel_delta.filter(|&d| d != 0)
        {
            let next = self
                .selected
                .saturating_add_signed(delta.signum())
                .min(self.filtered.len() - 1);
            result.render = Some(next != self.selected);
            self.selected = next;
        } else {
            if event.button != MouseButton::Left
                || !matches!(event.kind, MouseEventType::Press | MouseEventType::Click)
            {
                return None;
            }
            let range = self.visible_range();
            let index = (range.start as isize + event.y - if self.search.is_some() { 2 } else { 0 })
                as usize;
            if !range.contains(&index) {
                return None;
            }
            if event.kind == MouseEventType::Press {
                self.pressed = Some(index);
                self.selected = index;
                result.focus = true;
            } else {
                self.selected = self.pressed.take().unwrap_or(index);
                self.activate();
            }
        }
        Some(MouseResponse::Direct(result))
    }
}

pub(crate) fn focus_mouse(mut response: MouseResponse) -> MouseResponse {
    match &mut response {
        MouseResponse::Direct(result) => result.focus = true,
        MouseResponse::Forwarded(dispatch) => dispatch.result.focus = true,
    }
    response
}
