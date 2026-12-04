use std::{boxed::Box, rc::Rc};

use felan_tui_core::{
    Component, Lines, MouseButton, MouseEvent, MouseEventType, MouseResponse, MouseResult, lines,
    utils::{truncate_to_width, visible_width},
};
use felan_tui_input::{get_keybindings, get_select_page_index};

use crate::{Style, trim};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectItem {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

impl SelectItem {
    fn display_value(&self) -> &str {
        if self.label.is_empty() {
            &self.value
        } else {
            &self.label
        }
    }
}

#[derive(Clone)]
pub struct SelectListTheme {
    pub selected_prefix: Style,
    pub selected_text: Style,
    pub description: Style,
    pub scroll_info: Style,
    pub no_match: Style,
}

impl Default for SelectListTheme {
    fn default() -> Self {
        let identity: Style = Rc::new(str::to_owned);
        Self {
            selected_prefix: identity.clone(),
            selected_text: identity.clone(),
            description: identity.clone(),
            scroll_info: identity.clone(),
            no_match: identity,
        }
    }
}

pub struct SelectListTruncatePrimaryContext<'a> {
    pub text: &'a str,
    pub max_width: isize,
    pub column_width: isize,
    pub item: &'a SelectItem,
    pub is_selected: bool,
}

pub type TruncatePrimary = Rc<dyn Fn(SelectListTruncatePrimaryContext<'_>) -> String>;
pub type SelectItemCallback = Box<dyn FnMut(&SelectItem)>;

#[derive(Clone, Default)]
pub struct SelectListLayoutOptions {
    pub min_primary_column_width: Option<isize>,
    pub max_primary_column_width: Option<isize>,
    pub truncate_primary: Option<TruncatePrimary>,
}

struct PreparedItem {
    item: SelectItem,
    lowercase_value: Option<String>,
    single_line_description: Option<String>,
    primary_width: usize,
}

impl PreparedItem {
    fn new(item: SelectItem) -> Self {
        let lower = item.value.to_lowercase();
        let lowercase_value = (lower != item.value).then_some(lower);
        let single_line_description = item.description.as_deref().and_then(single_line);
        let primary_width = visible_width(item.display_value()) + 2;
        Self {
            item,
            lowercase_value,
            single_line_description,
            primary_width,
        }
    }

    fn description(&self) -> Option<&str> {
        self.single_line_description
            .as_deref()
            .or(self.item.description.as_deref())
    }
}

pub struct SelectList {
    items: Vec<PreparedItem>,
    filtered: Vec<usize>,
    selected_index: isize,
    mouse_pressed_index: Option<isize>,
    max_visible: usize,
    primary_column_width: usize,
    theme: SelectListTheme,
    layout: SelectListLayoutOptions,
    pub on_select: Option<SelectItemCallback>,
    pub on_cancel: Option<Box<dyn FnMut()>>,
    pub on_selection_change: Option<SelectItemCallback>,
}

impl SelectList {
    pub fn new(
        items: Vec<SelectItem>,
        max_visible: usize,
        theme: SelectListTheme,
        layout: SelectListLayoutOptions,
    ) -> Self {
        let mut list = Self {
            filtered: (0..items.len()).collect(),
            items: items.into_iter().map(PreparedItem::new).collect(),
            selected_index: 0,
            mouse_pressed_index: None,
            max_visible,
            primary_column_width: 0,
            theme,
            layout,
            on_select: None,
            on_cancel: None,
            on_selection_change: None,
        };
        list.measure_primary_column();
        list
    }

    pub fn set_filter(&mut self, filter: &str) {
        let filter = filter.to_lowercase();
        self.filtered.clear();
        self.filtered
            .extend(self.items.iter().enumerate().filter_map(|(i, item)| {
                let value = item.lowercase_value.as_deref().unwrap_or(&item.item.value);
                value.starts_with(&filter).then_some(i)
            }));
        self.selected_index = 0;
        self.measure_primary_column();
    }

    pub fn set_selected_index(&mut self, index: isize) {
        self.selected_index = index.min(self.filtered.len() as isize - 1).max(0);
    }

    pub fn get_selected_item(&self) -> Option<&SelectItem> {
        let index = *self.filtered.get(self.selected_index as usize)?;
        self.items.get(index).map(|prepared| &prepared.item)
    }

    fn measure_primary_column(&mut self) {
        let min = self
            .layout
            .min_primary_column_width
            .or(self.layout.max_primary_column_width)
            .unwrap_or(32);
        let max = self
            .layout
            .max_primary_column_width
            .or(self.layout.min_primary_column_width)
            .unwrap_or(32);
        self.primary_column_width = self
            .filtered
            .iter()
            .map(|&i| self.items[i].primary_width)
            .max()
            .unwrap_or(0)
            .clamp(min.min(max).max(1) as usize, min.max(max).max(1) as usize);
    }

    fn visible_range(&self) -> std::ops::Range<usize> {
        let start = (self.selected_index - (self.max_visible / 2) as isize)
            .min(self.filtered.len() as isize - self.max_visible as isize)
            .max(0) as usize;
        start..(start + self.max_visible).min(self.filtered.len())
    }

    fn truncate_primary(
        &self,
        item: &SelectItem,
        is_selected: bool,
        max_width: isize,
        column_width: isize,
    ) -> String {
        let text = item.display_value();
        let max_cells = max_width.max(0) as usize;
        let value = match &self.layout.truncate_primary {
            Some(truncate) => truncate(SelectListTruncatePrimaryContext {
                text,
                max_width,
                column_width,
                item,
                is_selected,
            }),
            None => truncate_to_width(text, max_cells, "", false),
        };
        truncate_to_width(&value, max_cells, "", false)
    }

    fn render_item(&self, prepared: &PreparedItem, selected: bool, width: usize) -> String {
        let item = &prepared.item;
        let prefix = if selected { "→ " } else { "  " };
        let prefix_width = visible_width(prefix);
        if width > 40
            && let Some(description) = prepared.description()
        {
            let desc = trim(description);
            if !desc.is_empty() {
                let column = self
                    .primary_column_width
                    .min(width - prefix_width - 4)
                    .max(1);
                let primary = self.truncate_primary(
                    item,
                    selected,
                    column.saturating_sub(2).max(1) as isize,
                    column as isize,
                );
                let primary_width = visible_width(&primary);
                let spacing = column.saturating_sub(primary_width).max(1);
                let remaining = width.saturating_sub(prefix_width + primary_width + spacing + 2);
                if remaining > 10 {
                    let desc = truncate_to_width(desc, remaining, "", false);
                    let trailing = format!("{}{desc}", " ".repeat(spacing));
                    if selected {
                        return (self.theme.selected_text)(&format!("{prefix}{primary}{trailing}"));
                    }
                    return format!("{prefix}{primary}{}", (self.theme.description)(&trailing));
                }
            }
        }
        let max_width = width as isize - prefix_width as isize - 2;
        let text = self.truncate_primary(item, selected, max_width, max_width);
        let line = format!("{prefix}{text}");
        if selected {
            (self.theme.selected_text)(&line)
        } else {
            line
        }
    }

    fn notify_selection_change(&mut self) {
        if let Some(&index) = self.filtered.get(self.selected_index as usize)
            && let Some(callback) = &mut self.on_selection_change
        {
            callback(&self.items[index].item);
        }
    }

    fn confirm(&mut self) {
        if let Some(&index) = self.filtered.get(self.selected_index as usize)
            && let Some(callback) = &mut self.on_select
        {
            callback(&self.items[index].item);
        }
    }
}

fn single_line(text: &str) -> Option<String> {
    if !text.contains(['\r', '\n']) {
        return None;
    }
    let mut result = String::with_capacity(text.len());
    let mut in_break = false;
    for ch in text.chars() {
        if matches!(ch, '\r' | '\n') {
            if !in_break {
                result.push(' ');
            }
            in_break = true;
        } else {
            result.push(ch);
            in_break = false;
        }
    }
    Some(result)
}

impl Component for SelectList {
    fn handles_input(&self) -> bool {
        true
    }
    fn captures_viewport_input(&self) -> bool {
        true
    }

    fn render(&mut self, width: usize) -> Lines {
        if self.filtered.is_empty() {
            return lines([(self.theme.no_match)("  No matching commands")]);
        }
        let range = self.visible_range();
        let has_scroll = range.start > 0 || range.end < self.filtered.len();
        let mut result = Vec::with_capacity(range.len() + usize::from(has_scroll));
        for i in range {
            result.push(self.render_item(
                &self.items[self.filtered[i]],
                i as isize == self.selected_index,
                width,
            ));
        }
        if has_scroll {
            let text = format!("  ({}/{})", self.selected_index + 1, self.filtered.len());
            result.push((self.theme.scroll_info)(&truncate_to_width(
                &text,
                width.saturating_sub(2),
                "",
                false,
            )));
        }
        lines(result)
    }

    fn handle_input(&mut self, data: &str) {
        enum Action {
            Up,
            Down,
            Page(isize),
            Confirm,
            Cancel,
        }
        let data = data.as_bytes();
        let action = {
            let bindings = get_keybindings();
            let kb = bindings
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let page = get_select_page_index(
                &kb,
                data,
                self.selected_index as f64,
                self.filtered.len() as f64,
                self.max_visible as f64,
            );
            if kb.matches(data, "tui.select.up") {
                Some(Action::Up)
            } else if kb.matches(data, "tui.select.down") {
                Some(Action::Down)
            } else if let Some(page) = page {
                Some(Action::Page(page as isize))
            } else if kb.matches(data, "tui.select.confirm") {
                Some(Action::Confirm)
            } else if kb.matches(data, "tui.select.cancel") {
                Some(Action::Cancel)
            } else {
                None
            }
        };
        let last = self.filtered.len() as isize - 1;
        match action {
            Some(Action::Up) => {
                self.selected_index = if self.selected_index == 0 {
                    last
                } else {
                    self.selected_index - 1
                };
                self.notify_selection_change();
            }
            Some(Action::Down) => {
                self.selected_index = if self.selected_index == last {
                    0
                } else {
                    self.selected_index + 1
                };
                self.notify_selection_change();
            }
            Some(Action::Page(index))
                if !self.filtered.is_empty() && index != self.selected_index =>
            {
                self.selected_index = index;
                self.notify_selection_change();
            }
            Some(Action::Confirm) => self.confirm(),
            Some(Action::Cancel) => {
                if let Some(callback) = &mut self.on_cancel {
                    callback();
                }
            }
            _ => {}
        }
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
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
            let index =
                (self.selected_index + delta.signum()).clamp(0, self.filtered.len() as isize - 1);
            let changed = self.selected_index != index;
            if changed {
                self.selected_index = index;
                self.notify_selection_change();
            }
            result.render = Some(changed);
        } else {
            if event.button != MouseButton::Left
                || !matches!(event.kind, MouseEventType::Press | MouseEventType::Click)
            {
                return None;
            }
            let range = self.visible_range();
            let index = range.start as isize + event.y;
            if !range.contains(&(index as usize)) {
                return None;
            }
            let (index, confirm) = if event.kind == MouseEventType::Press {
                self.mouse_pressed_index = Some(index);
                result.focus = true;
                (index, false)
            } else {
                (self.mouse_pressed_index.take().unwrap_or(index), true)
            };
            if self.selected_index != index {
                self.selected_index = index;
                self.notify_selection_change();
            }
            if confirm {
                self.confirm();
            }
        }
        Some(MouseResponse::Direct(result))
    }
}
