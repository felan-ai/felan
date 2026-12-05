use std::{
    cell::RefCell,
    collections::HashSet,
    io,
    rc::{Rc, Weak},
};

use felan_client::ui::ui_text;
use felan_protocol::{PublishedSessionRunState, SessionSummary};
use felan_tui_core::{
    Component, Focusable, Lines, TuiHostHandle, component_handle, erase_component,
    fuzzy::fuzzy_match,
    lines,
    utils::{truncate_to_width, visible_width},
};
use felan_tui_editor::Input;
use felan_tui_input::{Key, KeybindingsManager, get_keybindings, matches_key};
use felan_tui_screen::Tui;
use felan_tui_view::theme::{Theme, ThemeBg, ThemeColor};
use icu_collator::Collator;

use crate::{
    dialogs::{CustomOptions, DialogCallback, DialogFinish, DialogId, ThemeSource, TuiDialogs},
    js_whitespace,
};

const CHROME_LINES: usize = 12;
const MAX_VISIBLE: usize = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionAction {
    Resume,
    Rename,
    Delete,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSelection {
    pub session: String,
    pub action: SessionAction,
}

pub struct SessionListing {
    pub first: Vec<SessionSummary>,
    pub has_more: bool,
}

pub struct SessionNavigatorOptions {
    pub cwd: String,
    pub home: String,
    pub current: Option<String>,
    pub manage: bool,
    pub viewport_height: Rc<dyn Fn() -> usize>,
    pub now_millis: Rc<dyn Fn() -> u64>,
}

pub struct SessionNavigator {
    options: SessionNavigatorOptions,
    rows: Vec<PreparedRow>,
    known: HashSet<String>,
    done: DialogFinish<SessionSelection>,
    theme: ThemeSource,
    loaded: bool,
    search: Input,
    query: String,
    all_folders: bool,
    recent: bool,
    named_only: bool,
    show_path: bool,
    selected: Option<usize>,
    visible_rows: Vec<usize>,
    dirty: bool,
    offset: usize,
    status: &'static str,
    deleting: Option<usize>,
}

struct PreparedRow {
    row: SessionSummary,
    label: String,
    named: bool,
    search_text: String,
    short_path: String,
}

impl PreparedRow {
    fn new(row: SessionSummary, home: &str) -> Self {
        let title = trim(&row.title);
        let named = !title.is_empty();
        let preview = row.preview.as_deref().map(trim).filter(|s| !s.is_empty());
        let label = spaces(&ui_text(if named {
            title
        } else {
            preview.unwrap_or(&row.session)
        }));
        let label = trim(&label).to_owned();
        let search_text = ui_text(&format!(
            "{} {} {} {} {}",
            row.title,
            row.preview.as_deref().unwrap_or_default(),
            row.session,
            row.cwd,
            run_state(&row).unwrap_or_default()
        ))
        .to_lowercase();
        let path = spaces(&ui_text(&row.cwd));
        let short_path = match path.strip_prefix(home) {
            Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
                format!("~{rest}")
            }
            _ => path,
        };
        Self {
            row,
            label,
            named,
            search_text,
            short_path,
        }
    }
}

fn run_state(row: &SessionSummary) -> Option<&'static str> {
    match row.run.state {
        PublishedSessionRunState::Running => Some("running"),
        PublishedSessionRunState::Waiting => Some("waiting for input"),
        PublishedSessionRunState::Cancelling => Some("cancelling"),
        _ => None,
    }
}

impl SessionNavigator {
    pub fn new(
        listing: SessionListing,
        options: SessionNavigatorOptions,
        theme: ThemeSource,
        done: DialogFinish<SessionSelection>,
    ) -> Self {
        let mut this = Self {
            options,
            rows: Vec::new(),
            known: HashSet::new(),
            done,
            theme,
            loaded: !listing.has_more,
            search: Input::default(),
            query: String::new(),
            all_folders: false,
            recent: true,
            named_only: false,
            show_path: false,
            selected: None,
            visible_rows: Vec::new(),
            dirty: true,
            offset: 0,
            status: "",
            deleting: None,
        };
        this.add_page(listing.first);
        this.selected = this
            .options
            .current
            .as_ref()
            .and_then(|current| this.rows.iter().position(|row| row.row.session == *current));
        this.search.set_focused(true);
        this
    }

    pub fn add_page(&mut self, page: Vec<SessionSummary>) {
        for row in page {
            if self.known.insert(row.session.clone()) {
                self.rows.push(PreparedRow::new(row, &self.options.home));
                self.dirty = true;
            }
        }
    }

    pub fn finish_pages(&mut self, failed: bool) {
        self.loaded = true;
        if failed {
            self.status = "Some sessions could not be loaded.";
        }
    }

    fn refresh(&mut self) {
        if !self.dirty {
            return;
        }
        let query = trim(&self.query).to_lowercase();
        let query = phrases(&query);
        self.visible_rows.clear();
        self.visible_rows.extend(
            self.rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    (self.all_folders || row.row.cwd == self.options.cwd)
                        && (!self.named_only || row.named)
                        && query.iter().all(|&(exact, part)| {
                            if exact {
                                row.search_text.contains(part)
                            } else {
                                fuzzy_match(part, &row.search_text).matches
                            }
                        })
                })
                .map(|(index, _)| index),
        );
        let collator = Collator::try_new(Default::default(), Default::default()).ok();
        let compare = |a: &str, b: &str| {
            collator
                .as_ref()
                .map_or_else(|| a.cmp(b), |c| c.compare(a, b))
        };
        self.visible_rows.sort_by(|&a, &b| {
            let (a, b) = (&self.rows[a], &self.rows[b]);
            if self.recent {
                b.row
                    .last_activity
                    .cmp(&a.row.last_activity)
                    .then_with(|| compare(&a.row.session, &b.row.session))
            } else {
                compare(&a.label, &b.label)
            }
        });
        self.dirty = false;
    }

    fn selected_index(&self) -> usize {
        self.selected
            .and_then(|selected| self.visible_rows.iter().position(|&i| i == selected))
            .unwrap_or_default()
    }
    fn visible(&self) -> usize {
        (self.options.viewport_height)()
            .saturating_sub(CHROME_LINES)
            .clamp(1, MAX_VISIBLE)
    }

    fn header(&self, theme: &Theme, keys: &KeybindingsManager, width: usize) -> [String; 3] {
        let left = theme.bold(if self.all_folders {
            "Resume Session (All)"
        } else {
            "Resume Session (Current Folder)"
        });
        let muted = |text| theme.fg(ThemeColor::Muted, text);
        let accent = |text| theme.fg(ThemeColor::Accent, text);
        let scope = if self.all_folders {
            muted("○ Current Folder | ") + &accent("◉ All")
        } else {
            accent("◉ Current Folder") + &muted(" | ○ All")
        };
        let right = cut(
            &format!(
                "{scope}  {}{}  {}{}",
                muted("Name: "),
                accent(if self.named_only { "Named" } else { "All" }),
                muted("Sort: "),
                accent(if self.recent { "Recent" } else { "Name" })
            ),
            width,
            "",
        );
        let title = cut(&left, width.saturating_sub(visible_width(&right) + 1), "");
        let space = " ".repeat(width.saturating_sub(visible_width(&title) + visible_width(&right)));
        let first = format!("{title}{space}{right}");
        if !self.status.is_empty() {
            return [
                first,
                theme.fg(ThemeColor::Error, &cut(self.status, width, "…")),
                String::new(),
            ];
        }
        let key = |action| {
            let list = keys.get_keys(action);
            if list.is_empty() {
                "unbound".into()
            } else {
                list.join("/")
            }
        };
        if self.deleting.is_some() {
            let prompt = format!(
                "Delete session? {} confirm · {} cancel",
                key("tui.select.confirm"),
                key("tui.select.cancel")
            );
            return [
                first,
                theme.fg(ThemeColor::Error, &cut(&prompt, width, "…")),
                String::new(),
            ];
        }
        let hint = |action, label| {
            theme.fg(ThemeColor::Dim, &key(action))
                + &theme.fg(ThemeColor::Muted, &format!(" {label}"))
        };
        let separator = muted(" · ");
        let mut help = vec![
            hint("app.session.toggleSort", "sort"),
            hint("app.session.toggleNamedFilter", "named"),
        ];
        if self.options.manage {
            help.push(hint("app.session.delete", "delete"));
        }
        help.push(hint(
            "app.session.togglePath",
            if self.show_path {
                "path (on)"
            } else {
                "path (off)"
            },
        ));
        if self.options.manage {
            help.push(hint("app.session.rename", "rename"));
        }
        [
            first,
            cut(
                &(theme.fg(ThemeColor::Dim, "tab")
                    + &muted(" scope")
                    + &separator
                    + &muted("\"phrase\" exact")),
                width,
                "…",
            ),
            cut(&help.join(&separator), width, "…"),
        ]
    }

    fn empty(&self, keys: &KeybindingsManager) -> String {
        if !trim(self.search.value()).is_empty() {
            return "  No matching sessions.".into();
        }
        if self.named_only {
            let named = keys.get_keys("app.session.toggleNamedFilter").join("/");
            return if self.all_folders {
                format!("  No named sessions found. Press {named} to show all.")
            } else {
                format!(
                    "  No named sessions in current folder. Press {named} to show all, or Tab to view all."
                )
            };
        }
        if self.all_folders {
            "  No sessions found".into()
        } else {
            "  No sessions in current folder. Press Tab to view all.".into()
        }
    }

    fn row_line(
        &self,
        row: &PreparedRow,
        theme: &Theme,
        selected: bool,
        width: usize,
        now: u64,
    ) -> String {
        let state = run_state(&row.row);
        let age = age(row.row.last_activity, now);
        let right = [
            if self.show_path {
                row.row.session.as_str()
            } else {
                ""
            },
            if self.all_folders {
                &row.short_path
            } else {
                ""
            },
            &age,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        let right_width = visible_width(&right) + state.map_or(0, |state| visible_width(state) + 1);
        let text = cut(
            &row.label,
            width.saturating_sub(4 + right_width).max(10),
            "…",
        );
        let mut message = if self.options.current.as_ref() == Some(&row.row.session) {
            theme.fg(ThemeColor::Accent, &text)
        } else if row.named {
            theme.fg(ThemeColor::Warning, &text)
        } else {
            text
        };
        if selected {
            message = theme.bold(&message);
        }
        let left = if selected {
            theme.fg(ThemeColor::Accent, "› ")
        } else {
            "  ".into()
        } + &message;
        let space = " ".repeat(
            width
                .saturating_sub(visible_width(&left) + right_width)
                .max(1),
        );
        let state = state.map_or_else(String::new, |state| {
            format!("{} ", theme.fg(ThemeColor::Warning, state))
        });
        let line = format!("{left}{space}{state}{}", theme.fg(ThemeColor::Dim, &right));
        cut(
            &if selected {
                theme.bg(ThemeBg::SelectedBg, &line)
            } else {
                line
            },
            width,
            "...",
        )
    }

    fn complete(&self, row: usize, action: SessionAction) {
        (self.done)(Some(SessionSelection {
            session: self.rows[row].row.session.clone(),
            action,
        }));
    }
}

impl Focusable for SessionNavigator {
    fn focused(&self) -> bool {
        self.search.focused()
    }
    fn set_focused(&mut self, focused: bool) {
        self.search.set_focused(focused);
    }
}

impl Component for SessionNavigator {
    fn render(&mut self, width: usize) -> Lines {
        self.refresh();
        let index = self.selected_index();
        self.selected = self.visible_rows.get(index).copied();
        let theme = (self.theme)();
        let border = theme.fg(ThemeColor::Accent, &"─".repeat(width.max(1)));
        let keys = get_keybindings();
        let keys = keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = vec![String::new(), border.clone(), String::new()];
        out.extend(self.header(&theme, &keys, width));
        out.push(String::new());
        out.extend(self.search.render(width).iter().map(ToString::to_string));
        out.push(String::new());
        if self.visible_rows.is_empty() {
            let empty = if self.loaded {
                self.empty(&keys)
            } else {
                "Loading sessions…".into()
            };
            out.push(theme.fg(ThemeColor::Muted, &cut(&empty, width, "…")));
        }
        let count = self.visible();
        if index < self.offset {
            self.offset = index;
        } else if index >= self.offset + count {
            self.offset = index + 1 - count;
        }
        self.offset = self
            .offset
            .min(self.visible_rows.len().saturating_sub(count));
        let now = (self.options.now_millis)();
        out.extend(
            self.visible_rows
                .iter()
                .skip(self.offset)
                .take(count)
                .enumerate()
                .map(|(i, &row)| {
                    self.row_line(
                        &self.rows[row],
                        &theme,
                        i + self.offset == index,
                        width,
                        now,
                    )
                }),
        );
        if !self.visible_rows.is_empty() {
            let counter = format!(
                "  ({}/{}{})",
                index + 1,
                self.visible_rows.len(),
                if self.loaded { "" } else { ", loading" }
            );
            out.push(theme.fg(ThemeColor::Muted, &cut(&counter, width, "")));
        }
        out.extend([String::new(), border]);
        lines(out.iter().map(|line| cut(line, width, "...")))
    }
    fn handle_input(&mut self, data: &str) {
        self.refresh();
        let index = self.selected_index();
        let keys = get_keybindings();
        let keys = keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let bound = |action| keys.matches(data.as_bytes(), action);
        self.status = "";
        if let Some(row) = self.deleting {
            if bound("tui.select.confirm") {
                self.deleting = None;
                self.complete(row, SessionAction::Delete);
            } else if bound("tui.select.cancel") {
                self.deleting = None;
            }
            return;
        }
        if bound("tui.select.cancel") {
            (self.done)(None);
            return;
        }
        let selected = self.visible_rows.get(index).copied();
        let current = selected.map(|i| &self.rows[i].row.session) == self.options.current.as_ref();
        if bound("tui.select.confirm") {
            if let Some(row) = selected {
                self.complete(row, SessionAction::Resume);
            }
            return;
        }
        if self.options.manage && bound("app.session.rename") {
            if let Some(row) = selected.filter(|_| current) {
                self.complete(row, SessionAction::Rename);
            } else {
                self.status = "Resume this session before renaming it.";
            }
            return;
        }
        if self.options.manage
            && (bound("app.session.delete")
                || bound("app.session.deleteNoninvasive") && self.search.value().is_empty())
        {
            if current {
                self.status = "Cannot delete the currently active session.";
            } else {
                self.deleting = selected;
            }
            return;
        }
        let mut next = index;
        if matches_key(data.as_bytes(), Key::TAB) {
            self.all_folders = !self.all_folders;
            self.dirty = true;
        } else if bound("app.session.toggleSort") {
            self.recent = !self.recent;
            self.dirty = true;
        } else if bound("app.session.toggleNamedFilter") {
            self.named_only = !self.named_only;
            self.dirty = true;
        } else if bound("app.session.togglePath") {
            self.show_path = !self.show_path;
        } else if bound("tui.select.up") {
            next = index.saturating_sub(1);
        } else if bound("tui.select.down") {
            next = index + 1;
        } else if bound("tui.select.pageUp") {
            next = index.saturating_sub(self.visible());
        } else if bound("tui.select.pageDown") {
            next = index + self.visible();
        } else {
            drop(keys);
            self.search.handle_input(data);
            if self.search.value() != self.query {
                self.search.value().clone_into(&mut self.query);
                self.dirty = true;
            }
            self.selected = None;
            return;
        }
        self.selected = self
            .visible_rows
            .get(next.min(self.visible_rows.len().saturating_sub(1)))
            .copied();
    }
    fn invalidate(&mut self) {
        self.search.invalidate();
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

fn cut(s: &str, width: usize, ellipsis: &str) -> String {
    truncate_to_width(s, width, ellipsis, false)
}
fn trim(s: &str) -> &str {
    s.trim_matches(js_whitespace)
}
fn spaces(s: &str) -> String {
    let mut previous = false;
    s.chars()
        .filter_map(|ch| {
            let space = js_whitespace(ch);
            let emit = !(space && previous);
            previous = space;
            emit.then_some(if space { ' ' } else { ch })
        })
        .collect()
}

fn age(timestamp: u64, now: u64) -> String {
    let minutes = now.saturating_sub(timestamp) / 60_000;
    let hours = minutes / 60;
    let days = hours / 24;
    if minutes < 1 {
        "now".into()
    } else if minutes < 60 {
        format!("{minutes}m")
    } else if hours < 24 {
        format!("{hours}h")
    } else if days < 7 {
        format!("{days}d")
    } else if days < 30 {
        format!("{}w", days / 7)
    } else if days < 365 {
        format!("{}mo", days / 30)
    } else {
        format!("{}y", days / 365)
    }
}

fn phrases(mut query: &str) -> Vec<(bool, &str)> {
    let mut parts = Vec::new();
    while !query.is_empty() {
        query = query.trim_start_matches(js_whitespace);
        if query.is_empty() {
            break;
        }
        if let Some(rest) = query.strip_prefix('"')
            && let Some(end) = rest.find('"')
        {
            parts.push((true, &rest[..end]));
            query = &rest[end + 1..];
        } else {
            let end = query.find(js_whitespace).unwrap_or(query.len());
            parts.push((false, &query[..end]));
            query = &query[end..];
        }
    }
    parts
}

pub struct SessionPicker {
    pub id: DialogId,
    component: Weak<RefCell<SessionNavigator>>,
    host: TuiHostHandle,
}

impl SessionPicker {
    pub fn add_page(&self, page: Vec<SessionSummary>) {
        if let Some(component) = self.component.upgrade() {
            component.borrow_mut().add_page(page);
            self.host.request_render();
        }
    }
    pub fn finish_pages(&self, failed: bool) {
        if let Some(component) = self.component.upgrade() {
            component.borrow_mut().finish_pages(failed);
            self.host.request_render();
        }
    }
    pub fn is_open(&self) -> bool {
        self.component.strong_count() > 0
    }
}

pub fn pick_session(
    dialogs: &mut TuiDialogs,
    tui: &mut Tui,
    listing: SessionListing,
    options: SessionNavigatorOptions,
    done: DialogCallback<SessionSelection>,
) -> io::Result<SessionPicker> {
    let mut component = Weak::new();
    let theme = dialogs.theme.clone();
    let id = dialogs.custom(tui, false, None, CustomOptions::default(), done, |finish| {
        let navigator = component_handle(SessionNavigator::new(listing, options, theme, finish));
        component = Rc::downgrade(&navigator);
        erase_component(&navigator)
    })?;
    Ok(SessionPicker {
        id,
        component,
        host: tui.host(),
    })
}
