mod data;

use std::{collections::HashMap, rc::Rc};

use felan_client::ui::decode_ui_markdown;
use felan_tui_core::{
    Component, Lines, MouseEvent, MouseEventType, MouseResponse, MouseResult, TuiHostHandle, lines,
    terminal_image::TerminalImagesHandle, utils::truncate_to_width,
};
use felan_tui_markdown::{Markdown, MarkdownOptions, MarkdownTheme};
use felan_tui_view::{
    markdown_view::MarkdownView,
    renderers::panel_actions::{element_action, panel_source},
    theme::{Theme, ThemeColor, ThemeColor::*, client_markdown_theme},
};
use serde_json::{Value, json};
use time::{Date, Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{
    cell,
    charts::{bar, format_count as count, heat, hour_labels, minutes, money, percent, sparkline},
    clean, fixed, items, key, number as num, text,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InsightsTab {
    #[default]
    Overview,
    Models,
    Projects,
    Sessions,
    Rage,
}
#[derive(Clone, Debug, Default)]
pub struct InsightsState {
    pub tab: InsightsTab,
    pub scroll: [usize; 5],
    metric: usize,
    sort: usize,
}

#[derive(Debug)]
pub enum InsightsOutcome {
    Action(Value),
    Search,
    Dismiss,
}

const TABS: [InsightsTab; 5] = [
    InsightsTab::Overview,
    InsightsTab::Models,
    InsightsTab::Projects,
    InsightsTab::Sessions,
    InsightsTab::Rage,
];
const LABELS: [&str; 5] = ["Overview", "Models", "Projects", "Sessions", "Rage"];
const METRICS: [&str; 3] = ["sessions", "tokens", "cost"];
const SORTS: [&str; 4] = ["messages", "sessions", "tokens", "cost"];

type BodyKey = (InsightsTab, usize, usize, usize);
pub type FormatStart = Rc<dyn Fn(OffsetDateTime) -> String>;

pub struct InsightsPanel {
    source: Value,
    dashboard: Option<Value>,
    state: InsightsState,
    theme: Rc<Theme>,
    host: TuiHostHandle,
    done: Rc<dyn Fn(InsightsOutcome)>,
    markdown: MarkdownView,
    cache: HashMap<BodyKey, Lines>,
    closed: bool,
    maximum: usize,
    format_start: FormatStart,
}

impl InsightsPanel {
    pub fn new(
        source: &Value,
        state: InsightsState,
        theme: Rc<Theme>,
        host: TuiHostHandle,
        done: Rc<dyn Fn(InsightsOutcome)>,
    ) -> Result<Self, String> {
        let source = panel_source(source)?;
        if source["kind"] != "document" {
            return Err("Expected an insights document.".into());
        }
        let dashboard = data::dashboard(&source["data"]);
        let markdown = MarkdownView::new(Markdown::new(
            clean(&decode_ui_markdown(text(&source["markdown"]), false)),
            1,
            0,
            Rc::new(markdown_theme(&theme)),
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
            cache: HashMap::new(),
            closed: false,
            maximum: 0,
            format_start: Rc::new(start_label_utc),
        })
    }

    pub fn with_terminal_images(mut self, images: TerminalImagesHandle) -> Self {
        self.markdown.set_terminal_images(Some(images));
        self
    }

    pub fn set_start_formatter(&mut self, format_start: FormatStart) {
        self.format_start = format_start;
        self.cache.clear();
    }

    pub fn state(&self) -> &InsightsState {
        &self.state
    }
    pub fn source(&self) -> &Value {
        &self.source
    }
    pub fn sessions_query(&self) -> &str {
        self.dashboard
            .as_ref()
            .map_or("", |d| text(&d["sessions"]["query"]))
    }
    fn has(&self, id: &str) -> bool {
        items(&self.source["actions"])
            .iter()
            .any(|a| a["id"] == id && a["target"] == "element")
    }
    fn submit(&mut self, id: &str, values: Value) {
        if self.has(id)
            && let Some(result) = element_action(&self.source, id, None, values)
        {
            self.closed = true;
            (self.done)(InsightsOutcome::Action(result));
        }
    }
    fn move_by(&mut self, delta: isize) {
        let sc = &mut self.state.scroll[self.state.tab as usize];
        *sc = sc.saturating_add_signed(delta).min(self.maximum);
    }
    fn hints(&self) -> String {
        if self.dashboard.is_none() {
            return "Esc close · ↑↓ PgUp/PgDn scroll".into();
        }
        let extra = match self.state.tab {
            InsightsTab::Overview => " · m metric",
            InsightsTab::Projects => " · s sort",
            InsightsTab::Sessions => " · ←/→ pages",
            _ => "",
        };
        format!(
            "Tab/1-5 tabs · ↑↓ PgUp/PgDn scroll · r range · / search · o open in browser{extra} · Esc close"
        )
    }
    fn heading(&self, s: &str) -> String {
        self.theme.fg(Accent, &self.theme.bold(s))
    }
    fn muted(&self, s: &str) -> String {
        self.theme.fg(Muted, s)
    }

    fn header(&self, d: &Value) -> Vec<String> {
        let mut rows = vec![format!(
            "{}  {} · {} sessions · {} projects · {} models",
            self.heading("Felan Code Insights"),
            clean(text(&d["range"]["label"])),
            count(num(&d["totals"]["sessions"])),
            items(&d["projects"]).len(),
            items(&d["models"]).len()
        )];
        rows.push(
            LABELS
                .iter()
                .enumerate()
                .map(|(i, label)| {
                    if i == self.state.tab as usize {
                        self.heading(&format!("[{} {label}]", i + 1))
                    } else {
                        self.muted(&format!("{} {label}", i + 1))
                    }
                })
                .collect::<Vec<_>>()
                .join("  "),
        );
        let notice = &d["notice"];
        if notice.is_object() {
            rows.push(self.theme.fg(
                if notice["level"] == "warning" {
                    Warning
                } else {
                    Accent
                },
                &clean(text(&notice["text"])),
            ));
        }
        rows.push(String::new());
        rows
    }

    fn body(&self, d: &Value, width: usize) -> Lines {
        let rows = match self.state.tab {
            InsightsTab::Overview => self.overview(d, width),
            InsightsTab::Models => self.models(d, width),
            InsightsTab::Projects => self.projects(d, width),
            InsightsTab::Sessions => self.sessions(d, width),
            InsightsTab::Rage => self.rage(d, width),
        };
        lines(rows)
    }

    fn overview(&self, d: &Value, width: usize) -> Vec<String> {
        let t = &d["totals"];
        let metric = METRICS[self.state.metric];
        let daily = items(&d["daily"]);
        let values = daily
            .iter()
            .map(|row| num(&row[metric]))
            .collect::<Vec<_>>();
        let peak = values.iter().copied().fold(0.0, f64::max);
        let c = |key| count(num(&t[key]));
        let m = |key| minutes(num(&t[key]));
        let mut rows = vec![
            format!(
                "Sessions {}   Messages {}   Active {}   Avg session {}",
                c("sessions"),
                c("messages"),
                m("durationMinutes"),
                m("avgSessionMinutes")
            ),
            format!(
                "Tokens {}   Cost {}   Multi-model sessions {}   Loaded {}",
                c("tokens"),
                money(num(&t["cost"])),
                c("multiModelSessions"),
                count(num(&d["loadedSessions"]))
            ),
            String::new(),
            format!(
                "{} {}",
                self.heading(&format!("Per day · {metric}")),
                self.muted("(m to change)")
            ),
        ];
        if let (Some(first), Some(last)) = (daily.first(), daily.last()) {
            rows.push(
                self.theme
                    .fg(Accent, &sparkline(&values, width.saturating_sub(2).max(8))),
            );
            rows.push(self.muted(&format!(
                "{} → {} · peak {}",
                text(&first["date"]),
                text(&last["date"]),
                if metric == "cost" {
                    money(peak)
                } else {
                    count(peak)
                }
            )));
        } else {
            rows.push(self.muted("No activity in this range."));
        }
        rows.extend([String::new(), self.heading("Activity calendar")]);
        rows.extend(self.calendar(d, width));
        rows.extend([
            self.muted("less · ░ ▒ ▓ █ more"),
            String::new(),
            self.heading("Session starts by hour (local time)"),
            self.theme.fg(Accent, &sparkline(&series(&d["hourly"]), 24)),
            self.muted(&hour_labels(24)),
            String::new(),
            self.heading("Top tools"),
        ]);
        let tools = items(&d["tools"]);
        if tools.is_empty() {
            rows.push(self.muted("No tool usage recorded."));
        }
        rows.extend(self.rank(tools, "name", width, name_width(tools, "name", 24)));
        rows.extend([
            String::new(),
            self.muted(&format!(
                "Full HTML report: {}",
                d["reportPath"].as_str().unwrap_or("not written")
            )),
        ]);
        rows
    }

    fn calendar(&self, d: &Value, width: usize) -> Vec<String> {
        const DATE: &[time::format_description::FormatItem<'static>] =
            time::macros::format_description!("[year]-[month]-[day]");
        let weeks = (width.saturating_sub(5) / 2).clamp(4, 53) as i64;
        let daily = items(&d["daily"])
            .iter()
            .map(|row| (text(&row["date"]), num(&row["sessions"])))
            .collect::<HashMap<_, _>>();
        let Some(end) = text(&d["range"]["to"])
            .get(..10)
            .and_then(|s| Date::parse(s, DATE).ok())
        else {
            return Vec::new();
        };
        let start = end.saturating_sub(Duration::days(
            (weeks - 1) * 7 + i64::from(end.weekday().number_days_from_monday()),
        ));
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
            .iter()
            .enumerate()
            .map(|(i, day)| {
                let cells = (0..weeks)
                    .map(|w| {
                        let date = start.saturating_add(Duration::days(w * 7 + i as i64));
                        if date > end {
                            return " ".into();
                        }
                        let date = date.format(DATE).unwrap_or_default();
                        let shade = heat(daily.get(date.as_str()).copied().unwrap_or_default());
                        self.theme
                            .fg(if shade == "·" { Dim } else { Accent }, shade)
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{day} {cells}")
            })
            .collect()
    }

    fn rank(&self, entries: &[Value], label: &str, width: usize, name: usize) -> Vec<String> {
        let max = maximum(entries, "count");
        entries
            .iter()
            .map(|row| {
                format!(
                    "{} {} {}",
                    cell(text(&row[label]), name),
                    self.theme.fg(
                        Accent,
                        &bar(
                            num(&row["count"]),
                            max,
                            width.saturating_sub(name + 12).max(4)
                        )
                    ),
                    count(num(&row["count"]))
                )
            })
            .collect()
    }

    fn models(&self, d: &Value, width: usize) -> Vec<String> {
        let models = items(&d["models"]);
        if models.is_empty() {
            return vec![self.muted("No model usage in this range.")];
        }
        let name = name_width(models, "name", 24);
        let max = maximum(models, "tokens");
        let mut rows = vec![self.heading("Token share")];
        rows.extend(models.iter().map(|row| {
            format!(
                "{} {} {} tokens",
                cell(text(&row["name"]), name),
                self.theme.fg(
                    Accent,
                    &bar(
                        num(&row["tokens"]),
                        max,
                        width.saturating_sub(name + 26).max(4)
                    )
                ),
                count(num(&row["tokens"]))
            )
        }));
        rows.extend([String::new(), self.heading("Efficiency")]);
        rows.extend(models.iter().map(|row| {
            let msgs = num(&row["messages"]);
            let cost = num(&row["cost"]);
            format!(
                "{} {} sessions · {msgs} msgs · {} · {}/msg · {} avg · {} tool errors/session",
                cell(text(&row["name"]), name),
                num(&row["sessions"]),
                money(cost),
                money(if msgs == 0.0 { 0.0 } else { cost / msgs }),
                minutes(num(&row["avgSessionMinutes"])),
                fixed(num(&row["toolErrorsPerSession"]), 1)
            )
        }));
        rows.push(String::new());
        for (key, title) in [
            ("thinkingLevels", "Thinking levels"),
            ("stopReasons", "Stop reasons"),
        ] {
            rows.push(self.heading(title));
            let chips = items(&d[key]);
            rows.push(if chips.is_empty() {
                self.muted("—")
            } else {
                chips
                    .iter()
                    .map(|r| format!("{} {}", text(&r["name"]), count(num(&r["count"]))))
                    .collect::<Vec<_>>()
                    .join(" · ")
            });
        }
        rows
    }

    fn projects(&self, d: &Value, width: usize) -> Vec<String> {
        let sort = SORTS[self.state.sort];
        let projects = items(&d["projects"]);
        let mut sorted = projects.iter().collect::<Vec<_>>();
        sorted.sort_by(|a, b| num(&b[sort]).total_cmp(&num(&a[sort])));
        let mut rows = vec![
            self.muted(&format!("Sorted by {sort} (s to change)")),
            String::new(),
        ];
        if sorted.is_empty() {
            rows.push(self.muted("No projects in this range."));
            return rows;
        }
        let name = name_width(projects, "name", 28);
        let max = maximum(projects, sort);
        rows.extend(sorted.into_iter().map(|row| {
            let n = num(&row[sort]);
            let formatted = if sort == "cost" { money(n) } else { count(n) };
            format!(
                "{} {} {formatted:>8} · {} sessions · {} · {}",
                cell(text(&row["name"]), name),
                self.theme
                    .fg(Accent, &bar(n, max, width.saturating_sub(name + 40).max(4))),
                num(&row["sessions"]),
                money(num(&row["cost"])),
                minutes(num(&row["durationMinutes"]))
            )
        }));
        rows
    }

    fn sessions(&self, d: &Value, width: usize) -> Vec<String> {
        let p = &d["sessions"];
        let project_width = width.saturating_sub(66).clamp(10, 28);
        let q = text(&p["query"]);
        let search = if q.is_empty() {
            String::new()
        } else {
            format!("Search “{}” · ", clean(q))
        };
        let mut rows = vec![
            self.muted(&format!(
                "{search}{} matching · page {} of {}",
                count(num(&p["matched"])),
                num(&p["page"]) + 1.0,
                num(&p["pageCount"])
            )),
            String::new(),
            self.heading(&format!(
                "{:<17} {:<project_width$} {:>5} {:>8} {:>7} {:>9}  Models",
                "Start", "Project", "Msgs", "Tokens", "Time", "Cost"
            )),
        ];
        let sessions = items(&p["rows"]);
        if sessions.is_empty() {
            rows.push(self.muted("No sessions match this search."));
        }
        rows.extend(sessions.iter().map(|r| {
            format!(
                "{:<17} {} {:>5} {:>8} {:>7} {:>9}  {}",
                OffsetDateTime::parse(text(&r["start"]), &Rfc3339)
                    .ok()
                    .map_or_else(String::new, |d| (self.format_start)(d)),
                cell(text(&r["project"]), project_width),
                num(&r["messages"]),
                count(num(&r["tokens"])),
                minutes(num(&r["durationMinutes"])),
                money(num(&r["cost"])),
                items(&r["models"])
                    .iter()
                    .map(text)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }));
        rows
    }

    fn rage(&self, d: &Value, width: usize) -> Vec<String> {
        let r = &d["rage"];
        let total = num(&r["total"]);
        if total == 0.0 {
            return vec![self.muted("No profanity detected in this range.")];
        }
        let hourly = series(&r["byHour"]);
        let (hour, peak) =
            hourly.iter().enumerate().fold(
                (0, 0.0),
                |best, (i, n)| if *n > best.1 { (i, *n) } else { best },
            );
        let user = num(&d["totals"]["userMessages"]);
        let messages = num(&r["messagesWithSwears"]);
        let model = items(&r["byModel"])
            .first()
            .and_then(|row| row["name"].as_str())
            .unwrap_or("—");
        let name = [
            name_width(items(&r["byModel"]), "name", 24),
            name_width(items(&r["byProject"]), "name", 24),
            name_width(items(&r["topWords"]), "word", 24),
        ]
        .into_iter()
        .fold(8, usize::max);
        let mut rows = vec![
            format!(
                "Swears {} · messages with swears {} · {} of user messages",
                count(total),
                count(messages),
                percent(if user == 0.0 { 0.0 } else { messages / user })
            ),
            format!(
                "Peak hour {hour:02}:00 ({}) · filthiest model {model}",
                count(peak)
            ),
            String::new(),
            self.heading("By hour"),
            self.theme.fg(Accent, &sparkline(&hourly, 24)),
            self.muted(&hour_labels(24)),
        ];
        for (key, label, title) in [
            ("byModel", "name", "By model"),
            ("topWords", "word", "Top words"),
            ("byProject", "name", "By project"),
        ] {
            rows.extend([String::new(), self.heading(title)]);
            rows.extend(self.rank(items(&r[key]), label, width, name));
        }
        rows
    }
}

impl Component for InsightsPanel {
    fn invalidate(&mut self) {
        self.markdown.invalidate();
        self.cache.clear();
    }
    fn handles_input(&self) -> bool {
        true
    }
    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let (header, body) = if let Some(d) = &self.dashboard {
            let key = (self.state.tab, width, self.state.metric, self.state.sort);
            let body = if let Some(body) = self.cache.get(&key) {
                body.clone()
            } else {
                let body = self.body(d, width);
                self.cache.insert(key, body.clone());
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
        let footer = self.theme.fg(Dim, &self.hints());
        let visible = self
            .host
            .terminal_rows()
            .saturating_sub(header.len() + 2)
            .max(1);
        self.maximum = body.len().saturating_sub(visible);
        self.move_by(0);
        let start = self.state.scroll[self.state.tab as usize];
        lines(
            header
                .iter()
                .map(String::as_str)
                .chain(body.iter().skip(start).take(visible).map(AsRef::as_ref))
                .chain(std::iter::once(footer.as_str()))
                .map(|line| truncate_to_width(line, width, "...", false)),
        )
    }
    fn handle_input(&mut self, data: &str) {
        if self.closed {
            return;
        }
        if key(data, "escape") || data == "q" {
            if self.has("close") {
                self.submit("close", json!({}));
            } else {
                self.closed = true;
                (self.done)(InsightsOutcome::Dismiss);
            }
            return;
        }
        let page = self.host.terminal_rows().saturating_sub(8).max(1) as isize;
        if key(data, "up") {
            self.move_by(-1);
        } else if key(data, "down") {
            self.move_by(1);
        } else if key(data, "pageUp") {
            self.move_by(-page);
        } else if key(data, "pageDown") {
            self.move_by(page);
        } else if key(data, "home") {
            self.state.scroll[self.state.tab as usize] = 0;
        } else if key(data, "end") {
            self.state.scroll[self.state.tab as usize] = self.maximum;
        } else if key(data, "tab") {
            self.state.tab = TABS[(self.state.tab as usize + 1) % TABS.len()];
        } else if let Some(tab) = data.strip_prefix(|c: char| ('1'..='5').contains(&c))
            && tab.is_empty()
        {
            self.state.tab = TABS[(data.as_bytes()[0] - b'1') as usize];
        } else if let Some(d) = &self.dashboard {
            match data {
                "m" if self.state.tab == InsightsTab::Overview => {
                    self.state.metric = (self.state.metric + 1) % METRICS.len()
                }
                "s" if self.state.tab == InsightsTab::Projects => {
                    self.state.sort = (self.state.sort + 1) % SORTS.len()
                }
                "r" => {
                    let field = items(&self.source["actions"])
                        .iter()
                        .find(|r| r["id"] == "range")
                        .and_then(|r| {
                            items(&r["input"]["fields"])
                                .iter()
                                .find(|f| f["id"] == "range" && f["kind"] == "enum")
                        });
                    if let Some(field) = field {
                        let opts = items(&field["options"]);
                        if !opts.is_empty() {
                            let i = opts
                                .iter()
                                .position(|o| o["id"] == d["range"]["id"])
                                .map_or(0, |i| (i + 1) % opts.len());
                            self.submit("range", json!({"range": opts[i]["id"]}));
                        }
                    }
                }
                "/" if self.has("sessions-search") => {
                    self.closed = true;
                    (self.done)(InsightsOutcome::Search);
                }
                "o" => self.submit("open-browser", json!({})),
                _ if self.state.tab == InsightsTab::Sessions && key(data, "left") => {
                    self.submit("sessions-previous", json!({}))
                }
                _ if self.state.tab == InsightsTab::Sessions && key(data, "right") => {
                    self.submit("sessions-next", json!({}))
                }
                _ => {}
            }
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

fn markdown_theme(theme: &Rc<Theme>) -> MarkdownTheme {
    let t = theme.clone();
    let mut base = client_markdown_theme(move || t.clone());
    let fg = |role: ThemeColor| {
        let t = theme.clone();
        Rc::new(move |s: &str| t.fg(role, s))
    };
    base.heading = fg(Accent);
    base.link = fg(Accent);
    base.link_url = fg(Dim);
    base.code = fg(Success);
    base.code_block = fg(Text);
    base.code_block_border = fg(Border);
    base.quote = fg(Muted);
    base.quote_border = fg(Border);
    base.hr = fg(Border);
    base.list_bullet = fg(Accent);
    base
}
fn name_width(rows: &[Value], key: &str, limit: usize) -> usize {
    rows.iter()
        .map(|row| text(&row[key]).encode_utf16().count())
        .fold(8, usize::max)
        .min(limit)
}
fn maximum(rows: &[Value], key: &str) -> f64 {
    rows.iter().map(|row| num(&row[key])).fold(0.0, f64::max)
}
fn series(value: &Value) -> Vec<f64> {
    items(value).iter().map(num).collect()
}
fn start_label_utc(d: OffsetDateTime) -> String {
    let d = d.to_offset(time::UtcOffset::UTC);
    format!(
        "{}-{:02}-{:02} {:02}:{:02}",
        d.year(),
        u8::from(d.month()),
        d.day(),
        d.hour(),
        d.minute()
    )
}
