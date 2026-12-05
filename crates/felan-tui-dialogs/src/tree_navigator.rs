use std::{cell::RefCell, collections::HashMap, io, rc::Rc};

use felan_client::ui::ui_text;
use felan_protocol::{StopReason, TreePage, TreePageEntriesItem};
use felan_tui_core::{
    Component, Focusable, Lines, component_handle, erase_component, lines,
    utils::{slice_by_column, truncate_to_width, visible_width, wrap_text_with_ansi},
};
use felan_tui_editor::Input;
use felan_tui_input::{KeybindingsManager, get_keybindings};
use felan_tui_screen::Tui;
use felan_tui_view::theme::{Theme, ThemeBg, ThemeColor, format_key_text, key_text};
use felan_tui_widgets::Text;

use crate::{
    dialogs::{CustomOptions, DialogCallback, DialogFinish, DialogId, ThemeSource, TuiDialogs},
    js_whitespace,
};

type Entry = TreePageEntriesItem;
const CHROME_LINES: usize = 12;
const GUTTER_WIDTH: usize = 2;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TreeFilter {
    #[default]
    Default,
    NoTools,
    UserOnly,
    LabeledOnly,
    All,
}

const FILTERS: [(TreeFilter, &str, &str); 5] = [
    (TreeFilter::Default, "app.tree.filter.default", ""),
    (
        TreeFilter::NoTools,
        "app.tree.filter.noTools",
        " [no-tools]",
    ),
    (TreeFilter::UserOnly, "app.tree.filter.userOnly", " [user]"),
    (
        TreeFilter::LabeledOnly,
        "app.tree.filter.labeledOnly",
        " [labeled]",
    ),
    (TreeFilter::All, "app.tree.filter.all", " [all]"),
];

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TreeViewState {
    pub filter: TreeFilter,
    pub query: String,
    pub folded: Vec<String>,
    pub show_label_timestamps: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TreeSelection {
    Select {
        entry_id: String,
    },
    Label {
        entry_id: String,
        label: String,
        view: TreeViewState,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LabelDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

pub type ClipboardCopy = Rc<dyn Fn(String, Box<dyn FnOnce(bool)>)>;
pub type LocalDate = Rc<dyn Fn(u64) -> Option<LabelDate>>;

pub struct TreeNavigatorOptions {
    pub selected: Option<String>,
    pub view: TreeViewState,
    pub height: Rc<dyn Fn() -> usize>,
    pub now_millis: Rc<dyn Fn() -> u64>,
    pub local_date: LocalDate,
    pub copy: ClipboardCopy,
    pub request_render: Rc<dyn Fn()>,
    pub darwin: bool,
}

struct Topology {
    parents: Vec<Option<usize>>,
    order: Vec<usize>,
    active: Vec<bool>,
    searchable: Vec<Vec<u16>>,
}

#[derive(Default)]
struct Node {
    entry: usize,
    parent: Option<usize>,
    first_child: Option<usize>,
    child_count: usize,
    sibling_offset: usize,
    indent: usize,
    connector: bool,
    last: bool,
    virtual_root: bool,
    gutter: Option<usize>,
}

#[derive(Default)]
struct View {
    nodes: Vec<Node>,
    entry_index: Vec<Option<usize>>,
    multiple_roots: bool,
}

impl View {
    fn foldable(&self, index: usize) -> bool {
        let node = &self.nodes[index];
        node.child_count > 0
            && node
                .parent
                .is_none_or(|parent| self.nodes[parent].child_count > 1)
    }

    fn segment_down(&self, mut index: usize) -> usize {
        while let Some(child) = self.nodes[index].first_child {
            if self.nodes[index].child_count > 1 {
                return child;
            }
            index = child;
        }
        index
    }

    fn segment_up(&self, start: usize) -> usize {
        let mut index = start;
        while let Some(parent) = self.nodes[index].parent {
            if self.nodes[parent].child_count > 1 && index < start {
                return index;
            }
            index = parent;
        }
        index
    }

    fn display_indent(&self, node: &Node) -> usize {
        node.indent.saturating_sub(usize::from(self.multiple_roots))
    }
}

pub struct TreeNavigator {
    tree: TreePage,
    topology: Topology,
    view: View,
    theme: ThemeSource,
    options: TreeNavigatorOptions,
    done: DialogFinish<TreeSelection>,
    selected: Option<usize>,
    folded: Vec<bool>,
    state: TreeViewState,
    query: Vec<u16>,
    dirty: bool,
    editing: Option<(usize, Input)>,
    status: Rc<RefCell<&'static str>>,
    focused: bool,
}

impl TreeNavigator {
    pub fn new(
        tree: TreePage,
        mut options: TreeNavigatorOptions,
        theme: ThemeSource,
        done: DialogFinish<TreeSelection>,
    ) -> Self {
        let by_id: HashMap<_, _> = tree
            .entries
            .iter()
            .enumerate()
            .map(|(i, entry)| (entry.id.as_str(), i))
            .collect();
        let selected = by_id
            .get(options.selected.as_deref().unwrap_or(&tree.branch))
            .copied();
        let mut state = std::mem::take(&mut options.view);
        let mut folded = vec![false; tree.entries.len()];
        let mut seen = std::collections::HashSet::new();
        state.folded.retain(|id| {
            if let Some(&entry) = by_id.get(id.as_str()) {
                folded[entry] = true;
            }
            seen.insert(id.clone())
        });
        let topology = topology(&tree, &by_id);
        let query = state.query.encode_utf16().collect();
        Self {
            tree,
            topology,
            view: View::default(),
            theme,
            options,
            done,
            selected,
            folded,
            state,
            query,
            dirty: true,
            editing: None,
            status: Rc::new(RefCell::new("")),
            focused: true,
        }
    }

    fn max_visible(&self) -> usize {
        let height = (self.options.height)();
        (height / 2).min(height.saturating_sub(CHROME_LINES)).max(5)
    }

    fn refresh(&mut self) {
        if !self.dirty {
            return;
        }
        let query = lowercase_utf16(&self.query);
        let words: Vec<_> = query
            .split(|unit| char::from_u32(u32::from(*unit)).is_some_and(js_whitespace))
            .filter(|s| !s.is_empty())
            .collect();
        let count = self.tree.entries.len();
        let mut view = View {
            nodes: Vec::new(),
            entry_index: vec![None; count],
            multiple_roots: false,
        };
        let mut nearest = vec![None::<usize>; count];
        let mut hidden = vec![false; count];
        let mut root_count = 0;
        for &entry in &self.topology.order {
            let parent_entry = self.topology.parents[entry];
            if parent_entry.is_some_and(|parent| self.folded[parent] || hidden[parent]) {
                hidden[entry] = true;
                continue;
            }
            let parent = parent_entry.and_then(|parent| nearest[parent]);
            let item = &self.tree.entries[entry];
            if !self.passes_filter(item)
                || !words.iter().all(|word| {
                    self.topology.searchable[entry]
                        .windows(word.len())
                        .any(|part| part == *word)
                })
            {
                nearest[entry] = parent;
                continue;
            }
            let index = view.nodes.len();
            let sibling_offset = if let Some(parent) = parent {
                let node = &mut view.nodes[parent];
                if node.first_child.is_none() {
                    node.first_child = Some(index);
                }
                node.child_count += 1;
                node.child_count - 1
            } else {
                root_count += 1;
                root_count - 1
            };
            view.nodes.push(Node {
                entry,
                parent,
                sibling_offset,
                ..Default::default()
            });
            view.entry_index[entry] = Some(index);
            nearest[entry] = Some(index);
        }
        view.multiple_roots = root_count > 1;
        for index in 0..view.nodes.len() {
            let node = &view.nodes[index];
            let (indent, connector, last, virtual_root, gutter) = if let Some(parent_index) =
                node.parent
            {
                let parent = &view.nodes[parent_index];
                let branched = parent.child_count > 1;
                (
                    parent.indent + usize::from(branched || parent.connector && parent.indent > 0),
                    branched,
                    node.sibling_offset == parent.child_count - 1,
                    false,
                    if parent.connector && !parent.virtual_root {
                        Some(parent_index)
                    } else {
                        parent.gutter
                    },
                )
            } else {
                (
                    usize::from(view.multiple_roots),
                    view.multiple_roots,
                    node.sibling_offset == root_count - 1,
                    view.multiple_roots,
                    None,
                )
            };
            let node = &mut view.nodes[index];
            node.indent = indent;
            node.connector = connector;
            node.last = last;
            node.virtual_root = virtual_root;
            node.gutter = gutter;
        }
        self.view = view;
        self.dirty = false;
    }

    fn passes_filter(&self, entry: &Entry) -> bool {
        if entry.kind == "usage" {
            return false;
        }
        let role = entry.role.as_deref();
        let error = entry
            .stop_reason
            .is_some_and(|reason| !matches!(reason, StopReason::Stop | StopReason::ToolUse));
        if entry.kind == "message"
            && role == Some("assistant")
            && entry.id != self.tree.branch
            && trim(&entry.summary).is_empty()
            && !error
        {
            return false;
        }
        let setting = matches!(
            entry.kind.as_str(),
            "label"
                | "context_edit"
                | "custom"
                | "model_change"
                | "thinking_level_change"
                | "session_info"
        );
        match self.state.filter {
            TreeFilter::UserOnly => entry.kind == "message" && role == Some("user"),
            TreeFilter::NoTools => {
                !setting && !(entry.kind == "message" && role == Some("toolResult"))
            }
            TreeFilter::LabeledOnly => entry.label.is_some(),
            TreeFilter::All => true,
            TreeFilter::Default => !setting,
        }
    }

    fn selection_index(&self) -> usize {
        let mut entry = self.selected;
        for _ in 0..self.tree.entries.len() {
            let Some(i) = entry else { break };
            if let Some(index) = self.view.entry_index[i] {
                return index;
            }
            entry = self.topology.parents[i];
        }
        self.view.nodes.len().saturating_sub(1)
    }

    fn select(&mut self, index: usize) {
        if let Some(node) = self.view.nodes.get(index) {
            self.selected = Some(node.entry);
        }
    }

    fn settle(&mut self) {
        self.dirty = true;
        self.refresh();
        self.select(self.selection_index());
    }
    fn change_query(&mut self) {
        self.state.query = String::from_utf16_lossy(&self.query);
        self.clear_folds();
    }

    fn clear_folds(&mut self) {
        self.state.folded.clear();
        self.folded.fill(false);
        self.settle();
    }

    fn fold(&mut self, entry: usize, folded: bool) {
        self.folded[entry] = folded;
        let id = &self.tree.entries[entry].id;
        if folded {
            self.state.folded.push(id.clone());
        } else {
            self.state.folded.retain(|folded| folded != id);
        }
        self.settle();
    }

    fn status_labels(&self) -> String {
        format!(
            "{}{}",
            FILTERS
                .iter()
                .find(|row| row.0 == self.state.filter)
                .map_or("", |row| row.2),
            if self.state.show_label_timestamps {
                " [+label time]"
            } else {
                ""
            }
        )
    }

    fn label_lines(
        &mut self,
        width: usize,
        theme: &Theme,
        keys: &KeybindingsManager,
    ) -> Vec<String> {
        let Some((_, input)) = &mut self.editing else {
            return Vec::new();
        };
        let hint = |action, label| {
            theme.fg(
                ThemeColor::Dim,
                &key_text(keys, action, self.options.darwin),
            ) + &theme.fg(ThemeColor::Muted, &format!(" {label}"))
        };
        let mut result = vec![cut(
            &format!(
                "  {}",
                theme.fg(ThemeColor::Muted, "Label (empty to remove):")
            ),
            width,
        )];
        result.extend(
            input
                .render(width.saturating_sub(2).max(1))
                .iter()
                .map(|line| cut(&format!("  {line}"), width)),
        );
        result.push(cut(
            &format!(
                "  {}  {}",
                hint("tui.select.confirm", "save"),
                hint("tui.select.cancel", "cancel")
            ),
            width,
        ));
        result
    }

    fn list_lines(&self, index: usize, width: usize, theme: &Theme) -> Vec<String> {
        let view = &self.view;
        let count = view.nodes.len();
        if count == 0 {
            return vec![
                cut(&theme.fg(ThemeColor::Muted, "  No entries found"), width),
                cut(
                    &theme.fg(
                        ThemeColor::Muted,
                        &format!("  (0/0){}", self.status_labels()),
                    ),
                    width,
                ),
            ];
        }
        let max_visible = self.max_visible();
        let start = index
            .saturating_sub(max_visible / 2)
            .min(count.saturating_sub(max_visible));
        let now = self
            .state
            .show_label_timestamps
            .then(|| (self.options.local_date)((self.options.now_millis)()))
            .flatten();
        let rows: Vec<_> = (start..(start + max_visible).min(count))
            .map(|at| self.row(at, index, theme, now))
            .collect();
        let mut result = horizontal_viewport(&rows, width);
        result.push(cut(
            &theme.fg(
                ThemeColor::Muted,
                &format!("  ({}/{count}){}", index + 1, self.status_labels()),
            ),
            width,
        ));
        result
    }

    fn row(
        &self,
        at: usize,
        selected: usize,
        theme: &Theme,
        now: Option<LabelDate>,
    ) -> RenderedRow {
        let node = &self.view.nodes[at];
        let entry = &self.tree.entries[node.entry];
        let folded = self.folded[node.entry];
        let indent = self.view.display_indent(node);
        let connector = node.connector && !node.virtual_root;
        let mut prefix = vec![' '; indent * 3];
        if connector && indent > 0 {
            let offset = (indent - 1) * 3;
            prefix[offset] = if node.last { '└' } else { '├' };
            prefix[offset + 1] = if folded {
                '⊞'
            } else if self.view.foldable(at) {
                '⊟'
            } else {
                '─'
            };
        }
        let mut gutter = node.gutter;
        while let Some(index) = gutter {
            let ancestor = &self.view.nodes[index];
            let offset = self.view.display_indent(ancestor).saturating_sub(1) * 3;
            if let Some(cells) = prefix.get_mut(offset..offset + 3) {
                cells.copy_from_slice(&[if ancestor.last { ' ' } else { '│' }, ' ', ' ']);
            }
            gutter = ancestor.gutter;
        }
        let mut prefix = theme.fg(ThemeColor::Dim, &prefix.into_iter().collect::<String>());
        if folded && !connector {
            prefix.push_str(&theme.fg(ThemeColor::Accent, "⊞ "));
        }
        if self.topology.active[node.entry] {
            prefix.push_str(&theme.fg(ThemeColor::Accent, "• "));
        }
        let anchor = visible_width(&prefix);
        let mut body = prefix;
        if let Some(label) = entry.label.as_deref().filter(|label| !label.is_empty()) {
            body.push_str(&theme.fg(ThemeColor::Warning, &format!("[{}] ", normalize(label))));
            if self.state.show_label_timestamps
                && let Some(timestamp) = entry.label_timestamp
                && let Some(date) = (self.options.local_date)(timestamp)
            {
                body.push_str(&theme.fg(
                    ThemeColor::Muted,
                    &format!("{} ", format_label_timestamp(date, now)),
                ));
            }
        }
        let selected = at == selected;
        let text = display_text(entry, theme);
        let mut gutter = if selected {
            theme.fg(ThemeColor::Accent, "› ")
        } else {
            "  ".into()
        };
        if selected {
            body.push_str(&theme.bold(&text));
            gutter = theme.bg(ThemeBg::SelectedBg, &gutter);
            body = theme.bg(ThemeBg::SelectedBg, &body);
        } else {
            body.push_str(&text);
        }
        let body_width = visible_width(&body);
        RenderedRow {
            gutter,
            body,
            anchor,
            body_width,
            selected,
        }
    }

    fn copy(&self, entry: usize) {
        let entry = &self.tree.entries[entry];
        let text = copy_text(entry);
        let Some(text) = text else {
            *self.status.borrow_mut() = "Selected entry has no text to copy.";
            (self.options.request_render)();
            return;
        };
        *self.status.borrow_mut() = "Copying text preview…";
        let status = self.status.clone();
        let redraw = self.options.request_render.clone();
        (self.options.copy)(
            text.into(),
            Box::new(move |ok| {
                *status.borrow_mut() = if ok {
                    "Text preview copied."
                } else {
                    "Clipboard unavailable."
                };
                redraw();
            }),
        );
    }
}

impl Focusable for TreeNavigator {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if let Some((_, input)) = &mut self.editing {
            input.set_focused(focused);
        }
    }
}

impl Component for TreeNavigator {
    fn render(&mut self, width: usize) -> Lines {
        self.refresh();
        let theme = (self.theme)();
        let border = theme.fg(ThemeColor::Border, &"─".repeat(width.max(1)));
        let keys = get_keybindings();
        let keys = keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = vec![String::new(), border.clone()];
        out.extend(
            Text::new(theme.bold("  Session Tree"), 1, 0, None)
                .render(width)
                .iter()
                .map(ToString::to_string),
        );
        out.extend(help_lines(width, &theme, &keys, self.options.darwin));
        let query = if self.state.query.is_empty() {
            String::new()
        } else {
            format!(" {}", theme.fg(ThemeColor::Accent, &self.state.query))
        };
        out.extend([
            cut(
                &format!(
                    "  {}{query}",
                    theme.fg(ThemeColor::Muted, "Type to search:")
                ),
                width,
            ),
            border.clone(),
            String::new(),
        ]);
        if self.editing.is_some() {
            out.extend(self.label_lines(width, &theme, &keys));
        } else {
            out.extend(self.list_lines(self.selection_index(), width, &theme));
        }
        let status = *self.status.borrow();
        if !status.is_empty() {
            out.push(cut(&ui_text(status), width));
        }
        out.extend([String::new(), border]);
        lines(out.iter().map(|line| cut(line, width)))
    }

    fn handle_input(&mut self, data: &str) {
        let keys = get_keybindings();
        let keys = keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let bound = |action| keys.matches(data.as_bytes(), action);
        if let Some((entry, input)) = &mut self.editing {
            if bound("tui.select.cancel") {
                self.editing = None;
            } else if bound("tui.select.confirm") {
                (self.done)(Some(TreeSelection::Label {
                    entry_id: self.tree.entries[*entry].id.clone(),
                    label: trim(input.value()).into(),
                    view: self.state.clone(),
                }));
            } else {
                drop(keys);
                input.handle_input(data);
            }
            return;
        }
        self.refresh();
        let index = self.selection_index();
        let count = self.view.nodes.len();
        let selected = self.view.nodes.get(index).map(|node| node.entry);
        if bound("tui.select.cancel") {
            if self.state.query.is_empty() {
                (self.done)(None);
            } else {
                self.query.clear();
                self.change_query();
            }
        } else if bound("tui.select.confirm") {
            if let Some(entry) = selected {
                (self.done)(Some(TreeSelection::Select {
                    entry_id: self.tree.entries[entry].id.clone(),
                }));
            }
        } else if bound("app.tree.editLabel") {
            if let Some(entry) = selected {
                let mut input = Input::default();
                input.set_value(
                    self.tree.entries[entry]
                        .label
                        .as_deref()
                        .unwrap_or_default(),
                );
                input.set_focused(true);
                self.editing = Some((entry, input));
            }
        } else if bound("app.message.copy")
            && let Some(entry) = selected
        {
            self.copy(entry);
        } else if bound("app.tree.toggleLabelTimestamp") {
            self.state.show_label_timestamps = !self.state.show_label_timestamps;
        } else if let Some(&(filter, _, _)) = FILTERS.iter().find(|row| bound(row.1)) {
            self.state.filter = if self.state.filter == filter {
                TreeFilter::Default
            } else {
                filter
            };
            self.clear_folds();
        } else if bound("app.tree.filter.cycleForward") || bound("app.tree.filter.cycleBackward") {
            let position = FILTERS
                .iter()
                .position(|row| row.0 == self.state.filter)
                .unwrap_or_default();
            let order = if bound("app.tree.filter.cycleForward") {
                1
            } else {
                FILTERS.len() - 1
            };
            self.state.filter = FILTERS[(position + order) % FILTERS.len()].0;
            self.clear_folds();
        } else if bound("app.tree.foldOrUp")
            && let Some(entry) = selected
        {
            if self.view.foldable(index) && !self.folded[entry] {
                self.fold(entry, true);
            } else {
                self.select(self.view.segment_up(index));
            }
        } else if bound("app.tree.unfoldOrDown")
            && let Some(entry) = selected
        {
            if self.folded[entry] {
                self.fold(entry, false);
            } else {
                self.select(self.view.segment_down(index));
            }
        } else if count > 0 {
            if bound("tui.select.up") {
                self.select((index + count - 1) % count);
            } else if bound("tui.select.down") {
                self.select((index + 1) % count);
            } else if bound("tui.editor.cursorLeft") || bound("tui.select.pageUp") {
                self.select(index.saturating_sub(self.max_visible()));
            } else if bound("tui.editor.cursorRight") || bound("tui.select.pageDown") {
                self.select((index + self.max_visible()).min(count - 1));
            } else if bound("tui.editor.deleteCharBackward") {
                if self.query.pop().is_some() {
                    self.change_query();
                }
            } else if !data.is_empty()
                && !data
                    .chars()
                    .any(|ch| matches!(ch, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}'))
            {
                self.query.extend(data.encode_utf16());
                self.change_query();
            }
        }
    }
    fn invalidate(&mut self) {
        if let Some((_, input)) = &mut self.editing {
            input.invalidate();
        }
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

pub fn pick_tree_entry(
    dialogs: &mut TuiDialogs,
    tui: &mut Tui,
    tree: TreePage,
    options: TreeNavigatorOptions,
    done: DialogCallback<TreeSelection>,
) -> io::Result<DialogId> {
    let theme = dialogs.theme.clone();
    dialogs.custom(tui, false, None, CustomOptions::default(), done, |finish| {
        erase_component(&component_handle(TreeNavigator::new(
            tree, options, theme, finish,
        )))
    })
}

fn topology(tree: &TreePage, by_id: &HashMap<&str, usize>) -> Topology {
    let parents: Vec<_> = tree
        .entries
        .iter()
        .map(|entry| {
            entry
                .parent
                .as_deref()
                .and_then(|id| by_id.get(id).copied())
        })
        .collect();
    let mut active = vec![false; parents.len()];
    let mut cursor = by_id.get(tree.branch.as_str()).copied();
    while let Some(entry) = cursor {
        if active[entry] {
            break;
        }
        active[entry] = true;
        cursor = parents[entry];
    }
    let mut children = vec![Vec::new(); parents.len()];
    let mut roots = vec![];
    for (entry, &parent) in parents.iter().enumerate() {
        if let Some(parent) = parent {
            children[parent].push(entry);
        } else {
            roots.push(entry);
        }
    }
    let ordered = |nodes: &[usize]| {
        nodes
            .iter()
            .rev()
            .filter(|&&id| !active[id])
            .chain(nodes.iter().rev().filter(|&&id| active[id]))
            .copied()
            .collect::<Vec<_>>()
    };
    let mut stack = ordered(&roots);
    let mut order = Vec::new();
    while let Some(entry) = stack.pop() {
        order.push(entry);
        stack.extend(ordered(&children[entry]));
    }
    let searchable = tree
        .entries
        .iter()
        .map(|entry| {
            let head = if entry.role.as_deref() == Some("toolResult") {
                ""
            } else {
                entry.title.as_deref().unwrap_or_default()
            };
            format!(
                "{} {} {head} {}",
                entry.label.as_deref().unwrap_or_default(),
                entry.role.as_deref().unwrap_or(&entry.kind),
                entry.summary
            )
            .to_lowercase()
            .encode_utf16()
            .collect()
        })
        .collect();
    Topology {
        parents,
        order,
        active,
        searchable,
    }
}

fn lowercase_utf16(units: &[u16]) -> Vec<u16> {
    let mut valid = String::new();
    let mut lower = Vec::new();
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok(ch) => valid.push(ch),
            Err(invalid) => {
                lower.extend(valid.to_lowercase().encode_utf16());
                valid.clear();
                lower.push(invalid.unpaired_surrogate());
            }
        }
    }
    lower.extend(valid.to_lowercase().encode_utf16());
    lower
}

fn trim(s: &str) -> &str {
    s.trim_matches(js_whitespace)
}
fn normalize(s: &str) -> String {
    trim(&ui_text(s).replace(['\n', '\t'], " ")).into()
}
fn cut(s: &str, width: usize) -> String {
    truncate_to_width(s, width, "...", false)
}

fn display_text(entry: &Entry, theme: &Theme) -> String {
    let fg = |color, value: &str| theme.fg(color, value);
    match entry.kind.as_str() {
        "message" => match entry.role.as_deref() {
            Some("user") => fg(ThemeColor::Accent, "user: ") + &normalize(&entry.summary),
            Some("assistant") => {
                let content = normalize(&entry.summary);
                let suffix = if !content.is_empty() {
                    content
                } else if entry.stop_reason == Some(StopReason::Aborted) {
                    fg(ThemeColor::Muted, "(aborted)")
                } else if let Some(error) = entry.error_message.as_deref().filter(|s| !s.is_empty())
                {
                    let text: Vec<_> = normalize(error).encode_utf16().take(80).collect();
                    fg(ThemeColor::Error, &String::from_utf16_lossy(&text))
                } else {
                    fg(ThemeColor::Muted, "(no content)")
                };
                fg(ThemeColor::Success, "assistant: ") + &suffix
            }
            Some("toolResult") => fg(
                ThemeColor::Muted,
                &format!("[{}]", entry.title.as_deref().unwrap_or("tool")),
            ),
            Some("bashExecution") => fg(
                ThemeColor::Dim,
                &format!("[bash]: {}", normalize(&entry.summary)),
            ),
            role => fg(ThemeColor::Dim, &format!("[{}]", role.unwrap_or("message"))),
        },
        "custom_message" => {
            fg(
                ThemeColor::CustomMessageLabel,
                &format!("[{}]: ", entry.title.as_deref().unwrap_or_default()),
            ) + &normalize(&entry.summary)
        }
        "compaction" => fg(
            ThemeColor::BorderAccent,
            &format!("[{}]", entry.title.as_deref().unwrap_or("compaction")),
        ),
        "branch_summary" => {
            fg(ThemeColor::Warning, "[branch summary]: ") + &normalize(&entry.summary)
        }
        "usage" => String::new(),
        _ => fg(
            ThemeColor::Dim,
            &format!("[{}]", entry.title.as_deref().unwrap_or(&entry.kind)),
        ),
    }
}

fn copy_text(entry: &Entry) -> Option<&str> {
    if !matches!(
        entry.kind.as_str(),
        "message" | "custom_message" | "compaction" | "branch_summary"
    ) {
        return None;
    }
    let summary = trim(&entry.summary);
    if !summary.is_empty() {
        return Some(summary);
    }
    entry
        .error_message
        .as_deref()
        .filter(|text| entry.role.as_deref() == Some("assistant") && !trim(text).is_empty())
}

struct RenderedRow {
    gutter: String,
    body: String,
    anchor: usize,
    body_width: usize,
    selected: bool,
}

fn horizontal_viewport(rows: &[RenderedRow], width: usize) -> Vec<String> {
    let viewport = width.saturating_sub(GUTTER_WIDTH);
    let max_scroll = rows
        .iter()
        .map(|row| row.body_width)
        .max()
        .unwrap_or_default()
        .saturating_sub(viewport);
    let mut scroll = 0;
    if max_scroll > 0
        && let Some(selected) = rows.iter().find(|row| row.selected)
    {
        let min_content = (viewport / 3).clamp(4, 20);
        if selected.anchor + min_content > viewport {
            scroll = max_scroll.min(selected.anchor.saturating_sub((viewport / 4).clamp(2, 12)));
        }
    }
    rows.iter()
        .map(|row| {
            let body = if scroll > 0 {
                format!(
                    "{}\x1b[0m",
                    slice_by_column(&row.body, scroll, viewport, true)
                )
            } else {
                row.body.clone()
            };
            truncate_to_width(&format!("{}{body}", row.gutter), width, "", false)
        })
        .collect()
}

const HELP: &[(&[&str], &str, bool)] = &[
    (&["tui.select.up", "tui.select.down"], "move", false),
    (
        &["tui.editor.cursorLeft", "tui.editor.cursorRight"],
        "page",
        false,
    ),
    (
        &["app.tree.foldOrUp", "app.tree.unfoldOrDown"],
        "branch",
        false,
    ),
    (&["app.message.copy"], "copy", false),
    (&["app.tree.editLabel"], "label", false),
    (&["app.tree.toggleLabelTimestamp"], "label time", false),
    (
        &[
            "app.tree.filter.default",
            "app.tree.filter.noTools",
            "app.tree.filter.userOnly",
            "app.tree.filter.labeledOnly",
            "app.tree.filter.all",
        ],
        "filters",
        true,
    ),
    (
        &[
            "app.tree.filter.cycleForward",
            "app.tree.filter.cycleBackward",
        ],
        "cycle",
        true,
    ),
];

fn help_lines(width: usize, theme: &Theme, keys: &KeybindingsManager, darwin: bool) -> Vec<String> {
    let width = width.max(1);
    let mut result = Vec::new();
    let mut current = String::new();
    for (actions, label, first) in HELP {
        let keys: Vec<_> = actions
            .iter()
            .filter_map(|action| keys.get_keys(action).first().map(String::as_str))
            .collect();
        let text = help_keys(&keys, darwin);
        let item = if text.is_empty() {
            (*label).into()
        } else if *first {
            format!("{label} {text}")
        } else {
            format!("{text} {label}")
        };
        let inset = if visible_width(&item) + 2 <= width {
            format!("  {item}")
        } else {
            item.clone()
        };
        if current.is_empty() {
            current = inset;
            continue;
        }
        let candidate = format!("{current} · {item}");
        if visible_width(&candidate) <= width {
            current = candidate;
            continue;
        }
        result.extend(wrap_text_with_ansi(current.trim_end(), width));
        current = inset;
    }
    if !current.is_empty() {
        result.extend(wrap_text_with_ansi(current.trim_end(), width));
    }
    result
        .iter()
        .map(|line| theme.fg(ThemeColor::Muted, line))
        .collect()
}

fn help_keys(keys: &[&str], darwin: bool) -> String {
    let split = |key: &str| key.rfind('+').map_or(0, |p| p + 1);
    let compact = if let Some(first) = keys.first()
        && keys.len() > 1
        && split(first) > 0
        && keys
            .iter()
            .all(|key| key[..split(key)] == first[..split(first)])
    {
        format!(
            "{}{}",
            &first[..split(first)],
            keys.iter()
                .map(|key| &key[split(key)..])
                .collect::<Vec<_>>()
                .join("/")
        )
    } else {
        keys.join("/")
    };
    let key = format_key_text(&compact, darwin);
    let mut result = String::new();
    for part in key.split_inclusive(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        let end = part
            .trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .len();
        let (word, suffix) = part.split_at(end);
        result.push_str(match word {
            "pageUp" => "pgup",
            "pageDown" => "pgdn",
            "up" => "↑",
            "down" => "↓",
            "left" => "←",
            "right" => "→",
            _ => word,
        });
        result.push_str(suffix);
    }
    result
}

fn format_label_timestamp(date: LabelDate, now: Option<LabelDate>) -> String {
    let time = format!("{:02}:{:02}", date.hour, date.minute);
    if now.is_some_and(|now| (date.year, date.month, date.day) == (now.year, now.month, now.day)) {
        return time;
    }
    if now.is_some_and(|now| date.year == now.year) {
        return format!("{}/{} {time}", date.month, date.day);
    }
    let year = date.year.to_string();
    format!(
        "{}/{}/{} {time}",
        &year[year.len().saturating_sub(2)..],
        date.month,
        date.day
    )
}
