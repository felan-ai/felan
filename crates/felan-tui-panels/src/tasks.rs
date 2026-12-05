use std::{collections::HashMap, rc::Rc};

use felan_client::ui::ui_text as clean;
use felan_ext_tasks::{TaskState, detail, presentation};
use felan_tui_core::{
    Component, Lines, lines,
    utils::{truncate_to_width, wrap_text_with_ansi},
};
use felan_tui_view::{
    renderers::panel_actions::panel_source,
    theme::{Theme, ThemeColor::*},
};
use serde_json::Value;

use crate::{ActionSink, clipped, items, key, normalize_space, text};

const LIST_ROWS: usize = 18;
const CONTENT_ROWS: usize = 24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TasksView {
    #[default]
    List,
    Detail,
    Graph,
}

#[derive(Clone, Debug, Default)]
pub struct TasksNavigation {
    pub view: TasksView,
    pub selected_task_id: Option<String>,
    pub scroll: usize,
    pub content_scroll: usize,
}

enum Source {
    Element {
        value: Value,
        detail: Option<Value>,
        relations: Vec<Value>,
    },
    Local {
        state: TaskState,
        ids: Vec<String>,
        loading: bool,
        message: String,
        request_details: bool,
    },
}

pub struct TasksPanel {
    theme: Rc<Theme>,
    overlay: bool,
    action: ActionSink,
    source: Source,
    view: TasksView,
    selected: usize,
    initial_id: Option<String>,
    scroll: usize,
    content_scroll: usize,
    content_length: usize,
    wrapped: Option<WrappedContent>,
}

struct WrappedContent {
    width: usize,
    view: TasksView,
    selected: usize,
    header: Vec<String>,
    body: Vec<String>,
}

impl TasksPanel {
    pub fn from_element(
        source: &Value,
        theme: Rc<Theme>,
        overlay: bool,
        navigation: TasksNavigation,
        action: ActionSink,
    ) -> Result<Self, String> {
        let value = panel_source(source)?;
        let view = if value["kind"] == "document" {
            TasksView::Detail
        } else if items(&value["fields"])
            .iter()
            .any(|field| field["id"] == "depth")
        {
            TasksView::Graph
        } else {
            TasksView::List
        };
        let detail = (view == TasksView::Detail)
            .then(|| detail::read(&value["data"]))
            .transpose()?;
        let relations = if view == TasksView::Graph {
            items(&value["items"])
                .iter()
                .map(|item| {
                    let related = item["values"]["relatedAvailability"]
                        .as_str()
                        .unwrap_or("{}");
                    let parsed = felan_json::parse(related).map_err(|e| e.to_string())?;
                    if parsed.is_object() {
                        Ok(parsed)
                    } else {
                        Err("Invalid task graph data.".into())
                    }
                })
                .collect::<Result<Vec<_>, String>>()?
        } else {
            Vec::new()
        };
        let selected = items(&value["items"])
            .iter()
            .position(|item| item["id"].as_str() == navigation.selected_task_id.as_deref())
            .unwrap_or_default();
        Ok(Self {
            theme,
            overlay,
            action,
            source: Source::Element {
                value,
                detail,
                relations,
            },
            view,
            selected,
            initial_id: None,
            scroll: (selected + 1).saturating_sub(LIST_ROWS),
            content_scroll: navigation.content_scroll,
            content_length: 0,
            wrapped: None,
        })
    }

    pub fn local(
        theme: Rc<Theme>,
        overlay: bool,
        navigation: TasksNavigation,
        request_details: bool,
        action: ActionSink,
    ) -> Self {
        Self {
            theme,
            overlay,
            action,
            source: Source::Local {
                state: TaskState::default(),
                ids: Vec::new(),
                loading: true,
                message: String::new(),
                request_details,
            },
            view: navigation.view,
            selected: 0,
            initial_id: navigation.selected_task_id,
            scroll: navigation.scroll,
            content_scroll: navigation.content_scroll,
            content_length: 0,
            wrapped: None,
        }
    }

    pub fn update_local(&mut self, state: TaskState, loading: bool, message: String) {
        let selected_id = self
            .initial_id
            .take()
            .or_else(|| self.selected_id().map(str::to_owned));
        let Source::Local {
            state: current,
            ids,
            loading: busy,
            message: status,
            ..
        } = &mut self.source
        else {
            return;
        };
        *ids = state
            .list("all")
            .iter()
            .map(|t| text(&t["id"]).to_owned())
            .collect();
        *current = state;
        self.wrapped = None;
        *busy = loading;
        *status = message;
        if let Some(selected_id) = selected_id {
            if let Some(position) = ids.iter().position(|id| id == &selected_id) {
                self.selected = position;
            } else if self.view == TasksView::Detail {
                self.view = TasksView::List;
            }
        }
        self.selected = self.selected.min(ids.len().saturating_sub(1));
        let size = ids.len();
        self.clamp_selection(size);
        self.content_scroll = self
            .content_scroll
            .min(self.content_length.saturating_sub(CONTENT_ROWS));
    }

    pub fn navigation(&self) -> TasksNavigation {
        TasksNavigation {
            view: self.view,
            selected_task_id: self.selected_id().map(str::to_owned),
            scroll: self.scroll,
            content_scroll: self.content_scroll,
        }
    }

    fn selected_id(&self) -> Option<&str> {
        match &self.source {
            Source::Element { value, .. } => items(&value["items"])
                .get(self.selected)
                .and_then(|item| item["id"].as_str()),
            Source::Local { ids, .. } => ids.get(self.selected).map(String::as_str),
        }
    }

    fn clamp_selection(&mut self, size: usize) {
        self.scroll = self
            .scroll
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(LIST_ROWS))
            .min(size.saturating_sub(LIST_ROWS));
    }

    fn content_input(&mut self, data: &str) {
        if let Some(delta) = movement(data, CONTENT_ROWS, self.content_length) {
            self.content_scroll = self
                .content_scroll
                .saturating_add_signed(delta)
                .min(self.content_length.saturating_sub(CONTENT_ROWS));
        }
    }

    fn body(&self) -> (Vec<String>, Option<Vec<String>>) {
        let t = &self.theme;
        match &self.source {
            Source::Element {
                detail: Some(detail),
                ..
            } => (
                vec![detail_header(t, text(&detail["taskId"]))],
                Some(element_detail(detail)),
            ),
            Source::Element {
                value, relations, ..
            } if self.view == TasksView::Graph => {
                let source = items(&value["items"]);
                let mut body = vec![String::new()];
                let mut depth = None;
                for (item, related) in source.iter().zip(relations) {
                    let v = &item["values"];
                    if depth != Some(&v["depth"]) {
                        if depth.is_some() {
                            body.push(String::new());
                        }
                        depth = Some(&v["depth"]);
                        body.push(t.fg(Accent, &format!("Layer {}", v["depth"])));
                    }
                    body.push(format!(
                        "  {} {} {}",
                        icon(t, text(&v["availability"])),
                        text(&item["id"]),
                        clean(text(&v["title"]))
                    ));
                    for (field, label) in [("blockedBy", "depends on"), ("unblocks", "unblocks")] {
                        let labels = text(&v[field])
                            .split(", ")
                            .filter(|id| !id.is_empty())
                            .map(|id| {
                                clean(&format!(
                                    "{id} ({})",
                                    related[id].as_str().unwrap_or("missing")
                                ))
                            })
                            .collect::<Vec<_>>();
                        if !labels.is_empty() {
                            body.push(format!("    {label}: {}", labels.join(" · ")));
                        }
                    }
                }
                body.push(if source.is_empty() {
                    t.fg(Dim, "No session tasks.")
                } else {
                    String::new()
                });
                let summary = source
                    .first()
                    .map(|item| &item["values"])
                    .filter(|v| v["graphRevision"].is_number())
                    .map_or_else(
                        || clean(text(&value["fallback"])),
                        |v| {
                            format!(
                                "Tasks r{}: {}/{} completed · {} active · {} ready · {} blocked",
                                v["graphRevision"],
                                v["completed"],
                                v["total"],
                                v["active"],
                                v["ready"],
                                v["blocked"]
                            )
                        },
                    );
                (graph_header(t, &summary), Some(body))
            }
            Source::Element { value, .. } => {
                let mut body = vec![t.fg(Accent, &t.bold(&clean(text(&value["title"])))), t.fg(Dim, "↑↓ navigate • enter details • g graph • [/] page • r refresh • a all actions • q/esc close"), t.fg(Muted, &clean(text(&value["fallback"]))), String::new()];
                let entries = items(&value["items"]);
                for (index, item) in entries.iter().enumerate().skip(self.scroll).take(LIST_ROWS) {
                    let v = &item["values"];
                    let status = v["availability"]
                        .as_str()
                        .unwrap_or_else(|| text(&v["status"]));
                    let owner = text(&v["owner"]);
                    let waiting = text(&v["waitingOn"]);
                    let mut row = format!(
                        "{} [P{}] {} · {status}",
                        text(&item["id"]),
                        v["priority"],
                        text(&v["title"])
                    );
                    if !owner.is_empty() {
                        row.push_str(&format!(" · {owner}"));
                    }
                    if status == "waiting" && !waiting.is_empty() {
                        row.push_str(&format!(" ← waiting on {waiting}"));
                    }
                    body.push(format!(
                        "{} {} {}",
                        self.marker(index),
                        icon(t, status),
                        clean(&row)
                    ));
                }
                if entries.is_empty() {
                    body.push("No session tasks.".into());
                }
                (body, None)
            }
            Source::Local {
                state,
                ids,
                loading,
                message,
                ..
            } => {
                match self.view {
                    TasksView::List => {
                        let mut body = vec![t.fg(Accent, &t.bold("Session Tasks")) + &t.fg(Dim, "  ↑↓ select • enter/→ details • g graph • r refresh • q/esc close"), t.fg(Muted, &presentation::summary(state))];
                        if *loading {
                            body.push(t.fg(Warning, "Refreshing..."));
                        }
                        if !message.is_empty() {
                            body.push(t.fg(Muted, message));
                        }
                        body.push(String::new());
                        if ids.is_empty() {
                            body.push(t.fg(Dim, "No session tasks."));
                        } else {
                            let end = (self.scroll + LIST_ROWS).min(ids.len());
                            body.push(t.fg(
                                Dim,
                                &format!("Showing tasks {}-{end}/{}", self.scroll + 1, ids.len()),
                            ));
                            for (index, id) in
                                ids.iter().enumerate().skip(self.scroll).take(LIST_ROWS)
                            {
                                if let Ok(task) = state.get(id) {
                                    body.push(format!(
                                        "{} {} {}",
                                        self.marker(index),
                                        icon(t, state.availability(task)),
                                        local_line(state, task)
                                    ));
                                }
                            }
                        }
                        (body, None)
                    }
                    TasksView::Detail => ids
                        .get(self.selected)
                        .and_then(|id| state.get(id).ok().map(|task| (id, task)))
                        .map_or_else(
                            || (vec![t.fg(Dim, "No task selected.")], None),
                            |(id, task)| {
                                (vec![detail_header(t, id)], Some(local_detail(state, task)))
                            },
                        ),
                    TasksView::Graph => {
                        let mut header = graph_header(t, &presentation::summary(state));
                        let mut body = vec![String::new()];
                        let layers = presentation::layers(state);
                        if layers.is_empty() {
                            header.extend([String::new(), t.fg(Dim, "No session tasks.")]);
                            return (header, None);
                        }
                        for (index, layer) in layers.into_iter().enumerate() {
                            body.push(t.fg(Accent, &format!("Layer {index}")));
                            for task in layer {
                                let id = text(&task["id"]);
                                body.push(format!(
                                    "  {} {id} {}",
                                    icon(t, state.availability(task)),
                                    local_text(text(&task["title"]))
                                ));
                                let label = |id: &str| {
                                    format!(
                                        "{id} ({})",
                                        state.get(id).map_or("missing", |t| state.availability(t))
                                    )
                                };
                                let deps = items(&task["blockedBy"])
                                    .iter()
                                    .map(|v| label(text(v)))
                                    .collect::<Vec<_>>();
                                let unblocks = state
                                    .dependents(id)
                                    .iter()
                                    .map(|v| label(text(&v["id"])))
                                    .collect::<Vec<_>>();
                                if !deps.is_empty() {
                                    body.push(format!("    depends on: {}", deps.join(" · ")));
                                }
                                if !unblocks.is_empty() {
                                    body.push(format!("    unblocks: {}", unblocks.join(" · ")));
                                }
                            }
                            body.push(String::new());
                        }
                        (header, Some(body))
                    }
                }
            }
        }
    }

    fn marker(&self, index: usize) -> String {
        if index == self.selected {
            self.theme.fg(Accent, "▶")
        } else {
            " ".into()
        }
    }
}

impl Component for TasksPanel {
    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let frame = if self.overlay {
            width.saturating_sub(2).max(1)
        } else {
            width
        };
        let inner = frame.saturating_sub(4).max(1);
        let cached = self.wrapped.as_ref().is_some_and(|c| {
            c.width == inner
                && c.view == self.view
                && (self.view == TasksView::Graph || c.selected == self.selected)
        });
        let mut header = Vec::new();
        if !cached {
            let (start, body) = self.body();
            self.wrapped = if let Some(body) = body {
                Some(WrappedContent {
                    width: inner,
                    view: self.view,
                    selected: self.selected,
                    header: start,
                    body: body.iter().flat_map(|line| wrap(line, inner)).collect(),
                })
            } else {
                header = start;
                None
            };
        }
        if let Some(WrappedContent {
            header: start,
            body,
            ..
        }) = &self.wrapped
        {
            self.content_length = body.len();
            self.content_scroll = self
                .content_scroll
                .min(body.len().saturating_sub(CONTENT_ROWS));
            let end = body.len().min(self.content_scroll + CONTENT_ROWS);
            header.extend(start.iter().cloned());
            if body.len() > CONTENT_ROWS {
                header.push(self.theme.fg(
                    Dim,
                    &format!(
                        "Showing lines {}-{end}/{}",
                        self.content_scroll + 1,
                        body.len()
                    ),
                ));
            }
            header.extend(body[self.content_scroll..end].iter().cloned());
        }
        let body = header
            .iter()
            .flat_map(|line| wrap(line, inner))
            .map(|line| format!("  {}  ", truncate_to_width(&line, inner, "…", false)));
        let content = std::iter::once(String::new())
            .chain(body)
            .chain(std::iter::once(String::new()));
        let rule = "─".repeat(frame);
        let t = &self.theme;
        if self.overlay {
            let edge = t.fg(Border, "│");
            lines(
                std::iter::once(t.fg(Border, &format!("╭{rule}╮")))
                    .chain(
                        content.map(|s| {
                            format!("{edge}{}{edge}", truncate_to_width(&s, frame, "", true))
                        }),
                    )
                    .chain(std::iter::once(t.fg(Border, &format!("╰{rule}╯")))),
            )
        } else {
            let rule = t.fg(Border, &rule);
            lines(
                std::iter::once(rule.clone())
                    .chain(content)
                    .chain(std::iter::once(rule)),
            )
        }
    }

    fn invalidate(&mut self) {
        self.wrapped = None;
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn handle_input(&mut self, data: &str) {
        let back = key(data, "left") || key(data, "backspace");
        let enter = key(data, "return") || key(data, "right");
        if key(data, "escape") || data == "q" {
            (self.action)(Some("close"), None);
            return;
        }
        if let Source::Element { value, .. } = &self.source {
            let id = match data {
                "a" => {
                    (self.action)(None, None);
                    return;
                }
                "g" => Some(if self.view == TasksView::Graph {
                    "back"
                } else {
                    "graph"
                }),
                "r" => Some("refresh"),
                "[" => Some("previous"),
                "]" => Some("next"),
                _ if self.view == TasksView::Detail && back => Some("back"),
                _ => None,
            };
            if let Some(id) = id
                && (data == "g"
                    || self.view == TasksView::Detail && back
                    || items(&value["actions"])
                        .iter()
                        .any(|action| action["id"] == id))
            {
                (self.action)(Some(id), None);
                return;
            }
            if self.view != TasksView::List {
                self.content_input(data);
                return;
            }
            let size = items(&value["items"]).len();
            let delta = if key(data, "up") {
                -1
            } else if key(data, "down") {
                1
            } else {
                0
            };
            self.selected = self
                .selected
                .saturating_add_signed(delta)
                .min(size.saturating_sub(1));
            self.scroll = (self.selected + 1).saturating_sub(LIST_ROWS);
            if enter && let Some(id) = self.selected_id() {
                (self.action)(Some("detail"), Some(id));
            }
            return;
        }
        let Source::Local {
            ids,
            request_details,
            ..
        } = &self.source
        else {
            return;
        };
        if data == "r" {
            (self.action)(Some("refresh"), None);
        } else if data == "g" || self.view == TasksView::Detail && back {
            self.view = if data == "g" && self.view != TasksView::Graph {
                TasksView::Graph
            } else {
                TasksView::List
            };
            self.content_scroll = 0;
        } else if self.view != TasksView::List {
            self.content_input(data);
        } else if enter && !ids.is_empty() {
            self.view = TasksView::Detail;
            self.content_scroll = 0;
            if *request_details {
                (self.action)(Some("detail"), self.selected_id());
            }
        } else if let Some(delta) = movement(data, LIST_ROWS, ids.len()) {
            self.selected = self
                .selected
                .saturating_add_signed(delta)
                .min(ids.len().saturating_sub(1));
            self.clamp_selection(ids.len());
        }
    }
}

fn movement(data: &str, page: usize, total: usize) -> Option<isize> {
    if key(data, "up") || data == "k" {
        Some(-1)
    } else if key(data, "down") || data == "j" {
        Some(1)
    } else if key(data, "ctrl+u") {
        Some(-(page as isize))
    } else if key(data, "ctrl+d") {
        Some(page as isize)
    } else if key(data, "home") {
        Some(-(total as isize))
    } else if key(data, "end") {
        Some(total as isize)
    } else {
        None
    }
}

fn icon(theme: &Theme, status: &str) -> String {
    let (role, icon) = match status {
        "completed" => (Success, "✓"),
        "in_progress" => (Accent, "◐"),
        "blocked" | "waiting" => (Warning, "⊘"),
        "cancelled" => (Dim, "×"),
        _ => (Muted, "○"),
    };
    theme.fg(role, icon)
}

fn wrap(line: &str, width: usize) -> Vec<String> {
    let prefix = &line[..line.len()
        - line
            .trim_start_matches(|c: char| {
                felan_tui_core::utils::is_whitespace_char(c.encode_utf8(&mut [0; 4]))
            })
            .len()];
    wrap_text_with_ansi(
        &line[prefix.len()..],
        width.saturating_sub(prefix.encode_utf16().count()).max(1),
    )
    .into_iter()
    .map(|s| format!("{prefix}{s}"))
    .collect()
}

fn detail_header(t: &Theme, id: &str) -> String {
    t.fg(Accent, &t.bold(id))
        + &t.fg(
            Dim,
            "  backspace/← tasks • ↑↓ scroll • g graph • r refresh • q/esc close",
        )
}

fn graph_header(t: &Theme, summary: &str) -> Vec<String> {
    vec![
        t.fg(Accent, &t.bold("Task Graph"))
            + &t.fg(Dim, "  ↑↓ scroll • g tasks • r refresh • q/esc close"),
        t.fg(Muted, summary),
    ]
}

const WORK_FIELDS: &[(&str, &str)] = &[
    ("description", "Description"),
    ("acceptanceCriteria", "Acceptance criteria"),
    ("blockedReason", "Blocked reason"),
    ("notes", "Notes"),
    ("result", "Result"),
];
const TIMELINE: &[(&str, &str)] = &[
    ("createdAt", "Created"),
    ("updatedAt", "Updated"),
    ("completedAt", "Completed"),
];

fn format_field(output: &mut Vec<String>, label: &str, value: &str) {
    let normalized = value.replace("\r\n", "\n");
    let mut segments = normalized.split('\n');
    output.push(format!(
        "  {label}: {}",
        segments.next().unwrap_or_default()
    ));
    output.extend(
        segments.map(|segment| format!("    {}", if segment.is_empty() { " " } else { segment })),
    );
}

fn local_text(s: &str) -> String {
    s.split('\r').map(clean).collect::<Vec<_>>().join("\r")
}

fn local_compact(s: &str, width: usize) -> String {
    clipped(&normalize_space(&local_text(s)), width)
}

fn local_line(state: &TaskState, task: &Value) -> String {
    let avail = state.availability(task);
    let owner = task["ownerSessionId"]
        .as_str()
        .map(local_text)
        .filter(|s| !s.is_empty())
        .map_or_else(String::new, |s| format!(" @{s}"));
    let waiting = if avail == "waiting" {
        let ids = state
            .incomplete(task)
            .iter()
            .map(|t| text(&t["id"]))
            .collect::<Vec<_>>()
            .join(",");
        format!(" ← waiting on {ids}")
    } else {
        task["blockedReason"]
            .as_str()
            .map(local_text)
            .filter(|s| !s.is_empty())
            .map_or_else(String::new, |s| {
                format!(" — {}", clipped(&normalize_space(&s), 60))
            })
    };
    format!(
        "{} [P{}] {avail}{owner}  {}{waiting}",
        text(&task["id"]),
        felan_json::to_string(&task["priority"]),
        local_compact(text(&task["title"]), 100)
    )
}

fn local_detail(state: &TaskState, task: &Value) -> Vec<String> {
    let id = text(&task["id"]);
    let field = |key| task[key].as_str().map_or_else(|| "-".into(), local_text);
    let title = field("title");
    let mut body = vec![String::new(), format!("Task {id}")];
    body.extend(title.split('\n').map(str::to_owned));
    body.extend([
        String::new(),
        "Lifecycle".into(),
        format!("  Status: {}", text(&task["status"])),
        format!("  Availability: {}", state.availability(task)),
        format!("  Priority: P{}", felan_json::to_string(&task["priority"])),
        String::new(),
        "Execution".into(),
        format!("  Owner: {}", field("ownerSessionId")),
        String::new(),
        "Dependencies".into(),
    ]);
    for (label, related) in [
        (
            "Depends on",
            items(&task["blockedBy"])
                .iter()
                .map(text)
                .collect::<Vec<_>>(),
        ),
        (
            "Unblocks",
            state
                .dependents(id)
                .into_iter()
                .map(|t| text(&t["id"]))
                .collect::<Vec<_>>(),
        ),
    ] {
        body.push(format!("  {label} ({}):", related.len()));
        if related.is_empty() {
            body.push("    - None".into());
        }
        for id in related {
            body.push(if let Ok(t) = state.get(id) {
                format!(
                    "    - {id} · {} · {}",
                    state.availability(t),
                    local_compact(text(&t["title"]), 80)
                )
            } else {
                format!("    - {id} · missing")
            });
        }
    }
    body.extend([String::new(), "Work context".into()]);
    for (key, label) in WORK_FIELDS {
        format_field(&mut body, label, &field(key));
    }
    body.extend([String::new(), "Timeline".into()]);
    for (key, label) in TIMELINE {
        body.push(format!("  {label}: {}", field(key)));
    }
    body
}

fn element_detail(details: &Value) -> Vec<String> {
    let records = items(&details["records"]);
    let fields = records
        .iter()
        .filter_map(|record| Some((record["field"].as_str()?, clean(record["value"].as_str()?))))
        .collect::<HashMap<_, _>>();
    let field = |body: &mut Vec<String>, name, label| {
        if let Some(value) = fields.get(name) {
            format_field(body, label, if value.is_empty() { "-" } else { value });
        }
    };
    let mut body = vec![String::new()];
    if let Some(id) = fields.get("id").filter(|id| !id.is_empty()) {
        body.extend([
            format!("Task {id}"),
            fields.get("title").cloned().unwrap_or_default(),
            String::new(),
            "Lifecycle".into(),
        ]);
        field(&mut body, "status", "Status");
        field(&mut body, "availability", "Availability");
        format_field(
            &mut body,
            "Priority",
            &format!(
                "P{}",
                fields.get("priority").map_or("undefined", String::as_str)
            ),
        );
        body.extend([String::new(), "Execution".into()]);
        field(&mut body, "ownerSessionId", "Owner");
        body.push(String::new());
    }
    body.push("Dependencies".into());
    for (relation, label, total) in [
        ("prerequisite", "Depends on", &details["prerequisites"]),
        ("dependent", "Unblocks", &details["dependents"]),
    ] {
        body.push(format!("  {label} ({total}):"));
        if total.as_f64() == Some(0.0) {
            body.push("    - None".into());
        } else {
            for record in records
                .iter()
                .filter(|record| record["relation"] == relation)
            {
                let title = clipped(&normalize_space(&clean(text(&record["title"]))), 80);
                body.push(format!(
                    "    - {} · {} · {title}",
                    text(&record["id"]),
                    clean(text(&record["availability"]))
                ));
            }
        }
    }
    body.extend([String::new(), "Work context".into()]);
    for (name, label) in WORK_FIELDS {
        field(&mut body, name, label);
    }
    body.extend([String::new(), "Timeline".into()]);
    for (name, label) in TIMELINE {
        field(&mut body, name, label);
    }
    body
}
