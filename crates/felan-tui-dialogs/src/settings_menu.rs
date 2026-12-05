use std::{cell::RefCell, io, rc::Rc};

use felan_tui_core::{
    Component, Focusable, Lines, component_handle, erase_component, lines,
    utils::strip_terminal_sequences,
};
use felan_tui_editor::{
    Input, SettingItem, SettingSubmenu, SettingsList, SubmenuClose, SubmenuDone,
};
use felan_tui_screen::Tui;
use felan_tui_view::theme::ThemeColor;
use felan_tui_widgets::{SelectItem, Text};

use crate::{
    dialogs::{
        CustomOptions, DialogCallback, DialogId, Frame, ThemeSource, TuiDialogs, dialog_component,
    },
    theme_picker::{
        ThemeAppearance, ThemePicker, ThemePickerCallbacks, ThemePreview, settings_list_theme,
    },
};

pub type SettingsSaved = Box<dyn FnOnce(Result<Option<String>, String>)>;
pub type SettingsChange = Rc<dyn Fn(String, SettingsSaved)>;
type Close = Rc<dyn Fn()>;

#[derive(Default)]
pub struct SettingsEntry {
    pub id: String,
    pub label: String,
    pub description: String,
    pub current_value: String,
    pub values: Vec<String>,
    pub children: Option<Vec<SettingsEntry>>,
    pub choices: Option<Vec<SelectItem>>,
    pub edit: bool,
    pub preview: Option<ThemePreview>,
    pub change: Option<SettingsChange>,
}

#[derive(Clone)]
struct Entry {
    id: Rc<str>,
    label: Rc<str>,
    description: Rc<str>,
    current: Rc<RefCell<String>>,
    change: Option<SettingsChange>,
}

struct PreparedEntry {
    entry: Entry,
    values: Vec<String>,
    children: Option<Rc<[PreparedEntry]>>,
    choices: Option<Rc<[SelectItem]>>,
    edit: bool,
    preview: Option<ThemePreview>,
}

fn prepare(entries: Vec<SettingsEntry>) -> Rc<[PreparedEntry]> {
    entries
        .into_iter()
        .map(|entry| PreparedEntry {
            entry: Entry {
                id: entry.id.into(),
                label: entry.label.into(),
                description: entry.description.into(),
                current: Rc::new(RefCell::new(entry.current_value)),
                change: entry.change,
            },
            values: entry.values,
            children: entry.children.map(prepare),
            choices: entry.choices.map(Into::into),
            edit: entry.edit,
            preview: entry.preview,
        })
        .collect()
}

#[derive(Clone)]
struct Environment {
    theme: ThemeSource,
    appearance: ThemeAppearance,
    request: Rc<dyn Fn()>,
}

#[derive(Default)]
struct Status {
    pending: bool,
    error: String,
    updates: Vec<(Rc<str>, String)>,
}

type SharedStatus = Rc<RefCell<Status>>;

pub struct SettingsMenu {
    list: SettingsList,
    environment: Environment,
    status: SharedStatus,
}

impl SettingsMenu {
    pub fn new(
        entries: Vec<SettingsEntry>,
        theme: ThemeSource,
        appearance: ThemeAppearance,
        request: Rc<dyn Fn()>,
        close: Close,
        selected: Option<&str>,
    ) -> Self {
        Self::build(
            prepare(entries),
            Environment {
                theme,
                appearance,
                request,
            },
            close,
            selected,
        )
    }

    fn build(
        entries: Rc<[PreparedEntry]>,
        environment: Environment,
        close: Close,
        selected: Option<&str>,
    ) -> Self {
        let status = Rc::new(RefCell::new(Status::default()));
        let mut rows = Vec::new();
        let mut editors = Vec::new();
        for entry in entries.iter() {
            let editor = &entry.entry;
            let mut item = SettingItem::new(
                &*editor.id,
                clean(&editor.label),
                clean(&editor.current.borrow()),
            );
            item.description = Some(clean(&editor.description));
            item.values.clone_from(&entry.values);
            let menu = MenuContext {
                environment: environment.clone(),
                status: status.clone(),
                entry: editor.clone(),
            };
            item.submenu = menu.submenu(
                entry.children.clone(),
                entry.choices.clone(),
                entry.preview.clone(),
                entry.edit,
            );
            rows.push(item);
            editors.push(editor.clone());
        }
        let mut list = SettingsList::new(
            rows,
            12,
            settings_list_theme(environment.theme.clone()),
            Box::new({
                let status = status.clone();
                let request = environment.request.clone();
                move |id, value| {
                    if let Some(entry) = editors.iter().find(|entry| &*entry.id == id) {
                        save(
                            entry.clone(),
                            status.clone(),
                            request.clone(),
                            value.into(),
                            |_| {},
                        );
                    }
                }
            }),
            Box::new(move || close()),
            true,
        );
        if let Some(selected) = selected {
            list.select_item(selected);
        }
        Self {
            list,
            environment,
            status,
        }
    }
}

impl Component for SettingsMenu {
    fn render(&mut self, width: usize) -> Lines {
        let mut status = self.status.borrow_mut();
        for (id, value) in status.updates.drain(..) {
            self.list.update_value(&id, &value);
        }
        let suffix = if !status.error.is_empty() {
            Some((self.environment.theme)().fg(ThemeColor::Error, &status.error))
        } else if status.pending {
            Some((self.environment.theme)().fg(ThemeColor::Muted, "Saving…"))
        } else {
            None
        };
        drop(status);
        let content = self.list.render(width);
        suffix.map_or_else(
            || content.clone(),
            |suffix| {
                lines(
                    content
                        .iter()
                        .chain(Text::new(suffix, 1, 0, None).render(width).iter())
                        .cloned(),
                )
            },
        )
    }
    fn handle_input(&mut self, data: &str) {
        if !self.status.borrow().pending {
            self.list.handle_input(data);
        }
        (self.environment.request)();
    }
    fn invalidate(&mut self) {
        self.list.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
}

fn clean(s: &str) -> String {
    strip_terminal_sequences(s).into_owned()
}

fn close_once(done: SubmenuDone) -> Close {
    let done = RefCell::new(Some(done));
    Rc::new(move || {
        if let Some(done) = done.borrow_mut().take() {
            done(SubmenuClose::default());
        }
    })
}

fn save(
    entry: Entry,
    status: SharedStatus,
    request: Rc<dyn Fn()>,
    value: String,
    after: impl FnOnce(Result<(), String>) + 'static,
) {
    {
        let mut state = status.borrow_mut();
        state.pending = true;
        state.error.clear();
    }
    request();
    let change = entry.change.clone();
    let applied = value.clone();
    let done: SettingsSaved = Box::new(move |result| {
        let after_result = {
            let mut state = status.borrow_mut();
            let result = match result {
                Ok(saved) => {
                    *entry.current.borrow_mut() = saved.unwrap_or(applied);
                    Ok(())
                }
                Err(error) => {
                    state.error = clean(&error);
                    Err(state.error.clone())
                }
            };
            state
                .updates
                .push((entry.id, clean(&entry.current.borrow())));
            state.pending = false;
            result
        };
        request();
        after(after_result);
    });
    if let Some(change) = change {
        change(value, done);
    } else {
        done(Ok(None));
    }
}

struct MenuContext {
    environment: Environment,
    status: SharedStatus,
    entry: Entry,
}

impl MenuContext {
    fn submenu(
        self,
        children: Option<Rc<[PreparedEntry]>>,
        choices: Option<Rc<[SelectItem]>>,
        preview: Option<ThemePreview>,
        edit: bool,
    ) -> Option<SettingSubmenu> {
        if let Some(children) = children {
            return Some(Rc::new(move |_, done| {
                erase_component(&component_handle(SettingsMenu::build(
                    children.clone(),
                    self.environment.clone(),
                    close_once(done),
                    None,
                )))
            }));
        }
        if let Some(choices) = choices {
            if let Some(preview) = preview {
                return Some(Rc::new(move |_, done| {
                    erase_component(&component_handle(self.theme_picker(
                        &choices,
                        preview.clone(),
                        close_once(done),
                    )))
                }));
            }
            return Some(Rc::new(move |_, done| {
                erase_component(&component_handle(self.choice_menu(
                    &choices,
                    edit,
                    close_once(done),
                )))
            }));
        }
        if edit {
            return Some(Rc::new(move |_, done| {
                erase_component(&component_handle(self.input(close_once(done))))
            }));
        }
        None
    }

    fn theme_picker(
        &self,
        choices: &[SelectItem],
        preview: ThemePreview,
        close: Close,
    ) -> ThemePicker {
        let callbacks = ThemePickerCallbacks {
            preview: preview.clone(),
            save: Rc::new({
                let editor = self.entry.clone();
                let status = self.status.clone();
                let request = self.environment.request.clone();
                let preview = preview.clone();
                let close = close.clone();
                move |value| {
                    let preview = preview.clone();
                    let close = close.clone();
                    save(
                        editor.clone(),
                        status.clone(),
                        request.clone(),
                        value,
                        move |result| {
                            if result.is_ok() {
                                preview(None);
                                close();
                            }
                        },
                    );
                }
            }),
            cancel: Rc::new(move || {
                preview(None);
                close();
            }),
            changed: self.environment.request.clone(),
        };
        ThemePicker::new(
            choices.iter().map(|choice| choice.value.clone()).collect(),
            &self.entry.current.borrow(),
            self.environment.theme.clone(),
            self.environment.appearance.clone(),
            callbacks,
        )
    }

    fn choice_menu(&self, choices: &[SelectItem], edit: bool, close: Close) -> SettingsMenu {
        let mut rows: Vec<_> = choices
            .iter()
            .map(|choice| SettingsEntry {
                id: choice.value.clone(),
                label: choice.label.clone(),
                description: self.entry.description.to_string(),
                values: vec![String::new()],
                change: Some(self.delegate(close.clone(), Some(choice.value.clone()))),
                ..SettingsEntry::default()
            })
            .collect();
        if edit {
            rows.push(SettingsEntry {
                id: "custom-value".into(),
                label: "Custom value…".into(),
                description: self.entry.description.to_string(),
                current_value: self.entry.current.borrow().clone(),
                edit: true,
                change: Some(self.delegate(close.clone(), None)),
                ..SettingsEntry::default()
            });
        }
        SettingsMenu::build(
            prepare(rows),
            self.environment.clone(),
            close,
            Some(&self.entry.current.borrow()),
        )
    }

    fn delegate(&self, close: Close, fixed: Option<String>) -> SettingsChange {
        let entry = self.entry.clone();
        let state = self.status.clone();
        let request = self.environment.request.clone();
        Rc::new(move |value, done| {
            let close = close.clone();
            let custom = fixed.is_none();
            save(
                entry.clone(),
                state.clone(),
                request.clone(),
                fixed.clone().unwrap_or(value),
                move |result| {
                    if result.is_ok() {
                        close();
                    }
                    done(if custom {
                        result.map(|()| None)
                    } else {
                        Ok(None)
                    });
                },
            );
        })
    }

    fn input(&self, close: Close) -> SettingsInput {
        let mut input = Input::default();
        let initial = self.entry.current.borrow();
        input.set_value(if *initial == "not set" { "" } else { &initial });
        input.set_focused(true);
        input.on_submit = Some(Box::new({
            let entry = self.entry.clone();
            let status = self.status.clone();
            let request = self.environment.request.clone();
            let close = close.clone();
            move |value| {
                let close = close.clone();
                save(
                    entry.clone(),
                    status.clone(),
                    request.clone(),
                    value.into(),
                    move |result| {
                        if result.is_ok() {
                            close();
                        }
                    },
                );
            }
        }));
        input.on_escape = Some(Box::new(move || close()));
        SettingsInput {
            title: Text::new(&*self.entry.label, 1, 1, None),
            input,
        }
    }
}

struct SettingsInput {
    title: Text,
    input: Input,
}

impl Component for SettingsInput {
    fn render(&mut self, width: usize) -> Lines {
        lines(
            self.title
                .render(width)
                .iter()
                .chain(self.input.render(width).iter())
                .cloned(),
        )
    }
    fn handle_input(&mut self, data: &str) {
        self.input.handle_input(data);
    }
    fn invalidate(&mut self) {
        self.input.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
}

impl TuiDialogs {
    pub fn settings(
        &mut self,
        tui: &mut Tui,
        entries: Vec<SettingsEntry>,
        appearance: ThemeAppearance,
        done: DialogCallback<()>,
    ) -> io::Result<DialogId> {
        let host = tui.host();
        let theme = self.theme.clone();
        self.custom(tui, false, None, CustomOptions::default(), done, |finish| {
            let request = Rc::new({
                let host = host.clone();
                move || host.request_render()
            });
            let menu = SettingsMenu::new(
                entries,
                theme.clone(),
                appearance,
                request,
                Rc::new(move || finish(Some(()))),
                None,
            );
            dialog_component(theme, host, Frame::Border, menu)
        })
    }
}
