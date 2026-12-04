use std::{cell::RefCell, rc::Rc};

use felan_tui_core::{Component, Lines, component_handle, erase_component, lines};
use felan_tui_editor::{SettingItem, SettingsList, SettingsListTheme, SubmenuClose};
use felan_tui_view::theme::{Appearance, ThemeColor, client_select_list_theme};
use felan_tui_widgets::{SelectItem, SelectList, SelectListLayoutOptions, Text};
use icu_collator::Collator;

use crate::dialogs::{ThemeSource, choice};

pub type ThemePreview = Rc<dyn Fn(Option<&str>)>;
pub type ThemeAppearance = Rc<dyn Fn() -> Appearance>;

#[derive(Clone)]
pub struct ThemePickerCallbacks {
    pub preview: ThemePreview,
    pub save: Rc<dyn Fn(String)>,
    pub cancel: Rc<dyn Fn()>,
    pub changed: Rc<dyn Fn()>,
}

struct PickerState {
    names: Vec<String>,
    pair: RefCell<[String; 2]>,
    theme: ThemeSource,
    appearance: ThemeAppearance,
    callbacks: ThemePickerCallbacks,
    next: RefCell<Option<Mode>>,
}

impl PickerState {
    fn pair(&self) -> String {
        let values = self.pair.borrow();
        format!("{}/{}", values[0], values[1])
    }

    fn preview_candidate(&self, value: &str) {
        if value == "automatic" {
            (self.callbacks.preview)(Some(&self.pair()));
        } else {
            (self.callbacks.preview)(Some(value));
        }
    }

    fn items(&self, current: &str) -> Vec<SelectItem> {
        self.names
            .iter()
            .map(|name| SelectItem {
                value: name.clone(),
                label: format!("{} {name}", if name == current { "✓" } else { " " }),
                description: (name == "system")
                    .then(|| "Theme created from your terminal's colors".into()),
            })
            .collect()
    }
}

enum Mode {
    Single(String),
    Automatic,
}

pub struct ThemePicker {
    state: Rc<PickerState>,
    view: Box<dyn Component>,
}

impl ThemePicker {
    pub fn new(
        mut names: Vec<String>,
        current: &str,
        theme: ThemeSource,
        appearance: ThemeAppearance,
        callbacks: ThemePickerCallbacks,
    ) -> Self {
        let collator = Collator::try_new(Default::default(), Default::default()).ok();
        names.sort_by(|a, b| {
            (a != "system").cmp(&(b != "system")).then_with(|| {
                collator
                    .as_ref()
                    .map_or_else(|| a.cmp(b), |c| c.compare(a, b))
            })
        });
        let mut parts = current.split('/');
        let light = parts.next().unwrap_or_default();
        let dark = parts.next();
        let state = Rc::new(PickerState {
            names,
            pair: RefCell::new([light.into(), dark.unwrap_or(light).into()]),
            theme,
            appearance,
            callbacks,
            next: RefCell::new(None),
        });
        let mode = if dark.is_some_and(|dark| !dark.is_empty()) {
            Mode::Automatic
        } else {
            Mode::Single(current.into())
        };
        let view = picker_view(state.clone(), mode);
        Self { state, view }
    }
}

impl Component for ThemePicker {
    fn render(&mut self, width: usize) -> Lines {
        self.view.render(width)
    }
    fn invalidate(&mut self) {
        self.view.invalidate();
    }
    fn handle_input(&mut self, data: &str) {
        self.view.handle_input(data);
        if let Some(mode) = self.state.next.borrow_mut().take() {
            self.view = picker_view(self.state.clone(), mode);
        }
        (self.state.callbacks.changed)();
    }
    fn handles_input(&self) -> bool {
        true
    }
}

fn picker_view(state: Rc<PickerState>, mode: Mode) -> Box<dyn Component> {
    match mode {
        Mode::Single(selected) => {
            let mut items = state.items(&selected);
            let at = usize::from(items.first().is_some_and(|item| item.value == "system"));
            let mut automatic = choice("automatic", "  automatic");
            automatic.description =
                Some("Use separate themes for light and dark terminal appearance".into());
            items.insert(at, automatic);
            let mut view = ThemeSelect::new(
                state.theme.clone(),
                "Theme",
                "Select a theme, or choose automatic to follow terminal appearance.",
                items,
                &selected,
            );
            view.list.on_select = Some(Box::new({
                let state = state.clone();
                move |item| {
                    if item.value == "automatic" {
                        state.preview_candidate(&item.value);
                        *state.next.borrow_mut() = Some(Mode::Automatic);
                    } else {
                        (state.callbacks.save)(item.value.clone());
                    }
                }
            }));
            view.list.on_cancel = Some(Box::new({
                let cancel = state.callbacks.cancel.clone();
                move || cancel()
            }));
            view.list.on_selection_change =
                Some(Box::new(move |item| state.preview_candidate(&item.value)));
            Box::new(view)
        }
        Mode::Automatic => Box::new(automatic(state)),
    }
}

struct ThemeSelect {
    heading: Text,
    description: Text,
    list: SelectList,
    hint: Text,
}

impl ThemeSelect {
    fn new(
        theme: ThemeSource,
        title: &str,
        description: &str,
        items: Vec<SelectItem>,
        selected: &str,
    ) -> Self {
        let index = items.iter().position(|item| item.value == selected);
        let max_visible = items.len().min(10);
        let select_theme = {
            let theme = theme.clone();
            client_select_list_theme(move || theme())
        };
        let mut list = SelectList::new(
            items,
            max_visible,
            select_theme,
            SelectListLayoutOptions {
                min_primary_column_width: Some(12),
                max_primary_column_width: Some(32),
                ..Default::default()
            },
        );
        if let Some(index) = index {
            list.set_selected_index(index as isize);
        }
        let theme = theme();
        Self {
            heading: heading(&theme, title),
            description: plain(theme.fg(ThemeColor::Muted, description)),
            list,
            hint: plain(theme.fg(ThemeColor::Dim, "  Enter to select · Esc to go back")),
        }
    }
}

impl Component for ThemeSelect {
    fn render(&mut self, width: usize) -> Lines {
        let empty = lines([""]);
        lines(
            [
                self.heading.render(width),
                empty.clone(),
                self.description.render(width),
                empty.clone(),
                self.list.render(width),
                empty,
                self.hint.render(width),
            ]
            .iter()
            .flat_map(|group| group.iter().cloned()),
        )
    }
    fn handle_input(&mut self, data: &str) {
        self.list.handle_input(data);
    }
    fn invalidate(&mut self) {
        self.list.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
}

fn plain(text: String) -> Text {
    Text::new(text, 0, 0, None)
}
fn heading(theme: &felan_tui_view::theme::Theme, text: &str) -> Text {
    plain(theme.fg(ThemeColor::Accent, &theme.bold(text)))
}

pub(crate) fn settings_list_theme(theme: ThemeSource) -> SettingsListTheme {
    SettingsListTheme {
        cursor: theme().fg(ThemeColor::Accent, "→ "),
        label: Rc::new({
            let theme = theme.clone();
            move |text, selected| {
                theme().fg(
                    if selected {
                        ThemeColor::Accent
                    } else {
                        ThemeColor::Text
                    },
                    text,
                )
            }
        }),
        value: Rc::new({
            let theme = theme.clone();
            move |text, selected| {
                theme().fg(
                    if selected {
                        ThemeColor::Accent
                    } else {
                        ThemeColor::Muted
                    },
                    text,
                )
            }
        }),
        description: Rc::new({
            let theme = theme.clone();
            move |text| theme().fg(ThemeColor::Dim, text)
        }),
        hint: Rc::new(move |text| theme().fg(ThemeColor::Dim, text)),
    }
}

struct Automatic {
    theme: ThemeSource,
    list: SettingsList,
}

impl Component for Automatic {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.theme)();
        let description = "Choose themes for terminal light and dark appearance.\nLight/dark detection requires terminal support.";
        let empty = lines([""]);
        lines(
            [
                heading(&theme, "Automatic Theme").render(width),
                empty.clone(),
                plain(theme.fg(ThemeColor::Muted, description)).render(width),
                empty,
                self.list.render(width),
            ]
            .iter()
            .flat_map(|group| group.iter().cloned()),
        )
    }
    fn handle_input(&mut self, data: &str) {
        self.list.handle_input(data);
    }
    fn invalidate(&mut self) {
        self.list.invalidate();
    }
}

fn automatic(state: Rc<PickerState>) -> Automatic {
    let mut fields = Vec::new();
    for (index, (mode, title)) in [("light", "Light"), ("dark", "Dark")]
        .into_iter()
        .enumerate()
    {
        let mut item =
            SettingItem::new(mode, format!("{title} theme"), &state.pair.borrow()[index]);
        item.description = Some(format!(
            "Theme to use in automatic mode when the terminal is {mode}"
        ));
        let state = state.clone();
        item.submenu = Some(Rc::new(move |_, done| {
            let current = state.pair.borrow()[index].clone();
            let mut view = ThemeSelect::new(
                state.theme.clone(),
                &format!("{title} Theme"),
                &format!("Select the theme to use for {mode} terminal appearance"),
                state.items(&current),
                &current,
            );
            let done = Rc::new(RefCell::new(Some(done)));
            view.list.on_select = Some(Box::new({
                let state = state.clone();
                let done = done.clone();
                move |item| {
                    state.pair.borrow_mut()[index].clone_from(&item.value);
                    (state.callbacks.preview)(Some(&state.pair()));
                    if let Some(done) = done.borrow_mut().take() {
                        done(SubmenuClose {
                            selected_value: Some(item.value.clone()),
                            navigate_to: None,
                        });
                    }
                }
            }));
            view.list.on_cancel = Some(Box::new({
                let state = state.clone();
                move || {
                    (state.callbacks.preview)(Some(&state.pair()));
                    if let Some(done) = done.borrow_mut().take() {
                        done(SubmenuClose::default());
                    }
                }
            }));
            view.list.on_selection_change = Some(Box::new({
                let state = state.clone();
                move |item| (state.callbacks.preview)(Some(&item.value))
            }));
            erase_component(&component_handle(view))
        }));
        fields.push(item);
    }
    for (id, label, description, value) in [
        ("apply", "Apply", "Save and go back", "save and go back"),
        (
            "single",
            "Change mode",
            "Switch to one theme for light and dark",
            "switch to single theme",
        ),
    ] {
        let mut item = SettingItem::new(id, label, value);
        item.description = Some(description.into());
        item.values.push(value.into());
        fields.push(item);
    }
    let cancel = state.callbacks.cancel.clone();
    let theme = state.theme.clone();
    let list = SettingsList::new(
        fields,
        4,
        settings_list_theme(theme.clone()),
        Box::new(move |id, _| {
            if id == "apply" {
                (state.callbacks.save)(state.pair());
            }
            if id == "single" {
                let index = usize::from(
                    (state.theme)().appearance((state.appearance)()) != Appearance::Light,
                );
                let name = state.pair.borrow()[index].clone();
                (state.callbacks.preview)(Some(&name));
                *state.next.borrow_mut() = Some(Mode::Single(name));
            }
        }),
        Box::new(move || cancel()),
        false,
    );
    Automatic { theme, list }
}
