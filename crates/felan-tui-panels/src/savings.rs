mod data;

use std::rc::Rc;

use felan_client::ui::decode_ui_markdown;
use felan_tui_core::{
    Component, Lines, MouseEvent, MouseEventType, MouseResponse, MouseResult, TuiHostHandle, lines,
    terminal_image::TerminalImagesHandle, utils::truncate_to_width,
};
use felan_tui_markdown::{Markdown, MarkdownOptions};
use felan_tui_view::{
    markdown_view::MarkdownView,
    renderers::panel_actions::{element_action, panel_source},
    theme::{Theme, ThemeColor::*, client_markdown_theme},
};
use serde_json::{Value, json};

use crate::{
    cell,
    charts::{bar, integer, sparkline},
    clean, items, key, number as num, text,
};
use data::{category, dashboard, format_tokens, format_usd, impact};

const TAB_LABELS: [&str; 4] = ["Overview", "Extensions", "Sessions", "Projects"];
const TAB_IDS: [&str; 4] = ["overview", "extensions", "sessions", "projects"];
const RANGE_LABELS: [&str; 5] = ["This session", "7 days", "30 days", "90 days", "All time"];
const RANGE_IDS: [&str; 5] = ["session", "7d", "30d", "90d", "all"];

#[derive(Clone, Debug)]
pub struct SavingsState {
    tab: usize,
    range: usize,
    scroll: [usize; 4],
    selected: usize,
    detail: Option<usize>,
}

impl Default for SavingsState {
    fn default() -> Self {
        Self {
            tab: 0,
            range: 2,
            scroll: [0; 4],
            selected: 0,
            detail: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BodyKey {
    tab: usize,
    range: usize,
    width: usize,
    selection: Option<(usize, Option<usize>)>,
}

pub struct SavingsPanel {
    source: Value,
    dashboard: Option<Value>,
    state: SavingsState,
    theme: Rc<Theme>,
    host: TuiHostHandle,
    done: Rc<dyn Fn(Option<Value>)>,
    markdown: MarkdownView,
    cache: Option<(BodyKey, Lines)>,
    closed: bool,
    maximum: usize,
}

impl SavingsPanel {
    pub fn new(
        source: &Value,
        state: Option<SavingsState>,
        theme: Rc<Theme>,
        host: TuiHostHandle,
        done: Rc<dyn Fn(Option<Value>)>,
    ) -> Result<Self, String> {
        let source = panel_source(source)?;
        if source["kind"] != "document" {
            return Err("Expected a savings dashboard document.".into());
        }
        let dashboard = dashboard(&source["data"]);
        let mut state = state.unwrap_or_else(|| {
            dashboard
                .as_ref()
                .map_or_else(SavingsState::default, |d| SavingsState {
                    tab: TAB_IDS
                        .iter()
                        .position(|v| d["initialTab"] == *v)
                        .unwrap_or_default(),
                    range: RANGE_IDS
                        .iter()
                        .position(|v| d["initialRange"] == *v)
                        .unwrap_or(2),
                    ..Default::default()
                })
        });
        if let Some(d) = &dashboard
            && state
                .detail
                .is_some_and(|i| i >= items(&d["sessions"]).len())
        {
            state.detail = None;
        }
        let t = theme.clone();
        let markdown = MarkdownView::new(Markdown::new(
            clean(&decode_ui_markdown(text(&source["markdown"]), false)),
            1,
            0,
            Rc::new(client_markdown_theme(move || t.clone())),
            None,
            MarkdownOptions::default(),
        ));
        Ok(Self {
            source,
            dashboard,
            state,
            theme,
            host,
            done,
            markdown,
            cache: None,
            closed: false,
            maximum: 0,
        })
    }

    pub fn with_terminal_images(mut self, images: TerminalImagesHandle) -> Self {
        self.markdown.set_terminal_images(Some(images));
        self
    }

    pub fn state(&self) -> &SavingsState {
        &self.state
    }
    pub fn source(&self) -> &Value {
        &self.source
    }
    fn heading(&self, s: &str) -> String {
        self.theme.fg(Accent, &self.theme.bold(s))
    }
    fn muted(&self, s: &str) -> String {
        self.theme.fg(Muted, s)
    }
    fn colored(&self, n: f64, value: String) -> String {
        if n < 0.0 {
            self.theme.fg(Warning, &value)
        } else {
            value
        }
    }
    fn usd(&self, n: f64, width: usize) -> String {
        self.colored(n, format!("{:>width$}", format_usd(n)))
    }
    fn tokens(&self, n: f64, width: usize) -> String {
        self.colored(n, format!("{:>width$}", format_tokens(n)))
    }
    fn selecting(&self) -> bool {
        self.dashboard.is_some() && self.state.tab == 2 && self.state.detail.is_none()
    }
    fn move_by(&mut self, delta: isize) {
        if self.selecting() {
            let count = self
                .dashboard
                .as_ref()
                .map_or(0, |d| items(&self.view(d)["sessions"]).len());
            self.state.selected = self
                .state
                .selected
                .saturating_add_signed(delta)
                .min(count.saturating_sub(1));
        } else {
            let scroll = &mut self.state.scroll[self.state.tab];
            *scroll = scroll.saturating_add_signed(delta).min(self.maximum);
        }
    }
    fn view<'a>(&self, d: &'a Value) -> &'a Value {
        &d["ranges"][self.state.range]
    }
    fn has(&self, id: &str) -> bool {
        items(&self.source["actions"])
            .iter()
            .any(|a| a["id"] == id && a["target"] == "element")
    }
    fn submit(&mut self, id: &str) {
        if self.has(id)
            && let Some(v) = element_action(&self.source, id, None, json!({}))
        {
            self.closed = true;
            (self.done)(Some(v));
        }
    }
    fn hints(&self) -> String {
        if self.dashboard.is_none() {
            return "Esc close · ↑↓ PgUp/PgDn scroll".into();
        }
        if self.state.detail.is_some() {
            return "Esc back · ↑↓ scroll".into();
        }
        let rows = if self.state.tab == 2 {
            "↑↓ select · Enter details"
        } else {
            "↑↓ PgUp/PgDn scroll"
        };
        format!(
            "Tab/1-4 tabs · r range · {rows} · {}Esc close",
            if self.has("refresh") {
                "R refresh · "
            } else {
                ""
            }
        )
    }

    fn header(&self, d: &Value) -> Vec<String> {
        let v = self.view(d);
        let title = format!(
            "{}  {} · {} saved · {} · {}",
            self.heading("Felan Code Savings"),
            clean(text(&v["label"])),
            self.usd(num(&v["totals"]["savedUsd"]), 0),
            counted(num(&v["totals"]["decisions"]), "decision"),
            counted(
                items(&v["sessions"]).len() as f64 + num(&v["omittedSessions"]),
                "session"
            )
        );
        let tabs = TAB_LABELS
            .iter()
            .enumerate()
            .map(|(i, label)| {
                if i == self.state.tab {
                    self.heading(&format!("[{} {label}]", i + 1))
                } else {
                    self.muted(&format!("{} {label}", i + 1))
                }
            })
            .collect::<Vec<_>>()
            .join("  ");
        let ranges = RANGE_LABELS
            .iter()
            .enumerate()
            .map(|(i, label)| {
                if i == self.state.range {
                    self.heading(&format!("[{label}]"))
                } else {
                    self.muted(label)
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
        vec![
            title,
            tabs,
            format!("{} {ranges}", self.muted("Range")),
            String::new(),
        ]
    }

    fn body(&self, d: &Value, width: usize) -> Lines {
        lines(match self.state.tab {
            1 => self.extensions(d, width),
            2 => self.state.detail.map_or_else(
                || self.sessions(d, width),
                |index| self.detail(d, index, width),
            ),
            3 => self.projects(d, width),
            _ => self.overview(d, width),
        })
    }

    fn overview(&self, d: &Value, width: usize) -> Vec<String> {
        let v = self.view(d);
        let t = &v["totals"];
        let project = d["currentProject"].as_u64().map_or_else(
            || "This project".into(),
            |i| {
                format!(
                    "This project ({})",
                    clean(text(&d["projects"][i as usize]["label"]))
                )
            },
        );
        let current = |key| {
            let n = &v[key];
            format!(
                "{} · {}",
                self.usd(num(&n["savedUsd"]), 0),
                counted(num(&n["decisions"]), "decision")
            )
        };
        let mut rows = vec![
            format!(
                "Saved {}   Baseline {}   Actual {}   Decisions {}   {}",
                self.usd(num(&t["savedUsd"]), 0),
                format_usd(num(&t["baselineUsd"])),
                format_usd(num(&t["actualUsd"])),
                integer(num(&t["decisions"])),
                self.colored(num(&t["savedTokens"]), impact(num(&t["savedTokens"])))
            ),
            format!(
                "This session {}   {project} {}",
                current("currentSession"),
                current("currentProject")
            ),
        ];
        let n = num(&v["unpriced"]["decisions"]);
        if n != 0.0 {
            rows.push(self.theme.fg(
                Warning,
                &format!(
                    "{} without a price are excluded from USD totals ({}).",
                    counted(n, "decision"),
                    impact(num(&v["unpriced"]["savedTokens"]))
                ),
            ));
        }
        rows.extend([String::new(), self.heading("By category")]);
        let categories = items(&v["categories"]);
        if categories.is_empty() {
            rows.push(self.muted("No measured savings in this range."));
        }
        rows.extend(self.bars(categories, |r| category(text(&r["category"])), width));
        let trend = &v["trend"];
        let points = items(&trend["points"]);
        rows.extend([
            String::new(),
            self.heading(&format!("Savings per {}", text(&trend["granularity"]))),
            self.theme.fg(
                Accent,
                &sparkline(
                    &points
                        .iter()
                        .map(|p| num(&p["savedUsd"]).max(0.0))
                        .collect::<Vec<_>>(),
                    width.saturating_sub(2).max(8),
                ),
            ),
        ]);
        if let (Some(first), Some(last)) = (points.first(), points.last()) {
            let peak = points.iter().fold(first, |best, p| {
                if num(&p["savedUsd"]) > num(&best["savedUsd"]) {
                    p
                } else {
                    best
                }
            });
            rows.push(self.muted(&format!(
                "{} → {} · peak {} on {}",
                text(&first["period"]),
                text(&last["period"]),
                format_usd(num(&peak["savedUsd"])),
                text(&peak["period"])
            )));
        }
        rows.extend([String::new(), self.heading("By extension")]);
        let extensions = items(&v["extensions"]);
        if extensions.is_empty() {
            rows.push(self.muted("No measured savings in this range."));
        }
        rows.extend(self.bars(
            extensions,
            |row| text(&d["extensions"][index(row, "extension")]["label"]),
            width,
        ));
        rows.extend([String::new(), self.muted("API-equivalent estimates priced from the model catalog when each decision was measured. Days are UTC.")]);
        if let Some(day) = d["firstDay"].as_str() {
            rows.push(self.muted(&format!("Measurements retained since {day}.")));
        }
        rows.extend(items(&d["diagnostics"]).iter().map(|v| {
            self.theme
                .fg(Warning, &format!("Warning: {}", clean(text(v))))
        }));
        rows
    }

    fn extensions(&self, d: &Value, width: usize) -> Vec<String> {
        let v = self.view(d);
        let extensions = items(&v["extensions"]);
        if extensions.is_empty() {
            return vec![self.muted("No measured savings in this range.")];
        }
        let name = width.saturating_sub(56).clamp(12, 28);
        let mut rows = vec![self.heading(&format!(
            "{:<name$} {:<20} {:>10} {:>12} {:>12}",
            "Extension", "Category", "Decisions", "Tokens saved", "Saved"
        ))];
        for row in extensions {
            let e = &d["extensions"][index(row, "extension")];
            rows.push(format!(
                "{} {:<20} {:>10} {} {}",
                cell(&clean(text(&e["label"])), name),
                category(text(&e["category"])),
                integer(num(&row["decisions"])),
                self.tokens(num(&row["savedTokens"]), 12),
                self.usd(num(&row["savedUsd"]), 12)
            ));
            for o in items(&row["operations"]) {
                let label = format!(
                    "  {} · {} · {}",
                    text(&o["operation"]),
                    if o["basis"] == "observed-comparison" {
                        "observed"
                    } else {
                        "estimated"
                    },
                    text(&o["method"])
                );
                rows.push(self.muted(&format!(
                    "{} {:>10} {:>12} {:>12}",
                    cell(&clean(&label), name + 21),
                    integer(num(&o["decisions"])),
                    format_tokens(num(&o["savedTokens"])),
                    format_usd(num(&o["savedUsd"]))
                )));
            }
        }
        rows.extend([String::new(), self.muted("Observed savings compare real outcomes; estimated savings compare against a modelled baseline. Negative tokens saved mean the optimization used more tokens to reach a cheaper result.")]);
        let n = num(&v["unpriced"]["decisions"]);
        if n != 0.0 {
            rows.push(self.muted(&format!(
                "{} without a price are not included above.",
                counted(n, "decision")
            )));
        }
        rows
    }

    fn sessions(&self, d: &Value, width: usize) -> Vec<String> {
        let v = self.view(d);
        let sessions = items(&v["sessions"]);
        let project = (width / 6).clamp(8, 20);
        let title = width.saturating_sub(project + 46).max(12);
        let omitted = num(&v["omittedSessions"]);
        let mut rows = vec![
            self.muted(&format!(
                "{} with savings · ● this session",
                counted(sessions.len() as f64 + omitted, "session")
            )),
            String::new(),
            self.heading(&format!(
                "   {:<title$} {:<project$} {:<10} {:>9} {:>11}",
                "Session", "Project", "Last day", "Decisions", "Saved"
            )),
        ];
        if sessions.is_empty() {
            rows.push(self.muted("  No sessions with savings in this range."));
        }
        for (i, row) in sessions.iter().enumerate() {
            let s = &d["sessions"][index(row, "session")];
            let selected = i == self.state.selected;
            let line = format!(
                "{}{} {} {} {} {:>9} ",
                if selected { "›" } else { " " },
                if row["session"] == d["currentSession"] {
                    "●"
                } else {
                    " "
                },
                cell(&clean(text(&s["title"])), title),
                cell(
                    &clean(text(&d["projects"][index(s, "project")]["label"])),
                    project
                ),
                text(&s["lastDay"]),
                integer(num(&row["decisions"]))
            );
            let saved = num(&row["savedUsd"]);
            rows.push(if selected {
                self.theme
                    .fg(Accent, &format!("{line}{:>11}", format_usd(saved)))
            } else {
                format!("{line}{}", self.usd(saved, 11))
            });
        }
        if omitted != 0.0 {
            rows.extend([
                String::new(),
                self.muted(&format!(
                    "{} not listed.",
                    counted(omitted, "smaller session")
                )),
            ]);
        }
        rows
    }

    fn detail(&self, d: &Value, i: usize, width: usize) -> Vec<String> {
        let s = &d["sessions"][i];
        let ext = items(&s["extensions"]);
        let total = |key| ext.iter().map(|row| num(&row[key])).sum::<f64>();
        let name = width.saturating_sub(40).clamp(12, 28);
        let mut rows = vec![
            self.heading(&clean(text(&s["title"]))),
            self.muted(&format!(
                "{} · last measured {} · {}",
                clean(text(&d["projects"][index(s, "project")]["label"])),
                text(&s["lastDay"]),
                clean(text(&s["id"]))
            )),
            String::new(),
            format!(
                "All-time savings {} · {} · {}",
                self.usd(total("savedUsd"), 0),
                counted(total("decisions"), "decision"),
                self.colored(total("savedTokens"), impact(total("savedTokens")))
            ),
            String::new(),
            self.heading(&format!(
                "{:<name$} {:>10} {:>12} {:>12}",
                "Extension", "Decisions", "Tokens saved", "Saved"
            )),
        ];
        if ext.is_empty() {
            rows.push(self.muted("No measured savings for this session yet."));
        }
        rows.extend(ext.iter().map(|row| {
            format!(
                "{} {:>10} {} {}",
                cell(
                    &clean(text(&d["extensions"][index(row, "extension")]["label"])),
                    name
                ),
                integer(num(&row["decisions"])),
                self.tokens(num(&row["savedTokens"]), 12),
                self.usd(num(&row["savedUsd"]), 12)
            )
        }));
        rows
    }

    fn projects(&self, d: &Value, width: usize) -> Vec<String> {
        let projects = items(&self.view(d)["projects"]);
        if projects.is_empty() {
            return vec![self.muted("No projects with savings in this range.")];
        }
        let name = (width / 4).clamp(10, 28);
        let bar_width = width.saturating_sub(name + 40).max(4);
        let max = maximum(projects);
        let mut rows = vec![self.heading(&format!(
            "{:<pad$} {} {:>11} {:>9} {:>10}",
            "Project",
            " ".repeat(bar_width),
            "Saved",
            "Sessions",
            "Decisions",
            pad = name + 2
        ))];
        rows.extend(projects.iter().map(|row| {
            let marker = if row["project"] == d["currentProject"] {
                "●"
            } else {
                " "
            };
            let n = num(&row["savedUsd"]);
            format!(
                "{} {marker} {} {} {:>9} {:>10}",
                cell(
                    &clean(text(&d["projects"][index(row, "project")]["label"])),
                    name
                ),
                self.theme.fg(Accent, &bar(n, max, bar_width)),
                self.usd(n, 11),
                integer(num(&row["sessions"])),
                integer(num(&row["decisions"]))
            )
        }));
        rows
    }

    fn bars<'a>(
        &self,
        rows: &'a [Value],
        label: impl Fn(&'a Value) -> &'a str,
        width: usize,
    ) -> Vec<String> {
        let name = rows
            .iter()
            .map(|r| label(r).encode_utf16().count())
            .fold(10, usize::max)
            .min(24);
        let bar_width = width.saturating_sub(name + 34).max(4);
        let max = maximum(rows);
        rows.iter()
            .map(|row| {
                let n = num(&row["savedUsd"]);
                format!(
                    "{} {} {} {:>15}",
                    cell(&clean(label(row)), name),
                    self.theme.fg(Accent, &bar(n, max, bar_width)),
                    self.usd(n, 11),
                    counted(num(&row["decisions"]), "decision")
                )
            })
            .collect()
    }
}

impl Component for SavingsPanel {
    fn invalidate(&mut self) {
        self.markdown.invalidate();
        self.cache = None;
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let (header, body) = if let Some(d) = &self.dashboard {
            let k = BodyKey {
                tab: self.state.tab,
                range: self.state.range,
                width,
                selection: (self.state.tab == 2)
                    .then_some((self.state.selected, self.state.detail)),
            };
            let body = if let Some((cached, body)) = &self.cache
                && *cached == k
            {
                body.clone()
            } else {
                let body = self.body(d, width);
                self.cache = Some((k, body.clone()));
                body
            };
            (self.header(d), body)
        } else {
            (
                vec![
                    self.heading(&clean(text(&self.source["title"]))),
                    String::new(),
                ],
                self.markdown.render(width),
            )
        };
        let visible = self
            .host
            .terminal_rows()
            .saturating_sub(header.len() + 1)
            .max(1);
        self.maximum = body.len().saturating_sub(visible);
        let start = &mut self.state.scroll[self.state.tab];
        *start = (*start).min(self.maximum);
        if self.dashboard.is_some() && self.state.tab == 2 && self.state.detail.is_none() {
            let row = 3 + self.state.selected;
            *start = (*start)
                .max((row + 1).saturating_sub(visible))
                .min(row)
                .min(self.maximum);
        }
        let start = *start;
        let blank = visible.saturating_sub(body.len().saturating_sub(start));
        let footer = self.theme.fg(Dim, &self.hints());
        lines(
            header
                .iter()
                .map(String::as_str)
                .chain(body.iter().skip(start).take(visible).map(AsRef::as_ref))
                .chain(std::iter::repeat_n("", blank))
                .chain(std::iter::once(footer.as_str()))
                .map(|line| truncate_to_width(line, width, "...", false)),
        )
    }
    fn handle_input(&mut self, data: &str) {
        if self.closed {
            return;
        }
        let page = self.host.terminal_rows().saturating_sub(9).max(1) as isize;
        if key(data, "escape") || data == "q" {
            if self.state.detail.take().is_none() {
                if self.has("close") {
                    self.submit("close");
                } else {
                    self.closed = true;
                    (self.done)(None);
                }
            }
        } else if key(data, "up") {
            self.move_by(-1);
        } else if key(data, "down") {
            self.move_by(1);
        } else if key(data, "pageUp") {
            self.move_by(-page);
        } else if key(data, "pageDown") {
            self.move_by(page);
        } else if key(data, "home") {
            self.move_by(isize::MIN);
        } else if key(data, "end") {
            self.move_by(isize::MAX);
        } else if key(data, "enter") && self.selecting() {
            self.state.detail = self
                .dashboard
                .as_ref()
                .and_then(|d| items(&self.view(d)["sessions"]).get(self.state.selected))
                .map(|row| index(row, "session"));
        } else if key(data, "tab") {
            self.state.tab = (self.state.tab + 1) % TAB_IDS.len();
            self.state.detail = None;
        } else if let [tab @ b'1'..=b'4'] = data.as_bytes() {
            self.state.tab = (*tab - b'1') as usize;
            self.state.detail = None;
        } else if data == "r" && self.dashboard.is_some() {
            self.state.range = (self.state.range + 1) % RANGE_IDS.len();
            self.state.scroll = [0; 4];
            self.state.selected = 0;
            self.state.detail = None;
        } else if data == "R" {
            self.submit("refresh");
        }
        if !self.closed {
            self.host.request_render();
        }
    }
    fn handle_mouse(&mut self, e: MouseEvent) -> Option<MouseResponse> {
        if self.closed || e.kind != MouseEventType::Wheel {
            return None;
        }
        self.move_by(e.wheel_delta.unwrap_or_default().signum() * 3);
        self.host.request_render();
        Some(MouseResponse::Direct(MouseResult {
            handled: true,
            ..Default::default()
        }))
    }
}

fn index(v: &Value, key: &str) -> usize {
    v[key].as_u64().unwrap_or_default() as usize
}
fn counted(n: f64, noun: &str) -> String {
    format!("{} {noun}{}", integer(n), if n == 1.0 { "" } else { "s" })
}
fn maximum(rows: &[Value]) -> f64 {
    rows.iter().map(|r| num(&r["savedUsd"])).fold(0.0, f64::max)
}
