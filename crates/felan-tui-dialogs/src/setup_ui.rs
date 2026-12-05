use std::{
    cell::RefCell,
    collections::HashSet,
    io,
    rc::{Rc, Weak},
};

use felan_protocol::{SetupJob, SetupJobKind, SetupJobState, SetupPrompt};
use felan_tui_core::{
    Component, Focusable, Lines, TuiHostHandle, component_handle, erase_component,
    fuzzy::fuzzy_filter,
    lines,
    utils::{strip_terminal_sequences, truncate_to_width, wrap_text_with_ansi},
};
use felan_tui_editor::{Input, InputOptions};
use felan_tui_input::{Key, SharedKeybindings, matches_key};
use felan_tui_screen::Tui;
use felan_tui_view::theme::{Theme, ThemeColor, client_select_list_theme};
use felan_tui_widgets::{
    Loader, LoaderIndicatorOptions, LoaderTimer, SelectItem, SelectList, Text,
};

use crate::dialogs::{
    CustomOptions, DialogCallback, DialogFinish, DialogId, ThemeSource, TuiDialogs, choice,
    masked_input_lines, selection_hint,
};
use crate::js_whitespace;

fn bound(keys: &SharedKeybindings, data: &str, action: &str) -> bool {
    keys.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .matches(data.as_bytes(), action)
}

fn raw(data: &str, key: &str) -> bool {
    matches_key(data.as_bytes(), key)
}
fn cancel(keys: &SharedKeybindings, data: &str) -> bool {
    bound(keys, data, "tui.select.cancel") || raw(data, Key::ESCAPE)
}
fn text(value: impl Into<String>, y: usize) -> Text {
    Text::new(value, 1, y, None)
}

pub struct TerminalSetupUi {
    theme: ThemeSource,
    keys: SharedKeybindings,
    can_start: Box<dyn Fn() -> bool>,
}

impl TerminalSetupUi {
    pub fn new(
        theme: ThemeSource,
        keys: SharedKeybindings,
        can_start: Box<dyn Fn() -> bool>,
    ) -> Self {
        Self {
            theme,
            keys,
            can_start,
        }
    }

    pub fn is_idle(&self, tui: &Tui) -> bool {
        !tui.has_overlay() && (self.can_start)()
    }

    pub fn providers(
        &self,
        dialogs: &mut TuiDialogs,
        tui: &mut Tui,
        options: ProviderOptions<'_>,
        done: DialogCallback<String>,
    ) -> io::Result<DialogId> {
        let host = tui.host();
        dialogs.custom(
            tui,
            options.aborted,
            None,
            CustomOptions::default(),
            done,
            |finish| {
                erase_component(&component_handle(Providers::new(
                    host,
                    self.theme.clone(),
                    self.keys.clone(),
                    options,
                    finish,
                )))
            },
        )
    }

    pub fn login(
        &self,
        dialogs: &mut TuiDialogs,
        tui: &mut Tui,
        options: LoginOptions<'_>,
        done: DialogCallback<String>,
    ) -> io::Result<DialogId> {
        let host = tui.host();
        dialogs.custom(
            tui,
            options.aborted,
            None,
            CustomOptions::default(),
            done,
            |finish| {
                erase_component(&component_handle(Login::new(
                    host,
                    self.theme.clone(),
                    self.keys.clone(),
                    options,
                    finish,
                )))
            },
        )
    }

    pub fn checklist(
        &self,
        dialogs: &mut TuiDialogs,
        tui: &mut Tui,
        options: Vec<DependencyInstallOption>,
        aborted: bool,
        done: DialogCallback<Vec<String>>,
    ) -> io::Result<DialogId> {
        let host = tui.host();
        dialogs.custom(
            tui,
            aborted,
            None,
            CustomOptions::default(),
            done,
            |finish| {
                erase_component(&component_handle(DependencyInstallationChecklist::new(
                    host,
                    (self.theme)(),
                    self.keys.clone(),
                    options,
                    finish,
                )))
            },
        )
    }

    pub fn progress(
        &self,
        dialogs: &mut TuiDialogs,
        tui: &mut Tui,
        job: &SetupJob,
        aborted: bool,
        done: DialogCallback<SetupProgressAction>,
    ) -> io::Result<ProgressDialog> {
        let host = tui.host();
        let mut component = Weak::new();
        let id = dialogs.custom(
            tui,
            aborted,
            None,
            CustomOptions::default(),
            done,
            |finish| {
                let progress = component_handle(DependencyProgress::new(
                    host,
                    (self.theme)(),
                    self.keys.clone(),
                    job,
                    finish,
                ));
                component = Rc::downgrade(&progress);
                erase_component(&progress)
            },
        )?;
        Ok(ProgressDialog { id, component })
    }
}

pub struct ProviderOptions<'a> {
    pub title: &'a str,
    pub choices: &'a [SelectItem],
    pub initial_search: &'a str,
    pub aborted: bool,
}

pub struct LoginOptions<'a> {
    pub job: &'a SetupJob,
    pub provider: &'a str,
    pub aborted: bool,
}

struct Providers {
    host: TuiHostHandle,
    theme: ThemeSource,
    keys: SharedKeybindings,
    title: Text,
    items: Vec<(SelectItem, String)>,
    search: Input,
    query: String,
    list: SelectList,
    finish: DialogFinish<String>,
}

impl Providers {
    fn new(
        host: TuiHostHandle,
        theme: ThemeSource,
        keys: SharedKeybindings,
        options: ProviderOptions<'_>,
        finish: DialogFinish<String>,
    ) -> Self {
        let items: Vec<_> = options
            .choices
            .iter()
            .map(|item| {
                let label = strip_terminal_sequences(&item.label);
                let searchable = format!(
                    "{} {} {}",
                    label,
                    item.value,
                    item.description.as_deref().unwrap_or_default()
                );
                (choice(&item.value, &label), searchable)
            })
            .collect();
        let mut search = Input::default();
        search.set_focused(true);
        search.set_value(options.initial_search);
        let list = Self::list(&items, search.value(), theme.clone(), finish.clone());
        let colors = theme();
        let title = text(
            colors.fg(ThemeColor::Accent, &colors.bold(options.title)),
            1,
        );
        Self {
            host,
            theme,
            keys,
            title,
            items,
            search,
            query: options.initial_search.into(),
            list,
            finish,
        }
    }

    fn list(
        items: &[(SelectItem, String)],
        query: &str,
        theme: ThemeSource,
        finish: DialogFinish<String>,
    ) -> SelectList {
        let items = fuzzy_filter(items, query, |(_, searchable)| searchable)
            .into_iter()
            .map(|(item, _)| item.clone())
            .collect();
        finish_list(items, theme, finish)
    }
}

fn finish_list(
    items: Vec<SelectItem>,
    theme: ThemeSource,
    finish: DialogFinish<String>,
) -> SelectList {
    let mut list = SelectList::new(
        items,
        8,
        client_select_list_theme(move || theme()),
        Default::default(),
    );
    list.on_select = Some(Box::new({
        let finish = finish.clone();
        move |item| finish(Some(item.value.clone()))
    }));
    list.on_cancel = Some(Box::new(move || finish(None)));
    list
}

impl Component for Providers {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.theme)();
        let border: Rc<str> = theme.fg(ThemeColor::Border, &"─".repeat(width)).into();
        let hint = selection_hint(
            &self
                .keys
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            "select",
            None,
        );
        lines(
            std::iter::once(border.clone())
                .chain(
                    [
                        self.title.render(width),
                        self.search.render(width),
                        self.list.render(width),
                        text(theme.fg(ThemeColor::Dim, &hint), 0).render(width),
                    ]
                    .iter()
                    .flat_map(|group| group.iter().cloned()),
                )
                .chain(std::iter::once(border)),
        )
    }
    fn handle_input(&mut self, data: &str) {
        if [
            "tui.select.up",
            "tui.select.down",
            "tui.select.confirm",
            "tui.select.cancel",
        ]
        .iter()
        .any(|action| bound(&self.keys, data, action))
        {
            self.list.handle_input(data);
        } else {
            self.search.handle_input(data);
            if self.search.value() != self.query {
                self.search.value().clone_into(&mut self.query);
                self.list = Self::list(
                    &self.items,
                    self.search.value(),
                    self.theme.clone(),
                    self.finish.clone(),
                );
            }
        }
        self.host.request_render();
    }
    fn invalidate(&mut self) {
        self.title.invalidate();
        self.search.invalidate();
        self.list.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
}

struct Login {
    host: TuiHostHandle,
    colors: Rc<Theme>,
    keys: SharedKeybindings,
    content: Vec<Text>,
    prompt: Option<LoginPrompt>,
    hint: Text,
    finish: DialogFinish<String>,
}

enum LoginPrompt {
    Input(Input, bool),
    Select(SelectList),
}

impl Login {
    fn new(
        host: TuiHostHandle,
        theme: ThemeSource,
        keys: SharedKeybindings,
        options: LoginOptions<'_>,
        finish: DialogFinish<String>,
    ) -> Self {
        let colors = theme();
        let provider = strip_terminal_sequences(options.provider);
        let mut content = vec![text(
            colors.fg(
                ThemeColor::Accent,
                &colors.bold(&format!("Login to {provider}")),
            ),
            0,
        )];
        for link in options.job.links.iter().flatten() {
            content.extend([
                text(
                    colors.fg(ThemeColor::Accent, &strip_terminal_sequences(&link.url)),
                    1,
                ),
                text(
                    colors.fg(ThemeColor::Warning, &strip_terminal_sequences(&link.label)),
                    0,
                ),
            ]);
        }
        let message = if options.job.message.is_empty() {
            "Waiting for authorization…"
        } else {
            &options.job.message
        };
        content.push(text(
            colors.fg(ThemeColor::Dim, &strip_terminal_sequences(message)),
            1,
        ));
        let prompt = options
            .job
            .prompt
            .as_ref()
            .filter(|_| options.job.state == SetupJobState::Waiting)
            .map(|prompt| match prompt {
                SetupPrompt::Input(prompt) => {
                    content.push(text(strip_terminal_sequences(&prompt.message), 0));
                    let mut input = Input::new(InputOptions {
                        placeholder: prompt
                            .placeholder
                            .as_deref()
                            .map(strip_terminal_sequences)
                            .unwrap_or_default()
                            .into_owned(),
                        ..Default::default()
                    });
                    input.set_focused(true);
                    input.on_submit = Some(Box::new({
                        let finish = finish.clone();
                        move |value| finish(Some(value.into()))
                    }));
                    input.on_escape = Some(Box::new({
                        let finish = finish.clone();
                        move || finish(None)
                    }));
                    LoginPrompt::Input(input, prompt.secret)
                }
                SetupPrompt::Select(prompt) => {
                    content.push(text(strip_terminal_sequences(&prompt.message), 0));
                    let items = prompt
                        .choices
                        .iter()
                        .map(|item| SelectItem {
                            value: item.id.clone(),
                            label: strip_terminal_sequences(&item.label).into_owned(),
                            description: item
                                .description
                                .as_deref()
                                .map(strip_terminal_sequences)
                                .map(std::borrow::Cow::into_owned),
                        })
                        .collect();
                    LoginPrompt::Select(finish_list(items, theme, finish.clone()))
                }
            });
        let hint = text(
            if prompt.is_some() {
                "Enter submits · Escape cancels"
            } else {
                "Escape cancels"
            },
            1,
        );
        Self {
            host,
            colors,
            keys,
            content,
            prompt,
            hint,
            finish,
        }
    }
}

impl Component for Login {
    fn render(&mut self, width: usize) -> Lines {
        let border: Rc<str> = self
            .colors
            .fg(ThemeColor::Border, &"─".repeat(width))
            .into();
        let content = self
            .content
            .iter_mut()
            .flat_map(|text| text.render(width).iter().cloned().collect::<Vec<_>>());
        let prompt = match &mut self.prompt {
            Some(LoginPrompt::Input(input, true)) => masked_input_lines(input, width, &self.colors),
            Some(LoginPrompt::Input(input, false)) => input.render(width),
            Some(LoginPrompt::Select(list)) => list.render(width),
            None => lines(std::iter::empty::<Rc<str>>()),
        };
        lines(
            std::iter::once(border.clone())
                .chain(content)
                .chain(prompt.iter().cloned())
                .chain(self.hint.render(width).iter().cloned())
                .chain(std::iter::once(border)),
        )
    }
    fn handle_input(&mut self, data: &str) {
        if cancel(&self.keys, data) {
            (self.finish)(None);
        } else if let Some(prompt) = &mut self.prompt {
            match prompt {
                LoginPrompt::Input(input, _) => input.handle_input(data),
                LoginPrompt::Select(list) => list.handle_input(data),
            }
        }
        self.host.request_render();
    }
    fn invalidate(&mut self) {
        self.content.iter_mut().for_each(Component::invalidate);
        self.hint.invalidate();
        if let Some(prompt) = &mut self.prompt {
            match prompt {
                LoginPrompt::Input(input, _) => input.invalidate(),
                LoginPrompt::Select(list) => list.invalidate(),
            }
        }
    }
    fn handles_input(&self) -> bool {
        true
    }
}

pub struct DependencyInstallOption {
    pub id: String,
    pub label: String,
    pub description: String,
    pub checked: bool,
}

pub struct DependencyInstallationChecklist {
    host: TuiHostHandle,
    theme: Rc<Theme>,
    keys: SharedKeybindings,
    options: Vec<DependencyInstallOption>,
    checked: Vec<bool>,
    recommended: bool,
    selected: usize,
    closed: bool,
    done: DialogFinish<Vec<String>>,
}

impl DependencyInstallationChecklist {
    pub fn new(
        host: TuiHostHandle,
        theme: Rc<Theme>,
        keys: SharedKeybindings,
        mut options: Vec<DependencyInstallOption>,
        done: DialogFinish<Vec<String>>,
    ) -> Self {
        let ids: HashSet<_> = options
            .iter()
            .filter(|option| option.checked)
            .map(|option| option.id.as_str())
            .collect();
        let recommended = !ids.is_empty();
        let checked = options
            .iter()
            .map(|option| ids.contains(option.id.as_str()))
            .collect();
        for option in &mut options {
            option.label = inline_text(&option.label);
            option.description = inline_text(&option.description);
        }
        Self {
            host,
            theme,
            keys,
            options,
            checked,
            recommended,
            selected: 0,
            closed: false,
            done,
        }
    }
    fn finish(&mut self, value: Option<Vec<String>>) {
        self.closed = true;
        (self.done)(value);
    }
}

fn inline_text(text: &str) -> String {
    strip_terminal_sequences(text).split(|c| js_whitespace(c) || matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
        .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

impl Component for DependencyInstallationChecklist {
    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let t = &self.theme;
        let mut out = vec![
            t.fg(ThemeColor::Accent, &t.bold("Manage optional extensions")),
            t.fg(
                ThemeColor::Text,
                "Check an extension to apply its listed operation: install, enable, or disable.",
            ),
        ];
        if self.recommended {
            out.push(t.fg(
                ThemeColor::Text,
                "Recommended extensions are preselected. Space unchecks any you do not want.",
            ));
        }
        out.extend([
            t.fg(
                ThemeColor::Muted,
                "Unchecked extensions remain unchanged. Escape decides later.",
            ),
            String::new(),
        ]);
        for (index, option) in self.options.iter().enumerate() {
            let active = index == self.selected;
            let pointer = if active {
                t.fg(ThemeColor::Accent, "→")
            } else {
                " ".into()
            };
            let checkbox = if self.checked[index] {
                t.fg(ThemeColor::Success, "[✓]")
            } else {
                t.fg(ThemeColor::Dim, "[ ]")
            };
            let label = t.fg(
                if active {
                    ThemeColor::Accent
                } else {
                    ThemeColor::Text
                },
                &t.bold(&option.label),
            );
            out.push(truncate_to_width(
                &format!("{pointer} {checkbox} {label}"),
                width,
                "",
                false,
            ));
            out.extend(
                wrap_text_with_ansi(&option.description, width.saturating_sub(4).max(1))
                    .iter()
                    .map(|line| {
                        truncate_to_width(
                            &format!("    {}", t.fg(ThemeColor::Muted, line)),
                            width,
                            "",
                            false,
                        )
                    }),
            );
        }
        out.extend([
            String::new(),
            t.fg(
                ThemeColor::Dim,
                "Space toggle • ↑↓ navigate • Enter continue • Esc decide later",
            ),
        ]);
        lines(
            out.iter()
                .map(|line| truncate_to_width(line, width, "", true)),
        )
    }
    fn handle_input(&mut self, data: &str) {
        if self.closed {
            return;
        }
        if cancel(&self.keys, data) {
            self.finish(None);
            return;
        }
        let count = self.options.len();
        if count == 0 {
            return;
        }
        if bound(&self.keys, data, "tui.select.up") || raw(data, Key::UP) {
            self.selected = (self.selected + count - 1) % count;
        } else if bound(&self.keys, data, "tui.select.down") || raw(data, Key::DOWN) {
            self.selected = (self.selected + 1) % count;
        } else if raw(data, Key::SPACE) {
            let id = &self.options[self.selected].id;
            let next = !self.checked[self.selected];
            for (index, option) in self.options.iter().enumerate() {
                if &option.id == id {
                    self.checked[index] = next;
                }
            }
        } else if bound(&self.keys, data, "tui.select.confirm")
            || bound(&self.keys, data, "tui.input.submit")
            || raw(data, Key::ENTER)
            || raw(data, Key::RETURN)
        {
            self.finish(Some(
                self.options
                    .iter()
                    .zip(&self.checked)
                    .filter(|(_, checked)| **checked)
                    .map(|(option, _)| option.id.clone())
                    .collect(),
            ));
            return;
        } else {
            return;
        }
        self.host.request_render();
    }
    fn handles_input(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupProgressAction {
    Links,
}

pub struct ProgressDialog {
    pub id: DialogId,
    component: Weak<RefCell<DependencyProgress>>,
}

impl ProgressDialog {
    pub fn timer(&self) -> Option<LoaderTimer> {
        self.component
            .upgrade()
            .and_then(|progress| progress.borrow().loader.timer())
    }
    pub fn tick(&self, revision: u64) {
        if let Some(progress) = self.component.upgrade() {
            let mut progress = progress.borrow_mut();
            if progress
                .loader
                .timer()
                .is_some_and(|timer| timer.revision == revision)
            {
                progress.loader.tick();
            }
        }
    }
}

struct DependencyProgress {
    loader: Loader,
    list: Option<Text>,
    hint: Text,
    links: bool,
    keys: SharedKeybindings,
    finish: DialogFinish<SetupProgressAction>,
}

impl DependencyProgress {
    fn new(
        host: TuiHostHandle,
        theme: Rc<Theme>,
        keys: SharedKeybindings,
        job: &SetupJob,
        finish: DialogFinish<SetupProgressAction>,
    ) -> Self {
        let message = strip_terminal_sequences(if job.message.is_empty() {
            "Waiting for daemon setup…"
        } else {
            &job.message
        });
        let has_list = job.kind == SetupJobKind::Dependencies && message.contains('\n');
        let loader_message = if has_list {
            "Setting up extensions…".into()
        } else {
            message.replace('\n', " ")
        };
        let frames = ["⠐◉ ", "⠈◉ ", " ◉⠁", " ◉⠂", " ◉⠄", "⠠◉ "]
            .map(|frame| theme.fg(ThemeColor::Accent, frame));
        let loader = Loader::new(
            host,
            Rc::new({
                let theme = theme.clone();
                move |s| theme.fg(ThemeColor::Accent, s)
            }),
            Rc::new({
                let theme = theme.clone();
                move |s| theme.fg(ThemeColor::Muted, s)
            }),
            Some(loader_message),
            Some(LoaderIndicatorOptions {
                frames: Some(frames.into()),
                interval_ms: Some(120),
            }),
        );
        let list = has_list.then(|| {
            Text::new(
                message
                    .split('\n')
                    .map(|line| theme.fg(ThemeColor::Muted, line))
                    .collect::<Vec<_>>()
                    .join("\n"),
                2,
                0,
                None,
            )
        });
        let links = job.links.as_ref().is_some_and(|links| !links.is_empty());
        let hint = text(
            if links {
                "L opens setup links · Escape cancels this setup job"
            } else {
                "Escape cancels this setup job"
            },
            1,
        );
        Self {
            loader,
            list,
            hint,
            links,
            keys,
            finish,
        }
    }
}

impl Component for DependencyProgress {
    fn render(&mut self, width: usize) -> Lines {
        let extra = self.list.as_mut().map(|list| list.render(width));
        lines(
            self.loader
                .render(width)
                .iter()
                .chain(extra.iter().flat_map(|lines| lines.iter()))
                .chain(self.hint.render(width).iter())
                .cloned(),
        )
    }
    fn handle_input(&mut self, data: &str) {
        if cancel(&self.keys, data) {
            (self.finish)(None);
        } else if self.links && data.eq_ignore_ascii_case("l") {
            (self.finish)(Some(SetupProgressAction::Links));
        }
    }
    fn invalidate(&mut self) {
        self.loader.invalidate();
        if let Some(list) = &mut self.list {
            list.invalidate();
        }
        self.hint.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
}
