use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, VecDeque},
    io,
    rc::{Rc, Weak},
    time::Duration,
};

use felan_tui_core::{
    CURSOR_MARKER, Component, ComponentHandle, Focusable, Lines, TuiHostHandle, component_handle,
    erase_component, lines, utils::strip_terminal_sequences,
};
use felan_tui_editor::{Editor, EditorComponent, EditorTheme, Input, InputOptions};
use felan_tui_input::{KeybindingsManager, get_keybindings};
use felan_tui_screen::{OverlayHandle, OverlayOptions, SizeValue, Tui};
use felan_tui_view::theme::{Theme, ThemeColor, client_select_list_theme};
use felan_tui_widgets::{SelectItem, SelectList, Text};

pub type ThemeSource = Rc<dyn Fn() -> Rc<Theme>>;
pub type DialogCallback<T> = Box<dyn FnOnce(io::Result<Option<T>>)>;
pub type DialogFinish<T> = Rc<dyn Fn(Option<T>)>;
pub type Unmount = Box<dyn FnOnce(&mut Tui) -> io::Result<()>>;
pub type InlineMount = Box<dyn Fn(&mut Tui, ComponentHandle) -> io::Result<Unmount>>;
pub type OnOverlay = Box<dyn FnOnce(&mut Tui, &OverlayHandle)>;
pub type OnDispose = Box<dyn FnOnce() -> io::Result<()>>;
pub type ConfirmCallback = Box<dyn FnOnce(io::Result<bool>)>;

type Settle<T> = Rc<dyn Fn(io::Result<Option<T>>)>;
type Completion = Box<dyn FnOnce(io::Result<()>)>;
type CompletionQueue = RefCell<VecDeque<(DialogId, Completion)>>;

pub struct SecondaryAction {
    pub key: String,
    pub label: String,
    pub select: Box<dyn FnMut(&str)>,
}

#[derive(Default)]
pub struct DialogOptions {
    pub aborted: bool,
    pub timeout: Option<Duration>,
    pub placeholder: Option<String>,
    pub secret: bool,
    pub initial_value: Option<String>,
    pub confirm_label: Option<String>,
    pub secondary: Option<SecondaryAction>,
}

#[derive(Default)]
pub struct CustomOptions {
    pub overlay: bool,
    pub overlay_options: Option<Box<dyn FnOnce() -> OverlayOptions>>,
    pub on_handle: Option<OnOverlay>,
    pub on_dispose: Option<OnDispose>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DialogId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DialogTimer {
    Start(DialogId, Duration),
    Cancel(DialogId),
}

pub struct PendingDialog<T> {
    id: DialogId,
    settle: Settle<T>,
    owner: Weak<CompletionQueue>,
    settled: Rc<Cell<bool>>,
}

impl<T: 'static> PendingDialog<T> {
    pub fn id(&self) -> DialogId {
        self.id
    }

    pub fn finish(&self) -> DialogFinish<T> {
        let settle = self.settle.clone();
        Rc::new(move |value| settle(Ok(value)))
    }
}

struct ActiveDialog {
    cancel: Box<dyn Fn()>,
    unmount: Option<Unmount>,
    dispose: Option<OnDispose>,
    timed: bool,
    secret: bool,
}

pub trait TuiDialogHost {
    fn select(
        &mut self,
        tui: &mut Tui,
        title: &str,
        choices: &[SelectItem],
        options: DialogOptions,
        done: DialogCallback<String>,
    ) -> io::Result<DialogId>;
    fn input(
        &mut self,
        tui: &mut Tui,
        title: &str,
        initial: &str,
        options: DialogOptions,
        done: DialogCallback<String>,
    ) -> io::Result<DialogId>;
    fn confirm(
        &mut self,
        tui: &mut Tui,
        title: &str,
        message: &str,
        options: DialogOptions,
        done: ConfirmCallback,
    ) -> io::Result<DialogId>;
}

pub struct TuiDialogs {
    pub(crate) theme: ThemeSource,
    inline: Option<InlineMount>,
    inline_height: Option<Box<dyn Fn() -> usize>>,
    active: BTreeMap<DialogId, ActiveDialog>,
    completions: Rc<CompletionQueue>,
    timers: Vec<DialogTimer>,
    secret_count: usize,
    listeners: BTreeMap<u64, Box<dyn Fn(bool)>>,
    next_id: u64,
    closed: bool,
}

impl TuiDialogs {
    pub fn new(theme: ThemeSource) -> Self {
        Self {
            theme,
            inline: None,
            inline_height: None,
            active: BTreeMap::new(),
            completions: Default::default(),
            timers: Vec::new(),
            secret_count: 0,
            listeners: BTreeMap::new(),
            next_id: 0,
            closed: false,
        }
    }

    pub fn set_inline(&mut self, mount: InlineMount, height: Option<Box<dyn Fn() -> usize>>) {
        self.inline = Some(mount);
        self.inline_height = height;
    }

    pub fn secret_input_active(&self) -> bool {
        self.secret_count != 0
    }

    pub fn open(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn subscribe(&mut self, listener: Box<dyn Fn(bool)>) -> u64 {
        let id = self.id().0;
        self.listeners.insert(id, listener);
        id
    }

    pub fn unsubscribe(&mut self, id: u64) {
        self.listeners.remove(&id);
    }

    fn emit(&self) {
        for listener in self.listeners.values() {
            listener(self.secret_input_active());
        }
    }

    fn id(&mut self) -> DialogId {
        self.next_id += 1;
        DialogId(self.next_id)
    }

    pub fn viewport_height(&self, tui: &Tui) -> usize {
        if self.inline.is_some()
            && !tui.has_overlay()
            && let Some(height) = &self.inline_height
        {
            return height();
        }
        tui.host().terminal_rows() * 85 / 100
    }

    pub fn request_render(&self, tui: &Tui) {
        tui.request_render();
    }

    pub fn editor(
        &mut self,
        tui: &mut Tui,
        title: &str,
        initial: &str,
        options: DialogOptions,
        done: DialogCallback<String>,
    ) -> io::Result<DialogId> {
        let theme = self.theme.clone();
        let host = tui.host();
        self.custom(
            tui,
            options.aborted,
            options.timeout,
            CustomOptions::default(),
            done,
            |finish| {
                dialog_component(
                    theme.clone(),
                    host.clone(),
                    Frame::Text,
                    editor_body(theme, host, title, initial, finish),
                )
            },
        )
    }

    pub fn begin_custom<T: 'static>(
        &mut self,
        tui: &Tui,
        aborted: bool,
        timeout: Option<Duration>,
        done: DialogCallback<T>,
    ) -> PendingDialog<T> {
        self.begin(tui, aborted, timeout, false, done)
    }

    fn begin<T: 'static>(
        &mut self,
        tui: &Tui,
        aborted: bool,
        timeout: Option<Duration>,
        secret: bool,
        done: DialogCallback<T>,
    ) -> PendingDialog<T> {
        let id = self.id();
        let settled = Rc::new(Cell::new(false));
        let settle: Settle<T> = {
            let callback = RefCell::new(Some(done));
            let host = tui.host();
            let completions = self.completions.clone();
            let settled = settled.clone();
            Rc::new(move |value| {
                if let Some(callback) = callback.borrow_mut().take() {
                    settled.set(true);
                    completions.borrow_mut().push_back((
                        id,
                        Box::new(move |cleanup| {
                            let result = match (value, cleanup) {
                                (Err(_), Err(_)) => Err(io::Error::other("Dialog cleanup failed.")),
                                (Ok(_), Err(error)) => Err(error),
                                (result, Ok(())) => result,
                            };
                            callback(result);
                        }),
                    ));
                    host.request_render();
                }
            })
        };
        if secret {
            self.secret_count += 1;
            self.emit();
        }
        self.active.insert(
            id,
            ActiveDialog {
                cancel: Box::new({
                    let settle = settle.clone();
                    move || settle(Ok(None))
                }),
                unmount: None,
                dispose: None,
                timed: !self.closed && !aborted && timeout.is_some(),
                secret,
            },
        );
        if self.closed || aborted {
            settle(Ok(None));
        } else if let Some(delay) = timeout {
            let ms = match delay.as_millis() {
                ms @ 1..=2_147_483_647 => ms as u64,
                _ => 1,
            };
            self.timers
                .push(DialogTimer::Start(id, Duration::from_millis(ms)));
        }
        PendingDialog {
            id,
            settle,
            owner: Rc::downgrade(&self.completions),
            settled,
        }
    }

    pub fn custom<T: 'static>(
        &mut self,
        tui: &mut Tui,
        aborted: bool,
        timeout: Option<Duration>,
        options: CustomOptions,
        done: DialogCallback<T>,
        factory: impl FnOnce(DialogFinish<T>) -> ComponentHandle,
    ) -> io::Result<DialogId> {
        self.try_custom(tui, aborted, timeout, options, done, |finish| {
            Ok(factory(finish))
        })
    }

    pub fn try_custom<T: 'static>(
        &mut self,
        tui: &mut Tui,
        aborted: bool,
        timeout: Option<Duration>,
        options: CustomOptions,
        done: DialogCallback<T>,
        factory: impl FnOnce(DialogFinish<T>) -> io::Result<ComponentHandle>,
    ) -> io::Result<DialogId> {
        let pending = self.begin_custom(tui, aborted, timeout, done);
        self.build(tui, pending, options, factory)
    }

    fn build<T: 'static>(
        &mut self,
        tui: &mut Tui,
        pending: PendingDialog<T>,
        options: CustomOptions,
        factory: impl FnOnce(DialogFinish<T>) -> io::Result<ComponentHandle>,
    ) -> io::Result<DialogId> {
        if pending.settled.get() {
            self.reconcile(tui);
            return Ok(pending.id);
        }
        match factory(pending.finish()) {
            Ok(component) => self.mount_custom(tui, pending, component, options),
            Err(error) => self.fail_custom(tui, pending, error),
        }
    }

    fn check_owner<T>(&self, pending: &PendingDialog<T>) -> io::Result<()> {
        if pending.owner.ptr_eq(&Rc::downgrade(&self.completions)) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Dialog belongs to a different host.",
            ))
        }
    }

    pub fn fail_custom<T>(
        &mut self,
        tui: &mut Tui,
        pending: PendingDialog<T>,
        error: io::Error,
    ) -> io::Result<DialogId> {
        self.check_owner(&pending)?;
        (pending.settle)(Err(error));
        self.reconcile(tui);
        Ok(pending.id)
    }

    pub fn mount_custom<T: 'static>(
        &mut self,
        tui: &mut Tui,
        pending: PendingDialog<T>,
        component: ComponentHandle,
        options: CustomOptions,
    ) -> io::Result<DialogId> {
        self.check_owner(&pending)?;
        let id = pending.id;
        if pending.settled.get() {
            drop(component);
            if let Some(active) = self.active.get_mut(&id) {
                active.dispose = options.on_dispose;
                self.reconcile(tui);
                return Ok(id);
            }
            return options
                .on_dispose
                .map_or(Ok(id), |dispose| dispose().map(|()| id));
        }
        let mounted = if !options.overlay
            && !tui.has_overlay()
            && let Some(mount) = &self.inline
        {
            mount(tui, component)
        } else {
            let position = options
                .overlay_options
                .map_or_else(default_overlay_options, |options| options());
            match tui.show_overlay(component, position) {
                Ok(handle) => {
                    if let Some(on_handle) = options.on_handle {
                        on_handle(tui, &handle);
                    }
                    Ok(Box::new(move |tui: &mut Tui| handle.hide(tui)) as Unmount)
                }
                Err(error) => {
                    let _ = tui.hide_overlay();
                    Err(error)
                }
            }
        };
        if let Some(active) = self.active.get_mut(&id) {
            active.dispose = options.on_dispose;
        }
        match mounted {
            Ok(unmount) => {
                if let Some(active) = self.active.get_mut(&id) {
                    active.unmount = Some(unmount);
                }
            }
            Err(error) => (pending.settle)(Err(error)),
        }
        self.reconcile(tui);
        Ok(id)
    }

    pub fn reconcile(&mut self, tui: &mut Tui) {
        loop {
            let Some((id, done)) = self.completions.borrow_mut().pop_front() else {
                break;
            };
            let mut releases = Ok(());
            if let Some(active) = self.active.remove(&id) {
                if active.timed {
                    self.timers.push(DialogTimer::Cancel(id));
                }
                if let Some(unmount) = active.unmount {
                    releases = unmount(tui);
                }
                if let Some(dispose) = active.dispose {
                    releases = releases.and(dispose());
                }
                if active.secret {
                    self.secret_count -= 1;
                    self.emit();
                }
            }
            done(releases);
        }
    }

    pub fn take_timers(&mut self) -> Vec<DialogTimer> {
        std::mem::take(&mut self.timers)
    }

    pub fn cancel(&mut self, tui: &mut Tui, id: DialogId) {
        if let Some(active) = self.active.get(&id) {
            (active.cancel)();
        }
        self.reconcile(tui);
    }

    pub fn timeout(&mut self, tui: &mut Tui, id: DialogId) {
        if self.active.get(&id).is_some_and(|active| active.timed) {
            self.cancel(tui, id);
        }
    }

    pub fn dispose(&mut self, tui: &mut Tui) {
        self.closed = true;
        for active in self.active.values() {
            (active.cancel)();
        }
        self.reconcile(tui);
    }
}

impl TuiDialogHost for TuiDialogs {
    fn select(
        &mut self,
        tui: &mut Tui,
        title: &str,
        choices: &[SelectItem],
        options: DialogOptions,
        done: DialogCallback<String>,
    ) -> io::Result<DialogId> {
        let theme = self.theme.clone();
        let host = tui.host();
        self.custom(
            tui,
            options.aborted,
            options.timeout,
            CustomOptions::default(),
            done,
            |finish| {
                dialog_component(
                    theme.clone(),
                    host,
                    Frame::Border,
                    select_body(theme, title, choices, options, finish),
                )
            },
        )
    }

    fn input(
        &mut self,
        tui: &mut Tui,
        title: &str,
        initial: &str,
        options: DialogOptions,
        done: DialogCallback<String>,
    ) -> io::Result<DialogId> {
        let theme = self.theme.clone();
        let host = tui.host();
        let pending = self.begin(tui, options.aborted, options.timeout, options.secret, done);
        self.build(tui, pending, CustomOptions::default(), |finish| {
            Ok(dialog_component(
                theme.clone(),
                host,
                Frame::Border,
                input_body(theme, title, initial, options, finish),
            ))
        })
    }

    fn confirm(
        &mut self,
        tui: &mut Tui,
        title: &str,
        message: &str,
        options: DialogOptions,
        done: ConfirmCallback,
    ) -> io::Result<DialogId> {
        let items = [choice("no", "No"), choice("yes", "Yes")];
        self.select(
            tui,
            &format!("{title}\n\n{message}"),
            &items,
            options,
            Box::new(move |value| done(value.map(|value| value.as_deref() == Some("yes")))),
        )
    }
}

pub(crate) fn choice(value: &str, label: &str) -> SelectItem {
    SelectItem {
        value: value.into(),
        label: label.into(),
        description: None,
    }
}

pub fn default_overlay_options() -> OverlayOptions {
    OverlayOptions {
        width: Some(SizeValue::Percent(85.0)),
        max_height: Some(SizeValue::Percent(85.0)),
        ..Default::default()
    }
}

pub(crate) fn key_matches(data: &str, action: &str) -> bool {
    get_keybindings()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .matches(data.as_bytes(), action)
}

const SELECT_KEYS: [&str; 4] = [
    "tui.select.up",
    "tui.select.down",
    "tui.select.confirm",
    "tui.select.cancel",
];

pub fn selection_hint(
    keys: &KeybindingsManager,
    confirm_label: &str,
    secondary: Option<(&str, &str)>,
) -> String {
    let display = |action| {
        let keys = keys.get_keys(action);
        if keys.is_empty() {
            return "unbound".to_owned();
        }
        keys.iter()
            .map(|key| match key.as_str() {
                "up" => "↑",
                "down" => "↓",
                key => key,
            })
            .collect::<Vec<_>>()
            .join("/")
    };
    let [up, down, confirm, cancel] = SELECT_KEYS.map(display);
    let separator = if up == "↑" && down == "↓" {
        ""
    } else {
        "/"
    };
    let secondary = secondary.map_or_else(String::new, |(key, label)| {
        format!(" · {} {label}", display(key))
    });
    format!(
        "{up}{separator}{down} navigate · {confirm} {confirm_label}{secondary} · {cancel} cancel"
    )
}

pub fn masked_input_lines(input: &Input, width: usize, theme: &Theme) -> Lines {
    let border = theme.fg(ThemeColor::Border, &"─".repeat(width));
    let stars = "*".repeat(
        input
            .value()
            .encode_utf16()
            .take(width.saturating_sub(3))
            .count(),
    );
    lines([
        border.clone(),
        format!("> {stars}{CURSOR_MARKER}\x1b[7m \x1b[27m"),
        border,
    ])
}

pub(crate) enum Frame {
    Border,
    Text,
}

pub(crate) fn dialog_component(
    theme: ThemeSource,
    host: TuiHostHandle,
    frame: Frame,
    content: impl Component + 'static,
) -> ComponentHandle {
    erase_component(&component_handle(Framed {
        theme,
        host,
        frame,
        content,
    }))
}

struct Framed<C> {
    theme: ThemeSource,
    host: TuiHostHandle,
    frame: Frame,
    content: C,
}

impl<C: Component> Component for Framed<C> {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.theme)();
        let content = self.content.render(width);
        let colored = content.iter().map(|line| theme.fg(ThemeColor::Text, line));
        match self.frame {
            Frame::Text => lines(colored),
            Frame::Border => {
                let border = theme.fg(ThemeColor::Border, &"─".repeat(width));
                lines(
                    std::iter::once(border.clone())
                        .chain(colored)
                        .chain(std::iter::once(border)),
                )
            }
        }
    }
    fn handle_input(&mut self, data: &str) {
        self.content.handle_input(data);
        self.host.request_render();
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn invalidate(&mut self) {
        self.content.invalidate();
    }
}

fn text(value: impl Into<String>, y: usize) -> Text {
    Text::new(value, 1, y, None)
}

fn title_text(theme: &Theme, title: &str) -> Text {
    text(
        theme.fg(
            ThemeColor::Accent,
            &theme.bold(&strip_terminal_sequences(title)),
        ),
        1,
    )
}

struct SearchChoice {
    item: SelectItem,
    label: String,
    value: String,
}

struct SelectBody {
    theme: ThemeSource,
    title: Text,
    search: Input,
    query: String,
    list: SelectList,
    choices: Vec<SearchChoice>,
    choice_index: HashMap<String, usize>,
    options: DialogOptions,
    finish: DialogFinish<String>,
}

impl SelectBody {
    fn make_list(
        choices: &[SearchChoice],
        filter: &str,
        initial: Option<&str>,
        theme: ThemeSource,
        finish: DialogFinish<String>,
    ) -> SelectList {
        let filter = filter.to_lowercase();
        let mut items = Vec::new();
        let mut selected = None;
        for choice in choices
            .iter()
            .filter(|choice| choice.label.contains(&filter) || choice.value.contains(&filter))
        {
            if selected.is_none() && initial == Some(&choice.item.value) {
                selected = Some(items.len());
            }
            items.push(self::choice(&choice.item.value, &choice.item.label));
        }
        let mut list = SelectList::new(
            items,
            12,
            client_select_list_theme(move || theme()),
            Default::default(),
        );
        if let Some(index) = selected {
            list.set_selected_index(index as isize);
        }
        list.on_select = Some(Box::new({
            let finish = finish.clone();
            move |item| finish(Some(item.value.clone()))
        }));
        list.on_cancel = Some(Box::new(move || finish(None)));
        list
    }
}

fn select_body(
    theme: ThemeSource,
    title: &str,
    choices: &[SelectItem],
    options: DialogOptions,
    finish: DialogFinish<String>,
) -> SelectBody {
    let choices: Vec<_> = choices
        .iter()
        .map(|item| {
            let label = strip_terminal_sequences(&item.label);
            SearchChoice {
                label: label.to_lowercase(),
                value: item.value.to_lowercase(),
                item: SelectItem {
                    label: label.into_owned(),
                    value: item.value.clone(),
                    description: item
                        .description
                        .as_ref()
                        .map(|s| strip_terminal_sequences(s).into_owned()),
                },
            }
        })
        .collect();
    let mut choice_index = HashMap::new();
    for (index, choice) in choices.iter().enumerate() {
        choice_index
            .entry(choice.item.value.clone())
            .or_insert(index);
    }
    let mut search = Input::default();
    search.set_focused(true);
    let list = SelectBody::make_list(
        &choices,
        "",
        options.initial_value.as_deref(),
        theme.clone(),
        finish.clone(),
    );
    SelectBody {
        title: title_text(&theme(), title),
        theme,
        search,
        query: String::new(),
        list,
        choices,
        choice_index,
        options,
        finish,
    }
}

impl Component for SelectBody {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.theme)();
        let description = self
            .list
            .get_selected_item()
            .and_then(|item| self.choice_index.get(&item.value))
            .and_then(|&index| self.choices[index].item.description.as_deref())
            .unwrap_or_default();
        let hint = selection_hint(
            &get_keybindings()
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            self.options.confirm_label.as_deref().unwrap_or("select"),
            self.options
                .secondary
                .as_ref()
                .map(|item| (item.key.as_str(), item.label.as_str())),
        );
        lines(
            [
                self.title.render(width),
                self.search.render(width),
                self.list.render(width),
                text(theme.fg(ThemeColor::Dim, description), 1).render(width),
                text(theme.fg(ThemeColor::Dim, &hint), 0).render(width),
            ]
            .iter()
            .flat_map(|group| group.iter().cloned()),
        )
    }

    fn handle_input(&mut self, data: &str) {
        if let Some(secondary) = &mut self.options.secondary
            && key_matches(data, &secondary.key)
        {
            if let Some(item) = self.list.get_selected_item() {
                (secondary.select)(&item.value);
                (self.finish)(Some(item.value.clone()));
            }
        } else if SELECT_KEYS.iter().any(|key| key_matches(data, key)) {
            self.list.handle_input(data);
        } else {
            self.search.handle_input(data);
            if self.search.value() != self.query {
                self.search.value().clone_into(&mut self.query);
                self.list = Self::make_list(
                    &self.choices,
                    self.search.value(),
                    self.options.initial_value.as_deref(),
                    self.theme.clone(),
                    self.finish.clone(),
                );
            }
        }
    }
    fn invalidate(&mut self) {
        self.title.invalidate();
        self.search.invalidate();
        self.list.invalidate();
    }
}

struct InputBody {
    title: Text,
    input: Input,
    secret: bool,
    theme: ThemeSource,
}

fn input_body(
    theme: ThemeSource,
    title: &str,
    initial: &str,
    options: DialogOptions,
    finish: DialogFinish<String>,
) -> InputBody {
    let mut input = Input::new(InputOptions {
        placeholder: options.placeholder.unwrap_or_default(),
        ..Default::default()
    });
    input.set_value(initial);
    input.set_focused(true);
    input.on_submit = Some(Box::new({
        let finish = finish.clone();
        move |value| finish(Some(value.to_owned()))
    }));
    input.on_escape = Some(Box::new(move || finish(None)));
    InputBody {
        title: title_text(&theme(), title),
        input,
        secret: options.secret,
        theme,
    }
}

impl Component for InputBody {
    fn render(&mut self, width: usize) -> Lines {
        let title = self.title.render(width);
        let body = if self.secret {
            lines(
                text("Input is hidden. Enter submits; Escape cancels.", 1)
                    .render(width)
                    .iter()
                    .chain(masked_input_lines(&self.input, width, &(self.theme)()).iter())
                    .cloned(),
            )
        } else {
            self.input.render(width)
        };
        lines(title.iter().chain(body.iter()).cloned())
    }
    fn handle_input(&mut self, data: &str) {
        self.input.handle_input(data);
    }
    fn invalidate(&mut self) {
        self.title.invalidate();
        self.input.invalidate();
    }
}

struct EditorBody {
    title: Text,
    editor: Editor,
    finish: DialogFinish<String>,
}

fn editor_body(
    theme: ThemeSource,
    host: TuiHostHandle,
    title: &str,
    initial: &str,
    finish: DialogFinish<String>,
) -> EditorBody {
    let title = title_text(&theme(), title);
    let border_color = Rc::new({
        let theme = theme.clone();
        move |text: &str| theme().fg(ThemeColor::Accent, text)
    });
    let mut editor = Editor::new(
        host,
        EditorTheme {
            border_color,
            select_list: client_select_list_theme(move || theme()),
        },
        Default::default(),
    );
    editor.set_text(initial);
    editor.on_submit = Some(Box::new({
        let finish = finish.clone();
        move |value| finish(Some(value.to_owned()))
    }));
    EditorBody {
        title,
        editor,
        finish,
    }
}

impl Component for EditorBody {
    fn render(&mut self, width: usize) -> Lines {
        lines(
            self.title
                .render(width)
                .iter()
                .chain(self.editor.render(width).iter())
                .cloned(),
        )
    }
    fn handle_input(&mut self, data: &str) {
        if key_matches(data, "tui.select.cancel") {
            (self.finish)(None);
        } else {
            self.editor.handle_input(data);
        }
    }
    fn invalidate(&mut self) {
        self.title.invalidate();
        self.editor.invalidate();
    }
}
