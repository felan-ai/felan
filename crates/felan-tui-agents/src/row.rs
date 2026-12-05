use std::{borrow::Cow, rc::Rc};

use felan_protocol::{Execution, ExecutionState};
use felan_tui_core::utils::{strip_terminal_sequences, truncate_to_width, visible_width};
use felan_tui_view::theme::{Theme, ThemeColor};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(crate) struct AgentRow {
    pub execution: Rc<Execution>,
    pub activity: Option<Rc<str>>,
    label: Option<String>,
    model: String,
    cost: String,
    start: Option<i64>,
    end: Option<i64>,
    cache: Option<(RowKey, Rc<str>)>,
}

struct RowKey {
    width: usize,
    selected: bool,
    duration: Option<Duration>,
    theme: Rc<Theme>,
}

impl AgentRow {
    pub fn new(execution: Rc<Execution>) -> Self {
        let parse = |text: &str| {
            OffsetDateTime::parse(text, &Rfc3339).ok().and_then(|date| {
                i64::try_from(date.unix_timestamp_nanos().div_euclid(1_000_000)).ok()
            })
        };
        let start = execution
            .started_at
            .as_deref()
            .or(execution.created_at.as_deref());
        let end = execution
            .completed_at
            .as_deref()
            .filter(|value| !value.is_empty());
        let parsed_end = end.and_then(parse);
        let start = start
            .and_then(parse)
            .filter(|_| end.is_none() || parsed_end.is_some());
        let model = execution.model.as_ref().map_or_else(String::new, |model| {
            activity_line(&format!("{}/{}", model.provider, model.id)).into_owned()
        });
        let cost = execution
            .usage
            .as_ref()
            .map(|usage| usage.cost)
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
            .map_or_else(String::new, |cost| format!("${}", fixed(cost, 3)));
        let label = execution.label.as_deref().map(|label| {
            let stripped = strip_terminal_sequences(label);
            stripped
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        });
        Self {
            execution,
            activity: None,
            label,
            model,
            cost,
            start,
            end: parsed_end,
            cache: None,
        }
    }

    pub fn id(&self) -> &str {
        &self.execution.id
    }

    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or("undefined")
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.execution.state,
            ExecutionState::Running | ExecutionState::Queued
        )
    }

    pub fn activity(&self) -> Cow<'_, str> {
        if self.execution.state == ExecutionState::Running {
            self.activity
                .as_deref()
                .map_or(Cow::Borrowed("starting…"), activity_line)
        } else {
            Cow::Borrowed(self.execution.state.as_str())
        }
    }

    pub fn set_activity(&mut self, activity: Option<Rc<str>>) -> bool {
        if self.activity == activity {
            return false;
        }
        let changed = self.execution.state == ExecutionState::Running
            && self.activity()
                != activity
                    .as_deref()
                    .map_or(Cow::Borrowed("starting…"), activity_line);
        self.activity = activity;
        if changed {
            self.cache = None;
        }
        changed
    }

    pub fn header(&self, width: usize, theme: &Theme, now: i64) -> String {
        let duration = self
            .duration(now)
            .map_or_else(String::new, Duration::format);
        let activity = self.activity();
        let activity = truncate_to_width(&activity, width.saturating_add(1), "", false);
        let metadata = [self.model.as_str(), &activity, &self.cost, &duration]
            .into_iter()
            .filter(|field| !field.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        theme.bold(&format!("Viewing {}", self.label()))
            + &theme.fg(ThemeColor::Dim, &format!(" · {metadata} · Esc returns"))
    }

    pub fn render(&mut self, width: usize, selected: bool, theme: &Rc<Theme>, now: i64) -> Rc<str> {
        if width == 0 {
            return Rc::from("");
        }
        let duration = self.duration(now);
        if let Some((key, line)) = &self.cache
            && key.width == width
            && key.selected == selected
            && key.duration == duration
            && Rc::ptr_eq(&key.theme, theme)
        {
            return line.clone();
        }
        let cursor = if selected {
            theme.fg(ThemeColor::Accent, "›")
        } else {
            " ".into()
        };
        let (color, icon) = match self.execution.state {
            ExecutionState::Running => (ThemeColor::Accent, "●"),
            ExecutionState::Queued => (ThemeColor::Muted, "◦"),
            ExecutionState::Completed => (ThemeColor::Success, "✓"),
            ExecutionState::Failed => (ThemeColor::Error, "✗"),
            ExecutionState::Cancelled => (ThemeColor::Dim, "■"),
        };
        let name = self.label.as_deref().unwrap_or("session");
        let name = if selected {
            Cow::Owned(theme.bold(name))
        } else {
            Cow::Borrowed(name)
        };
        let mut head = format!("{cursor} {} {name}", theme.fg(color, icon));
        if !self.model.is_empty() {
            head.push_str(&theme.fg(ThemeColor::Dim, &format!(" · {}", self.model)));
        }
        let head = truncate_to_width(&head, width, "…", false);
        let duration_text = duration.map_or_else(String::new, Duration::format);
        let metrics = match (self.cost.is_empty(), duration_text.is_empty()) {
            (true, _) => Cow::Borrowed(&*duration_text),
            (false, true) => Cow::Borrowed(&*self.cost),
            (false, false) => Cow::Owned(format!("{} · {duration_text}", self.cost)),
        };
        let metrics_width = visible_width(&metrics);
        let summary_width = width.saturating_sub(
            visible_width(&head)
                + 2
                + if metrics_width > 0 {
                    metrics_width + 2
                } else {
                    0
                },
        );
        let mut left = if summary_width > 0 {
            let summary = if self.execution.state == ExecutionState::Running {
                self.activity()
            } else {
                activity_line(self.execution.description.as_deref().unwrap_or_default())
            };
            format!(
                "{head}  {}",
                theme.fg(
                    ThemeColor::Dim,
                    &truncate_to_width(&summary, summary_width, "…", false)
                )
            )
        } else {
            head
        };
        left = truncate_to_width(&left, width, "", false);
        let available = width - visible_width(&left);
        if metrics_width > 0 && available > metrics_width {
            left.push_str(&" ".repeat((available - metrics_width).max(2)));
            left.push_str(&theme.fg(ThemeColor::Dim, &metrics));
        }
        let line: Rc<str> = truncate_to_width(&left, width, "", true).into();
        self.cache = Some((
            RowKey {
                width,
                selected,
                duration,
                theme: theme.clone(),
            },
            line.clone(),
        ));
        line
    }

    fn duration(&self, now: i64) -> Option<Duration> {
        let millis = self.end.unwrap_or(now).saturating_sub(self.start?).max(0) as u64;
        Some(if millis < 60_000 {
            Duration::Tenths(rounded_fixed(millis as f64 / 1000.0, 1) as u64)
        } else {
            Duration::Seconds(millis / 1000)
        })
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Duration {
    Tenths(u64),
    Seconds(u64),
}

impl Duration {
    fn format(self) -> String {
        match self {
            Self::Tenths(n) => format!("{}.{:01}s", n / 10, n % 10),
            Self::Seconds(n) => format!("{}m {}s", n / 60, n % 60),
        }
    }
}

fn fixed(number: f64, decimals: u32) -> String {
    if number >= 1e21 {
        return felan_json::number_to_string(number);
    }
    let scaled = rounded_fixed(number, decimals);
    let power = 10_u128.pow(decimals);
    format!(
        "{}.{:0width$}",
        scaled / power,
        scaled % power,
        width = decimals as usize
    )
}

fn rounded_fixed(number: f64, decimals: u32) -> u128 {
    let bits = number.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    if exponent == 0 {
        return 0;
    }
    // JavaScript rounds the exact binary value and rounds ties up. Multiplication in f64 can create a false tie.
    let significand = u128::from((bits & ((1 << 52) - 1)) | (1 << 52));
    let scaled = significand * 10_u128.pow(decimals);
    let shift = 1075 - exponent;
    if shift >= 128 {
        0
    } else if shift > 0 {
        (scaled + (1 << (shift - 1))) >> shift
    } else {
        scaled << -shift
    }
}

pub(crate) fn js_trim(text: &str) -> &str {
    text.trim_matches(|c| {
        matches!(c,
            '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' |
            '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
        )
    })
}

pub(crate) fn activity_line(text: &str) -> Cow<'_, str> {
    fn first(text: &str) -> &str {
        text.split('\n')
            .map(js_trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default()
    }
    fn sanitize(line: &str) -> Cow<'_, str> {
        if !line.chars().any(char::is_control) {
            return Cow::Borrowed(line);
        }
        let clean: String = line
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let trimmed = js_trim(&clean);
        if trimmed.len() == clean.len() {
            Cow::Owned(clean)
        } else {
            Cow::Owned(trimmed.to_owned())
        }
    }
    match strip_terminal_sequences(text) {
        Cow::Borrowed(text) => sanitize(first(text)),
        Cow::Owned(text) => Cow::Owned(sanitize(first(&text)).into_owned()),
    }
}

pub(crate) fn transcript_text(text: &str) -> Cow<'_, str> {
    let text = strip_terminal_sequences(text);
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        Cow::Owned(
            text.chars()
                .filter(|&c| !c.is_control() || matches!(c, '\n' | '\t'))
                .collect(),
        )
    } else {
        text
    }
}
