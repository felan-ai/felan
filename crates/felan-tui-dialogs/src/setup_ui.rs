use std::{
    cell::RefCell,
    io,
    rc::{Rc, Weak},
};

use felan_protocol::{
    DependencyInstalls, DependencySource, DependencyTiming, SetupJob, SetupJobKind, SetupJobState,
    SetupPrompt, SetupStartDependenciesChoicesItem, SetupStartDependenciesChoicesItemAction,
    SetupStatus, SetupStatusDependency,
};
use felan_tui_core::{
    Component, Focusable, Lines, TuiHostHandle, component_handle, erase_component,
    fuzzy::fuzzy_filter,
    lines,
    utils::{strip_terminal_sequences, truncate_to_width, visible_width, wrap_text_with_ansi},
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

    pub fn dependencies(
        &self,
        dialogs: &mut TuiDialogs,
        tui: &mut Tui,
        options: DependenciesOptions<'_>,
        done: DialogCallback<SetupStartDependenciesChoicesItem>,
    ) -> io::Result<DependenciesDialog> {
        let host = tui.host();
        let mut component = Weak::new();
        let id = dialogs.custom(
            tui,
            options.aborted,
            None,
            CustomOptions::default(),
            done,
            |finish| {
                let view = component_handle(DependencyStatusView::new(
                    host,
                    self.theme.clone(),
                    self.keys.clone(),
                    options,
                    finish,
                ));
                component = Rc::downgrade(&view);
                erase_component(&view)
            },
        )?;
        Ok(DependenciesDialog { id, component })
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

pub struct DependenciesOptions<'a> {
    pub status: SetupStatus,
    pub selected_id: Option<&'a str>,
    pub viewport_height: Option<usize>,
    pub aborted: bool,
}

pub struct DependenciesDialog {
    pub id: DialogId,
    component: Weak<RefCell<DependencyStatusView>>,
}

impl DependenciesDialog {
    pub fn update(&self, status: SetupStatus) {
        if let Some(view) = self.component.upgrade() {
            view.borrow_mut().update(status);
        }
    }
}

struct DependencyStatusView {
    host: TuiHostHandle,
    theme: ThemeSource,
    keys: SharedKeybindings,
    status: SetupStatus,
    viewport_height: Option<usize>,
    selected: usize,
    offset: usize,
    finish: DialogFinish<SetupStartDependenciesChoicesItem>,
}

impl DependencyStatusView {
    fn new(
        host: TuiHostHandle,
        theme: ThemeSource,
        keys: SharedKeybindings,
        options: DependenciesOptions<'_>,
        finish: DialogFinish<SetupStartDependenciesChoicesItem>,
    ) -> Self {
        let selected = dependency_index(&options.status, options.selected_id);
        Self {
            host,
            theme,
            keys,
            status: options.status,
            viewport_height: options.viewport_height,
            selected,
            offset: 0,
            finish,
        }
    }

    fn update(&mut self, status: SetupStatus) {
        let id = self
            .status
            .dependencies
            .get(self.selected)
            .map(|row| row.id.as_str());
        self.selected = dependency_index(&status, id);
        self.status = status;
        self.host.request_render();
    }
}

fn dependency_index(status: &SetupStatus, id: Option<&str>) -> usize {
    status
        .dependencies
        .iter()
        .position(|row| Some(row.id.as_str()) == id)
        .unwrap_or_default()
}

fn dependency_status(
    row: &SetupStatusDependency,
    policy: Option<DependencyInstalls>,
) -> (&'static str, ThemeColor, String) {
    let pending = |text| ("○", ThemeColor::Muted, text);
    let ready = |text: &str| ("✓", ThemeColor::Success, text.to_owned());
    if !row.enabled {
        ("–", ThemeColor::Muted, "turned off".into())
    } else if row.installing == Some(true) {
        ("…", ThemeColor::Accent, "installing…".into())
    } else if row.available {
        ready(match row.source {
            Some(DependencySource::Managed) => "installed by Felan",
            Some(DependencySource::Path) => "found on PATH",
            None if !row.installable => "nothing to install",
            None => "ready",
        })
    } else if let Some(failure) = &row.failure {
        ("!", ThemeColor::Warning, failure.clone())
    } else if policy == Some(DependencyInstalls::Deny) && row.timing.is_some() {
        pending("not installed; installs are turned off for this host".into())
    } else if !row.installable {
        pending(
            row.reason
                .as_ref()
                .filter(|reason| !reason.is_empty())
                .map_or_else(
                    || "unavailable".into(),
                    |reason| format!("unavailable: {reason}"),
                ),
        )
    } else {
        pending(
            match (policy, row.timing) {
                (Some(DependencyInstalls::Ask), _) => "asks before installing",
                (Some(DependencyInstalls::Allow), Some(DependencyTiming::FirstUse)) => {
                    "installs on first use"
                }
                (Some(DependencyInstalls::Allow), Some(DependencyTiming::Start)) => {
                    "installs when Felan starts"
                }
                _ => "not installed",
            }
            .into(),
        )
    }
}

fn dependency_actions(
    row: &SetupStatusDependency,
) -> impl Iterator<
    Item = (
        &'static str,
        &'static str,
        SetupStartDependenciesChoicesItemAction,
    ),
> {
    use SetupStartDependenciesChoicesItemAction::{Disable, Enable, Install};
    [
        (
            "i",
            "i install now",
            Install,
            row.installable && !row.available && row.installing != Some(true),
        ),
        (
            "r",
            "r retry",
            Install,
            row.failure.is_some() && row.installable,
        ),
        ("d", "d turn off", Disable, row.enabled),
        ("e", "e turn on", Enable, !row.enabled),
    ]
    .into_iter()
    .filter_map(|(key, label, action, valid)| valid.then_some((key, label, action)))
}

fn inline_text(text: &str) -> String {
    strip_terminal_sequences(text).split(|c| js_whitespace(c) || matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
        .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

impl Component for DependencyStatusView {
    fn render(&mut self, width: usize) -> Lines {
        if width == 0 {
            return lines(Vec::<String>::new());
        }
        let theme = (self.theme)();
        let rows = &self.status.dependencies;
        let selected = rows.get(self.selected);
        let footer = selected
            .into_iter()
            .flat_map(dependency_actions)
            .map(|(_, label, _)| label)
            .chain((rows.len() > 1).then_some("↑↓ move"))
            .chain(["Esc close"])
            .collect::<Vec<_>>()
            .join(" · ");
        let footer = wrap_text_with_ansi(&theme.fg(ThemeColor::Muted, &footer), width);
        let mut output = vec![theme.fg(ThemeColor::Accent, &theme.bold("Add-ons"))];
        if selected.is_none() {
            output.push(theme.fg(ThemeColor::Muted, "No add-ons are available."));
        } else {
            let columns = rows
                .iter()
                .map(|row| {
                    let purpose = inline_text(row.purpose.as_deref().unwrap_or(&row.label));
                    let name = match row.version.as_deref().filter(|v| !v.is_empty()) {
                        Some(version) => inline_text(&format!("{} {version}", row.label)),
                        None => inline_text(&row.label),
                    };
                    (purpose, name)
                })
                .collect::<Vec<_>>();
            let space = width.saturating_sub(8);
            let purpose_width = columns
                .iter()
                .map(|(purpose, _)| visible_width(purpose))
                .max()
                .unwrap_or(0)
                .min(space * 4 / 10);
            let name_width = columns
                .iter()
                .map(|(_, name)| visible_width(name))
                .max()
                .unwrap_or(0)
                .min(space * 3 / 10);
            let height = self
                .viewport_height
                .unwrap_or_else(|| self.host.terminal_rows() * 85 / 100);
            let count = height.saturating_sub(footer.len() + 1).max(1);
            self.offset = self
                .offset
                .min(self.selected)
                .min(rows.len().saturating_sub(count))
                .max((self.selected + 1).saturating_sub(count));
            for (index, ((purpose, name), row)) in columns
                .iter()
                .zip(rows)
                .enumerate()
                .skip(self.offset)
                .take(count)
            {
                let active = index == self.selected;
                let pointer = if active {
                    theme.fg(ThemeColor::Accent, "→")
                } else {
                    " ".into()
                };
                let (glyph, color, status) =
                    dependency_status(row, self.status.dependency_installs);
                let purpose = theme.fg(
                    if active {
                        ThemeColor::Accent
                    } else {
                        ThemeColor::Text
                    },
                    &truncate_to_width(purpose, purpose_width, "…", true),
                );
                let name = truncate_to_width(name, name_width, "…", true);
                output.push(format!(
                    "{pointer} {} {purpose}  {name}  {}",
                    theme.fg(color, glyph),
                    theme.fg(ThemeColor::Muted, &inline_text(&status))
                ));
            }
        }
        output.extend(footer);
        lines(
            output
                .iter()
                .map(|line| truncate_to_width(line, width, "…", false)),
        )
    }

    fn handle_input(&mut self, data: &str) {
        if cancel(&self.keys, data) {
            (self.finish)(None);
            return;
        }
        let rows = &self.status.dependencies;
        let Some(row) = rows.get(self.selected) else {
            return;
        };
        if bound(&self.keys, data, "tui.select.up") || raw(data, Key::UP) {
            self.selected = (self.selected + rows.len() - 1) % rows.len();
        } else if bound(&self.keys, data, "tui.select.down") || raw(data, Key::DOWN) {
            self.selected = (self.selected + 1) % rows.len();
        } else {
            if let Some((_, _, action)) = dependency_actions(row).find(|(key, _, _)| raw(data, key))
            {
                (self.finish)(Some(SetupStartDependenciesChoicesItem {
                    id: row.id.clone(),
                    action,
                }));
            }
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
            "Setting up add-ons…".into()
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
