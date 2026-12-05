use std::rc::Rc;

use felan_client::ui::decode_ui_markdown;
use felan_ext_background_bash::{
    COMPLETION_MESSAGE_TYPE,
    data::{parse_process_view_action, parse_process_view_request},
};
use felan_tui_core::{
    Component, Lines, component_handle, erase_component, lines,
    utils::{strip_terminal_sequences, truncate_to_width},
};
use felan_tui_view::{
    renderers::panel_actions::panel_source,
    subagents::agent_transcript::MessagePresentation,
    theme::{Theme, ThemeColor::*},
};
use serde_json::{Value, json};

use crate::{ActionSink, clean, items, key, text, utf16_prefix};

const PAGE: usize = 18;
const ROWS: usize = 28;

#[derive(Clone, Debug, Default)]
pub struct ProcessNavigation {
    pub selected_id: Option<String>,
    pub detail_key: Option<String>,
    pub scroll: usize,
    pub scope: Option<String>,
}

enum Mode {
    Element(ActionSink),
    Local {
        finish: Rc<dyn Fn(Value)>,
        now_ms: i64,
    },
}

pub struct ProcessesPanel {
    source: Value,
    theme: Rc<Theme>,
    mode: Mode,
    selected: usize,
    scroll: usize,
    closed: bool,
    output: Vec<String>,
}

impl ProcessesPanel {
    pub fn from_element(
        source: &Value,
        theme: Rc<Theme>,
        navigation: ProcessNavigation,
        action: ActionSink,
    ) -> Result<Self, String> {
        let source = panel_source(source)?;
        let selected = if navigation
            .scope
            .as_ref()
            .is_none_or(|scope| scope == &element_scope(&source))
        {
            index(items(&source["items"]), navigation.selected_id.as_deref())
        } else {
            None
        }
        .unwrap_or_default();
        let output = element_output(&source);
        Ok(Self {
            source,
            theme,
            mode: Mode::Element(action),
            selected,
            scroll: navigation.scroll,
            closed: false,
            output,
        })
    }

    pub fn local(
        state: &Value,
        theme: Rc<Theme>,
        navigation: ProcessNavigation,
        now_ms: i64,
        finish: Rc<dyn Fn(Value)>,
    ) -> Result<Self, &'static str> {
        let source = parse_process_view_request(state)?;
        let entries = items(&source["jobs"]);
        let selected = index(entries, navigation.selected_id.as_deref())
            .or_else(|| index(entries, source["selectedId"].as_str()))
            .unwrap_or_default();
        let detail = &source["detail"];
        let output = split(text(&detail["text"]));
        let max = output.len().saturating_sub(ROWS);
        let scroll = if detail.is_object() && detail_key(detail) == navigation.detail_key {
            navigation.scroll.min(max)
        } else if detail["index"].as_u64() == Some(0) && count(&detail["chunks"]) > 1 {
            0
        } else {
            max
        };
        Ok(Self {
            source,
            theme,
            mode: Mode::Local { finish, now_ms },
            selected,
            scroll,
            closed: false,
            output,
        })
    }

    pub fn set_now(&mut self, now: i64) {
        if let Mode::Local { now_ms, .. } = &mut self.mode {
            *now_ms = now;
        }
    }

    pub fn navigation(&self) -> ProcessNavigation {
        let element = matches!(self.mode, Mode::Element(_));
        ProcessNavigation {
            selected_id: items(&self.source[if element { "items" } else { "jobs" }])
                .get(self.selected)
                .and_then(|item| item["id"].as_str())
                .map(str::to_owned),
            detail_key: if element {
                None
            } else {
                detail_key(&self.source["detail"])
            },
            scroll: self.scroll,
            scope: element.then(|| element_scope(&self.source)),
        }
    }

    pub fn update_element(&mut self, source: &Value) -> Result<bool, String> {
        if self.closed || !matches!(self.mode, Mode::Element(_)) {
            return Ok(false);
        }
        let next = panel_source(source)?;
        if next["id"] != self.source["id"] || next["kind"] != self.source["kind"] {
            return Ok(false);
        }
        let selected = if element_scope(&self.source) == element_scope(&next) {
            self.navigation().selected_id
        } else {
            None
        };
        self.selected = index(items(&next["items"]), selected.as_deref()).unwrap_or_default();
        self.output = element_output(&next);
        self.source = next;
        Ok(true)
    }

    fn send(&mut self, action: Value) {
        let Mode::Local { finish, .. } = &self.mode else {
            return;
        };
        let mut request =
            json!({"viewId": self.source["viewId"], "sequence": self.source["sequence"]});
        if let (Value::Object(request), Value::Object(action)) = (&mut request, action) {
            request.extend(action);
        }
        if let Ok(request) = parse_process_view_action(&request, &self.source) {
            self.closed = true;
            finish(request);
        }
    }

    fn element_input(&mut self, data: &str, action: &ActionSink) {
        let source = &self.source;
        let document = source["kind"] == "document";
        if data == "q" || key(data, "escape") {
            action(Some("close"), None);
            return;
        }
        if data == "a" {
            action(None, None);
            return;
        }
        let id = match data {
            "r" => Some("refresh"),
            "s" => Some("stop"),
            "k" => Some("kill"),
            "[" => Some(if document {
                "previous-output"
            } else {
                "previous"
            }),
            "]" => Some(if document { "next-output" } else { "next" }),
            "h" if !document => Some(if has_action(source, "recent") {
                "recent"
            } else {
                "history"
            }),
            _ if !document && key(data, "ctrl+r") => Some("search"),
            _ if !document && key(data, "ctrl+d") => Some("next"),
            _ if !document && key(data, "ctrl+u") => Some("previous"),
            _ => None,
        };
        if let Some(id) = id
            && has_action(source, id)
        {
            action(Some(id), None);
            return;
        }
        if document {
            if key(data, "left") || key(data, "backspace") {
                action(Some("list"), None);
            } else {
                self.scroll = self
                    .scroll
                    .saturating_add_signed(delta(data, ROWS))
                    .min(self.output.len().saturating_sub(ROWS));
            }
        } else {
            let entries = items(&source["items"]);
            let max = entries.len().saturating_sub(1);
            self.selected = if key(data, "home") {
                0
            } else if key(data, "end") {
                max
            } else {
                self.selected.saturating_add_signed(delta(data, 0)).min(max)
            };
            if (key(data, "return") || key(data, "right"))
                && let Some(item) = entries.get(self.selected)
            {
                action(Some("read"), item["id"].as_str());
            }
        }
    }

    fn local_input(&mut self, data: &str) {
        if data == "q" || key(data, "escape") {
            self.send(json!({"action":"close"}));
            return;
        }
        let jobs = items(&self.source["jobs"]);
        let detail = &self.source["detail"];
        let job = if detail.is_object() {
            jobs.iter().find(|job| job["id"] == detail["id"])
        } else {
            jobs.get(self.selected)
        };
        if matches!(data, "s" | "k") {
            if let Some(job) = job {
                self.send(json!({"action":"signal", "id":job["id"], "signal":if data == "s" { "SIGTERM" } else { "SIGKILL" }}));
            }
            return;
        }
        if data == "r" {
            self.send(json!({"action":"refresh"}));
            return;
        }
        let home = data == "g" || key(data, "home");
        let end = data == "G" || key(data, "end");
        if detail.is_object() {
            let index = count(&detail["index"]);
            let last = count(&detail["chunks"]).saturating_sub(1);
            if key(data, "left") || key(data, "backspace") {
                self.send(json!({"action":"list"}));
                return;
            }
            if let Some(index) = match data {
                "[" => index.checked_sub(1),
                "]" if index < last => Some(index + 1),
                _ if home && index > 0 => Some(0),
                _ if end && index < last => Some(last),
                _ => None,
            } {
                self.send(json!({"action":"output", "index":index}));
                return;
            }
            let max = self.output.len().saturating_sub(ROWS);
            self.scroll = if home {
                0
            } else if end {
                max
            } else {
                self.scroll
                    .saturating_add_signed(delta(data, ROWS))
                    .min(max)
            };
            return;
        }
        if (key(data, "return") || key(data, "right"))
            && let Some(job) = job
        {
            self.send(json!({"action":"detail", "id":job["id"]}));
            return;
        }
        if jobs.is_empty() {
            return;
        }
        let offset = count(&self.source["offset"]);
        let last = count(&self.source["total"]).saturating_sub(1) / PAGE * PAGE;
        let target = self.selected as isize + delta(data, PAGE);
        let jump = if home && offset > 0 {
            Some((0, "first"))
        } else if end && offset != last {
            Some((last, "last"))
        } else if target < 0 && offset > 0 {
            Some((offset - PAGE, "last"))
        } else if target >= jobs.len() as isize && offset < last {
            Some((offset + PAGE, "first"))
        } else {
            None
        };
        if let Some((offset, select)) = jump {
            self.send(json!({"action":"page", "offset":offset, "select":select}));
        } else {
            self.selected = if home {
                0
            } else if end {
                jobs.len() - 1
            } else {
                (target.max(0) as usize).min(jobs.len() - 1)
            };
        }
    }

    fn render_element(&self) -> Vec<String> {
        let s = &self.source;
        let mut output = vec![
            self.theme
                .fg(Accent, &self.theme.bold(&plain(text(&s["title"])))),
        ];
        if s["kind"] == "document" {
            output.push("← list · ↑↓ scroll · ctrl+u/d page · [/] chunks · s stop · k kill · r refresh · a actions · q/esc close".into());
            output.extend(self.output.iter().skip(self.scroll).take(ROWS).cloned());
        } else {
            output.extend([
                plain(text(&s["fallback"])),
                "↑↓ select · enter output · r refresh · a actions · q/esc close".into(),
            ]);
            let mut shortcuts = Vec::new();
            if has_action(s, "search") {
                shortcuts.push("ctrl+r search history");
            }
            if has_action(s, "recent") {
                shortcuts.push("h recent 10");
            } else if has_action(s, "history") {
                shortcuts.push("h all history");
            }
            if s["paging"]["previousActionId"].is_string() {
                shortcuts.push("[ / ctrl+u previous");
            }
            if s["paging"]["nextActionId"].is_string() {
                shortcuts.push("] / ctrl+d next/scan");
            }
            if !shortcuts.is_empty() {
                output.push(shortcuts.join(" · "));
            }
            output.extend(items(&s["items"]).iter().enumerate().map(|(i, item)| {
                let v = &item["values"];
                plain(&format!(
                    "{} {}  {}  {}{}",
                    self.marker(i),
                    text(&item["id"]),
                    text(&v["status"]),
                    text(&v["command"]),
                    suffix(&v["clipped"], "…")
                ))
            }));
        }
        output
    }

    fn render_local(&self, now: i64) -> Vec<String> {
        let t = &self.theme;
        let s = &self.source;
        let mut output = vec![t.fg(Accent, &t.bold("Background processes"))];
        let notice = text(&s["notice"]);
        if !notice.is_empty() {
            output.push(t.fg(Warning, &plain(notice)));
        }
        let detail = &s["detail"];
        let jobs = items(&s["jobs"]);
        if let Some(job) = jobs.iter().find(|j| j["id"] == detail["id"]) {
            output.extend([format!("{} · {}", text(&job["id"]), text(&job["status"])), format!("command={}{}", plain(text(&job["command"])), suffix(&job["commandTruncated"], "… [preview]")), t.fg(Dim, "← list · ↑↓ scroll · ctrl+u/d page · [ ] chunks · g/G top/bottom · s stop · k kill · r refresh · q close"), format!("Bounded tail · chunk {}/{}", count(&detail["index"]) + 1, detail["chunks"])]);
            output.extend(self.output.iter().skip(self.scroll).take(ROWS).cloned());
        } else {
            let offset = count(&s["offset"]);
            let total = count(&s["total"]);
            output.extend([
                format!(
                    "{} running · ↑↓ select · enter open · s stop · k kill · r refresh · q close",
                    s["running"]
                ),
                format!(
                    "Showing processes {}-{}/{total}",
                    if total == 0 { 0 } else { offset + 1 },
                    offset + jobs.len()
                ),
            ]);
            if jobs.is_empty() {
                output.push("No background processes found for this workspace.".into());
            }
            output.extend(jobs.iter().enumerate().map(|(i, job)| {
                let status = text(&job["status"]);
                let end = job["completedAt"].as_i64().unwrap_or_else(|| {
                    if status == "running" {
                        now
                    } else {
                        job["updatedAt"].as_i64().unwrap_or_default()
                    }
                });
                let seconds = end
                    .saturating_sub(job["startedAt"].as_i64().unwrap_or_default())
                    .max(0)
                    / 1000;
                format!(
                    "{} {}  {status}  {seconds}s  {}{}",
                    self.marker(i),
                    text(&job["id"]),
                    plain(text(&job["command"])).replace('\n', " "),
                    suffix(&job["commandTruncated"], "…")
                )
            }));
        }
        output
    }

    fn marker(&self, index: usize) -> &str {
        if index == self.selected { "▶" } else { " " }
    }
}

impl Component for ProcessesPanel {
    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let output = match self.mode {
            Mode::Element(_) => self.render_element(),
            Mode::Local { now_ms, .. } => self.render_local(now_ms),
        };
        let border = self.theme.fg(Border, &"─".repeat(width));
        lines(
            std::iter::once(border.clone())
                .chain(
                    output
                        .iter()
                        .map(|s| truncate_to_width(s, width, "…", false)),
                )
                .chain(std::iter::once(border)),
        )
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn handle_input(&mut self, data: &str) {
        if self.closed {
            return;
        }
        match &self.mode {
            Mode::Element(action) => self.element_input(data, &action.clone()),
            Mode::Local { .. } => self.local_input(data),
        }
    }
}

fn has_action(source: &Value, id: &str) -> bool {
    items(&source["actions"])
        .iter()
        .any(|entry| entry["id"] == id)
}
fn index(entries: &[Value], id: Option<&str>) -> Option<usize> {
    id.and_then(|id| entries.iter().position(|item| item["id"] == id))
}
fn detail_key(detail: &Value) -> Option<String> {
    detail
        .is_object()
        .then(|| format!("{}:{}", text(&detail["id"]), detail["index"]))
}
fn element_scope(s: &Value) -> String {
    if s["kind"] == "view" {
        felan_json::to_string(&json!([s["query"]["values"], has_action(s, "recent")]))
    } else {
        text(&s["id"]).into()
    }
}
fn element_output(s: &Value) -> Vec<String> {
    if s["kind"] == "document" {
        split(&decode_ui_markdown(text(&s["markdown"]), true))
    } else {
        Vec::new()
    }
}
fn split(s: &str) -> Vec<String> {
    plain(s).split('\n').map(str::to_owned).collect()
}
fn plain(s: &str) -> String {
    clean(s).replace('\t', "")
}
fn count(v: &Value) -> usize {
    v.as_u64().unwrap_or_default() as usize
}
fn suffix<'a>(v: &Value, suffix: &'a str) -> &'a str {
    if v == true
        || v.as_str().is_some_and(|s| !s.is_empty())
        || v.as_f64().is_some_and(|n| n != 0.0)
    {
        suffix
    } else {
        ""
    }
}
fn delta(data: &str, page: usize) -> isize {
    if key(data, "up") {
        -1
    } else if key(data, "down") {
        1
    } else if key(data, "ctrl+u") {
        -(page as isize)
    } else if key(data, "ctrl+d") {
        page as isize
    } else {
        0
    }
}

pub fn completion_presentation() -> MessagePresentation {
    Rc::new(|message, expanded, style| {
        if message["customType"] != COMPLETION_MESSAGE_TYPE {
            return None;
        }
        let content = &message["content"];
        let fallback;
        let content = if let Some(content) = content.as_str() {
            content
        } else {
            fallback = items(content)
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            &fallback
        };
        Some(erase_component(&component_handle(Completion::new(
            &message["details"],
            content,
            expanded,
            style.padding,
            (style.theme)(),
        ))))
    })
}

pub struct Completion {
    header: String,
    details: Vec<String>,
    expanded: bool,
    padding: usize,
    theme: Rc<Theme>,
}

impl Completion {
    pub fn new(
        details: &Value,
        fallback: &str,
        expanded: bool,
        padding: usize,
        theme: Rc<Theme>,
    ) -> Self {
        let job = &details["job"];
        let status = text(&job["status"]);
        let valid = job["id"].is_string()
            && job["command"].is_string()
            && matches!(status, "completed" | "failed" | "killed" | "unknown")
            && (job["exitCode"].is_null() || job["exitCode"].is_number())
            && (job["signal"].is_null() || job["signal"].is_string())
            && job.get("error").is_none_or(Value::is_string);
        let (header, details) = if valid {
            let id = inline(text(&job["id"]));
            let command = inline(text(&job["command"]));
            let short = id
                .rsplit_once('-')
                .filter(|(_, s)| {
                    s.len() == 6
                        && s.bytes()
                            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
                })
                .map_or_else(|| utf16_prefix(&id, 12), |(_, s)| s.to_owned());
            let (role, icon) = match status {
                "completed" => (Success, "✓"),
                "failed" => (Error, "✗"),
                "killed" => (Dim, "■"),
                _ => (Warning, "?"),
            };
            let title = format!(
                "Background process {}",
                if status == "unknown" {
                    "status unknown"
                } else {
                    status
                }
            );
            let cmd = if !expanded && !text(&job["command"]).is_empty() {
                format!(" · $ {command}")
            } else {
                String::new()
            };
            let header = format!(
                "{} {}{}",
                theme.fg(role, icon),
                theme.bold(&title),
                theme.fg(Muted, &format!(" · {short}{cmd} · /processes details"))
            );
            let mut outcome = id.clone();
            if job["exitCode"].is_number() {
                outcome.push_str(&format!(
                    " · exit {}",
                    felan_json::to_string(&job["exitCode"])
                ));
            }
            if !text(&job["signal"]).is_empty() {
                outcome.push_str(&format!(" · signal {}", inline(text(&job["signal"]))));
            }
            if !text(&job["error"]).is_empty() {
                outcome.push_str(&format!(" · {}", inline(text(&job["error"]))));
            }
            (
                header,
                vec![
                    format!("$ {command}"),
                    outcome,
                    format!("Use read_background_bash with id \"{id}\" for output."),
                ],
            )
        } else {
            let details = strip_terminal_sequences(fallback)
                .replace('\r', "")
                .split('\n')
                .map(inline)
                .map(|s| {
                    let (mark, content) = s.split_once(' ').unwrap_or(("", &s));
                    if matches!(mark, "-" | "*" | "+")
                        || (!mark.is_empty() && mark.len() <= 6 && mark.bytes().all(|c| c == b'#'))
                    {
                        content.to_owned()
                    } else {
                        s
                    }
                })
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            let mut header = format!(
                "{} {}",
                theme.fg(Warning, "?"),
                theme.bold("Background process finished")
            );
            if let Some(first) = details.first() {
                header.push_str(&theme.fg(Muted, &format!(" · {first}")));
            }
            header.push_str(&theme.fg(Muted, " · /processes details"));
            (header, details)
        };
        Self {
            header,
            details,
            expanded,
            padding,
            theme,
        }
    }
}

impl Component for Completion {
    fn render(&mut self, width: usize) -> Lines {
        if width == 0 {
            return lines(std::iter::empty::<String>());
        }
        let pad = self.padding.min(width - 1);
        let inner = width.saturating_sub(pad * 2).max(1);
        let left = " ".repeat(pad);
        let line = |s: &str| format!("{left}{}", truncate_to_width(s, inner, "…", false));
        let mut out = vec![line(&self.header)];
        if self.expanded {
            out.extend(
                self.details
                    .iter()
                    .take(3)
                    .map(|s| line(&self.theme.fg(Dim, &format!("  {s}")))),
            );
            if self.details.len() > 3 {
                out.push(line(&self.theme.fg(
                    Dim,
                    &format!(
                        "  … {} more lines · /processes full details",
                        self.details.len() - 3
                    ),
                )));
            }
        }
        lines(out)
    }
}

fn inline(s: &str) -> String {
    let normalized = strip_terminal_sequences(s)
        .replace(|c| matches!(c, '\x00'..='\x1f' | '\x7f'..='\u{9f}'), " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if normalized.encode_utf16().count() > 240 {
        format!("{}…", utf16_prefix(&normalized, 239))
    } else {
        normalized
    }
}
