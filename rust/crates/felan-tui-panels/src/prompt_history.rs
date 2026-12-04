use std::rc::Rc;

use felan_client::ui::{decode_ui_markdown, ui_text};
use felan_tui_core::{CURSOR_MARKER, Component, Focusable, Lines, lines, utils::truncate_to_width};
use felan_tui_view::{
    renderers::panel_actions::panel_source,
    theme::{Theme, ThemeColor::*},
};
use serde_json::Value;
use time::OffsetDateTime;

use crate::{ActionSink, items, key, normalize_space, text, whitespace};
pub use felan_ext_prompt_history::{
    PromptHistoryScope as Scope, PromptHistorySearchState as SearchState,
};

const ROWS: usize = 12;
const DOCUMENT_ROWS: usize = 24;

#[derive(Clone, Debug, Default)]
pub struct PromptNavigation {
    pub scope: Scope,
    pub query: String,
    pub selected_index: usize,
    pub selected_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SearchRequest {
    pub generation: u64,
    pub scope: Scope,
    pub query: String,
    pub delay_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PromptResult {
    pub text: String,
    pub id: String,
}

pub type SearchSink = Rc<dyn Fn(SearchRequest)>;
pub type FormatDate = Rc<dyn Fn(i64) -> String>;

pub enum PromptMode {
    Element {
        action: ActionSink,
        use_prompt: Rc<dyn Fn()>,
    },
    Local {
        done: Rc<dyn Fn(Option<PromptResult>)>,
        state: SearchState,
    },
}

pub struct PromptHistoryPicker {
    theme: Rc<Theme>,
    overlay: bool,
    source: Option<Value>,
    mode: PromptMode,
    search: SearchSink,
    date: FormatDate,
    navigation: PromptNavigation,
    content: Vec<String>,
    generation: u64,
    closed: bool,
    focused: bool,
    cached: Option<(usize, Lines)>,
}

impl PromptHistoryPicker {
    pub fn from_element(
        source: &Value,
        options: PromptOptions,
        action: ActionSink,
        use_prompt: Rc<dyn Fn()>,
    ) -> Result<Self, String> {
        let source = panel_source(source)?;
        let mut picker = Self::new(options, PromptMode::Element { action, use_prompt });
        if source["kind"] == "view" {
            picker.navigation.selected_index = items(&source["items"])
                .iter()
                .position(|item| item["id"].as_str() == picker.navigation.selected_id.as_deref())
                .unwrap_or_default();
            if let Some(q) = source["query"]["values"]["query"].as_str() {
                picker.navigation.query = q.to_owned();
            }
            if let Some(s) = scope(text(&source["query"]["values"]["scope"])) {
                picker.navigation.scope = s;
            }
        } else {
            picker.content = ui_text(&decode_ui_markdown(text(&source["markdown"]), true))
                .split('\n')
                .map(str::to_owned)
                .collect();
        }
        picker.source = Some(source);
        Ok(picker)
    }

    pub fn local(options: PromptOptions, done: Rc<dyn Fn(Option<PromptResult>)>) -> Self {
        Self::new(
            options,
            PromptMode::Local {
                done,
                state: SearchState {
                    loading: true,
                    ..Default::default()
                },
            },
        )
    }

    fn new(options: PromptOptions, mode: PromptMode) -> Self {
        Self {
            theme: options.theme,
            overlay: options.overlay,
            source: None,
            mode,
            search: options.search,
            date: options.date,
            navigation: options.navigation,
            content: Vec::new(),
            generation: 0,
            closed: false,
            focused: false,
            cached: None,
        }
    }

    pub fn start_search(&mut self) {
        if self.generation == 0 && !self.closed && self.source.is_none() {
            self.search(self.navigation.scope, 0);
        }
    }

    pub fn update_search(&mut self, generation: u64, state: SearchState) -> bool {
        if self.closed || self.generation != generation {
            return false;
        }
        let PromptMode::Local { state: current, .. } = &mut self.mode else {
            return false;
        };
        self.navigation.selected_index = self
            .navigation
            .selected_index
            .min(state.items.len().saturating_sub(1));
        *current = state;
        self.invalidate();
        true
    }

    pub fn dispose(&mut self) {
        self.closed = true;
    }

    pub fn navigation(&self) -> PromptNavigation {
        let mut n = self.navigation.clone();
        n.selected_id = self
            .source
            .as_ref()
            .and_then(|s| items(&s["items"]).get(n.selected_index))
            .and_then(|v| v["id"].as_str())
            .map(str::to_owned);
        n
    }

    pub fn source(&self) -> Option<&Value> {
        self.source.as_ref()
    }

    fn search(&mut self, scope: Scope, delay: u64) {
        if let PromptMode::Local { state, .. } = &mut self.mode {
            *state = SearchState {
                loading: true,
                ..Default::default()
            };
        }
        self.generation = self.generation.wrapping_add(1);
        (self.search)(SearchRequest {
            generation: self.generation,
            scope,
            query: self.navigation.query.clone(),
            delay_ms: delay,
        });
        self.invalidate();
    }

    fn visible_start(&self, len: usize) -> usize {
        self.navigation
            .selected_index
            .saturating_sub(ROWS / 2)
            .min(len.saturating_sub(ROWS))
    }

    fn element_input(&mut self, data: &str, action: &ActionSink, use_prompt: &Rc<dyn Fn()>) {
        let Some(source) = &self.source else {
            return;
        };
        let document = source["kind"] == "document";
        let enter = key(data, "enter") || key(data, "return");
        if document && (key(data, "enter") || data == "u") {
            use_prompt();
            return;
        }
        if key(data, "escape") || key(data, "ctrl+c") {
            action(Some("close"), None);
            return;
        }
        if !document && scope_shortcut(data) {
            let search = items(&source["actions"])
                .iter()
                .find(|action| action["id"] == "search");
            if search.is_some_and(|s| {
                items(&s["input"]["fields"])
                    .iter()
                    .any(|f| f["id"] == "scope")
            }) {
                self.search(next(self.navigation.scope), 0);
            } else {
                action(Some("search"), None);
            }
            return;
        }
        if key(data, "alt+a") {
            action(None, None);
            return;
        }
        if !document && (key(data, "backspace") || printable(data)) {
            if key(data, "backspace") {
                self.navigation.query.pop();
            } else {
                self.navigation.query.push_str(data);
            }
            self.search(self.navigation.scope, 120);
            return;
        }
        if let Some(id) = match data {
            "[" => Some("previous"),
            "]" => Some("next"),
            _ => None,
        } && items(&source["actions"]).iter().any(|a| a["id"] == id)
        {
            action(Some(id), None);
            return;
        }
        let delta = if key(data, "up") {
            -1
        } else if key(data, "down") {
            1
        } else {
            0
        };
        if document {
            if key(data, "left") || key(data, "backspace") {
                action(Some("back"), None);
                return;
            }
            self.navigation.selected_index = self
                .navigation
                .selected_index
                .saturating_add_signed(delta)
                .min(self.content.len().saturating_sub(DOCUMENT_ROWS));
        } else {
            let entries = items(&source["items"]);
            self.navigation.selected_index = self
                .navigation
                .selected_index
                .saturating_add_signed(delta)
                .min(entries.len().saturating_sub(1));
            if enter && let Some(item) = entries.get(self.navigation.selected_index) {
                action(Some("detail"), item["id"].as_str());
            }
        }
    }

    fn local_input(&mut self, data: &str) {
        let PromptMode::Local { done, state } = &self.mode else {
            return;
        };
        if key(data, "escape") || key(data, "ctrl+c") {
            self.closed = true;
            done(None);
            return;
        }
        if key(data, "enter") || key(data, "return") {
            if let Some(i) = state.items.get(self.navigation.selected_index) {
                self.closed = true;
                done(Some(PromptResult {
                    id: i.id.clone(),
                    text: i.text.clone(),
                }));
            }
            return;
        }
        if scope_shortcut(data) {
            self.navigation.scope = next(self.navigation.scope);
            self.navigation.selected_index = 0;
            self.search(self.navigation.scope, 0);
            return;
        }
        let delta = if key(data, "up") || key(data, "ctrl+p") {
            -1
        } else if key(data, "down") || key(data, "ctrl+n") {
            1
        } else if key(data, "pageUp") {
            -(ROWS as isize)
        } else if key(data, "pageDown") {
            ROWS as isize
        } else {
            0
        };
        if delta != 0 {
            if !state.items.is_empty() {
                self.navigation.selected_index = self
                    .navigation
                    .selected_index
                    .saturating_add_signed(delta)
                    .min(state.items.len() - 1);
                self.invalidate();
            }
            return;
        }
        if key(data, "backspace") {
            if self.navigation.query.pop().is_none() {
                return;
            }
        } else if key(data, "delete") {
            self.navigation.query.clear();
        } else if printable(data) {
            self.navigation.query.push_str(data);
        } else {
            return;
        }
        self.navigation.selected_index = 0;
        self.search(
            self.navigation.scope,
            if self.navigation.scope == Scope::Session {
                0
            } else {
                120
            },
        );
    }

    fn render_element(&self, source: &Value, width: usize) -> Lines {
        let t = &self.theme;
        let document = source["kind"] == "document";
        let mut output = vec![
            t.fg(Accent, &t.bold(&ui_text(text(&source["title"])))),
            if document {
                "↑↓ scroll · enter use full prompt · ← results · [/] pages · Esc dismiss".into()
            } else {
                format!(
                    "Search: {} · ↑↓ navigate · enter use · Ctrl+R scope · Alt+A actions · Esc close",
                    ui_text(&self.navigation.query)
                )
            },
        ];
        if document {
            output.extend(
                self.content
                    .iter()
                    .skip(self.navigation.selected_index)
                    .take(DOCUMENT_ROWS)
                    .cloned(),
            );
        } else {
            let entries = items(&source["items"]);
            for (index, item) in entries
                .iter()
                .enumerate()
                .skip(self.visible_start(entries.len()))
                .take(ROWS)
            {
                let selected = index == self.navigation.selected_index;
                let v = &item["values"];
                let preview = ui_text(&format!(
                    "{} {}{}",
                    if selected { "›" } else { " " },
                    text(&v["preview"]),
                    if v["clipped"] == true { "…" } else { "" }
                ));
                output.push(if selected {
                    t.fg(Accent, &t.bold(&preview))
                } else {
                    preview
                });
                let stamp = v["timestamp"]
                    .as_i64()
                    .or_else(|| v["timestamp"].as_str().and_then(|s| s.parse().ok()))
                    .unwrap_or_default();
                output.push(t.fg(
                    Dim,
                    &ui_text(&format!(
                        "  {} · {} · {}",
                        text(&v["project"]),
                        text(&v["session"]),
                        (self.date)(stamp)
                    )),
                ));
            }
        }
        frame(
            output
                .iter()
                .map(|line| truncate_to_width(line, width.saturating_sub(2).max(1), "…", false)),
            width,
            self.overlay,
            t,
        )
    }

    fn render_local(&self, state: &SearchState, width: usize) -> Lines {
        let t = &self.theme;
        let n = &self.navigation;
        let count = state.items.len();
        let inner = if self.overlay {
            width.saturating_sub(2).max(1)
        } else {
            width
        };
        let fit = |s: String| truncate_to_width(&s, inner, "...", false);
        let scope = match n.scope {
            Scope::Session => "Current session",
            Scope::Project => "Current project",
            Scope::All => "All projects",
        };
        let count_label = state.total.map_or_else(
            || format!("({count})"),
            |total| {
                format!(
                    "({count}{}, scanned {}/{total})",
                    if state.complete { "" } else { "+" },
                    state.scanned
                )
            },
        );
        let cursor = if self.focused {
            format!("{CURSOR_MARKER}{}", t.fg(Accent, "▌"))
        } else {
            String::new()
        };
        let mut output = vec![
            fit(format!(
                " {} {} {scope} {}",
                t.fg(Accent, &t.bold("Prompt History")),
                t.fg(Muted, "·"),
                t.fg(Dim, &count_label)
            )),
            fit(format!(" {} {}{cursor}", t.fg(Muted, "Search:"), n.query)),
            String::new(),
        ];
        let start = self.visible_start(count);
        for i in 0..ROWS {
            if let Some(item) = state.items.get(start + i) {
                let selected = n.selected_index == start + i;
                let marker = if selected {
                    t.fg(Accent, "›")
                } else {
                    " ".into()
                };
                let preview = highlight(&normalize_space(&item.text), &n.query, t);
                let preview = if selected && n.query.trim().is_empty() {
                    t.bold(&preview)
                } else {
                    preview
                };
                output.push(fit(format!(" {marker} {preview}")));
                let cwd = &item.cwd;
                let project = if cwd.is_empty() {
                    "unknown project"
                } else {
                    cwd.rsplit(['/', '\\'])
                        .find(|s| !s.is_empty())
                        .unwrap_or(cwd)
                };
                let session = item
                    .session_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&item.session_label);
                let metadata = format!(
                    "   {}",
                    t.fg(
                        Dim,
                        &format!("{project} · {session} · {}", (self.date)(item.timestamp))
                    )
                );
                output.push(truncate_to_width(
                    &metadata,
                    inner.saturating_sub(4).max(1),
                    "...",
                    false,
                ));
            } else if i == 0 {
                let msg = if state.loading {
                    t.fg(Muted, "Searching prompt history…")
                } else {
                    t.fg(Warning, "No matching prompts")
                };
                output.extend([fit(format!("   {msg}")), String::new()]);
            } else {
                output.extend([String::new(), String::new()]);
            }
        }
        let status = if count == 0 {
            if state.loading {
                "Searching…"
            } else {
                "No matches"
            }
            .into()
        } else {
            format!(
                "Showing {}-{} of {count}{}",
                start + 1,
                (start + ROWS).min(count),
                if state.loading {
                    " · searching more…"
                } else {
                    ""
                }
            )
        };
        output.extend([
            fit(format!("  {}", t.fg(Dim, &status))),
            String::new(),
            fit(format!(
                " {}",
                t.fg(
                    Dim,
                    "↑/↓ move · Enter select · Cmd/Ctrl+R scope · Esc cancel"
                )
            )),
        ]);
        frame(output.into_iter(), width, self.overlay, t)
    }
}

pub struct PromptOptions {
    pub theme: Rc<Theme>,
    pub overlay: bool,
    pub navigation: PromptNavigation,
    pub search: SearchSink,
    pub date: FormatDate,
}

impl Focusable for PromptHistoryPicker {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, focused: bool) {
        if focused != self.focused {
            self.focused = focused;
            self.invalidate();
        }
    }
}

impl Component for PromptHistoryPicker {
    fn handles_input(&self) -> bool {
        true
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
    fn invalidate(&mut self) {
        self.cached = None;
    }
    fn handle_input(&mut self, data: &str) {
        if self.closed {
            return;
        }
        match &self.mode {
            PromptMode::Element { action, use_prompt } => {
                self.element_input(data, &action.clone(), &use_prompt.clone())
            }
            PromptMode::Local { .. } => self.local_input(data),
        }
    }
    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        if let Some(source) = &self.source {
            return self.render_element(source, width);
        }
        if let Some((cached, lines)) = &self.cached
            && *cached == width
        {
            return lines.clone();
        }
        let PromptMode::Local { state, .. } = &self.mode else {
            return lines([""]);
        };
        let result = self.render_local(state, width);
        self.cached = Some((width, result.clone()));
        result
    }
}

fn frame(output: impl Iterator<Item = String>, width: usize, overlay: bool, t: &Theme) -> Lines {
    if overlay {
        let inner = width.saturating_sub(2).max(1);
        let rule = "─".repeat(inner);
        let edge = t.fg(BorderMuted, "│");
        lines(
            std::iter::once(t.fg(BorderMuted, &format!("╭{rule}╮")))
                .chain(
                    output
                        .map(|s| format!("{edge}{}{edge}", truncate_to_width(&s, inner, "", true))),
                )
                .chain(std::iter::once(t.fg(BorderMuted, &format!("╰{rule}╯")))),
        )
    } else {
        let rule = t.fg(BorderMuted, &"─".repeat(width));
        lines(
            std::iter::once(rule.clone())
                .chain(output)
                .chain(std::iter::once(rule)),
        )
    }
}
fn printable(data: &str) -> bool {
    let mut c = data.chars();
    c.next().is_some_and(|c| c >= ' ') && c.next().is_none()
}
fn scope_shortcut(data: &str) -> bool {
    ["ctrl+s", "ctrl+r", "super+r"].iter().any(|s| key(data, s))
}
fn scope(s: &str) -> Option<Scope> {
    match s {
        "session" => Some(Scope::Session),
        "project" => Some(Scope::Project),
        "all" => Some(Scope::All),
        _ => None,
    }
}
fn next(scope: Scope) -> Scope {
    match scope {
        Scope::Session => Scope::Project,
        Scope::Project => Scope::All,
        Scope::All => Scope::Session,
    }
}

fn highlight(s: &str, query: &str, theme: &Theme) -> String {
    if query.trim_matches(whitespace).is_empty() {
        return s.to_owned();
    }
    let lower: Vec<_> = s.chars().map(|c| c.to_lowercase().to_string()).collect();
    let mut mask = vec![false; lower.len()];
    for token in query
        .to_lowercase()
        .split(whitespace)
        .filter(|s| !s.is_empty())
    {
        let token = token.chars().map(|c| c.to_string()).collect::<Vec<_>>();
        if let Some(start) = lower
            .windows(token.len())
            .position(|candidate| candidate == token)
        {
            mask[start..start + token.len()].fill(true);
        } else {
            let mut candidates = lower.iter().enumerate();
            let positions = token
                .iter()
                .map(|c| candidates.find(|(_, v)| *v == c).map(|(i, _)| i))
                .collect::<Option<Vec<_>>>();
            if let Some(positions) = positions {
                for i in positions {
                    mask[i] = true;
                }
            }
        }
    }
    let mut out = String::new();
    let mut start = 0;
    for run in mask.chunk_by(|a, b| a == b) {
        let chunk = &s[start..];
        let length = chunk.chars().take(run.len()).map(char::len_utf8).sum();
        let value = &chunk[..length];
        if run[0] {
            out.push_str(&theme.fg(Accent, &theme.bold(value)));
        } else {
            out.push_str(value);
        }
        start += length;
    }
    out
}

pub fn format_date_utc(timestamp_ms: i64) -> String {
    let Ok(date) = OffsetDateTime::from_unix_timestamp_nanos(i128::from(timestamp_ms) * 1_000_000)
    else {
        return "Invalid Date".into();
    };
    let hour = date.hour();
    let clock = if hour % 12 == 0 { 12 } else { hour % 12 };
    let period = if hour < 12 { "AM" } else { "PM" };
    format!(
        "{}/{}/{}, {clock}:{:02}:{:02} {period}",
        u8::from(date.month()),
        date.day(),
        date.year(),
        date.minute(),
        date.second()
    )
}
