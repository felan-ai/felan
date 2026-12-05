use std::rc::Rc;

use felan_tui_core::{Component, Lines};
use serde_json::Value;

use crate::{
    completion_text::{MAX_DETAIL_LINES, inline_text, summary_lines},
    theme::{Theme, ThemeColor},
    tool_activity::render_group_lines,
};

pub const SESSION_EXECUTION_COMPLETION_MESSAGE_TYPE: &str = "felan-execution-completion";

#[derive(Clone, Copy, Debug)]
pub struct CompletionNotice<'a> {
    pub execution_id: &'a str,
    pub label: &'a str,
    pub status: &'a str,
    pub summary: Option<&'a str>,
    pub error: Option<&'a str>,
}

impl<'a> CompletionNotice<'a> {
    fn detail(self) -> &'a str {
        self.summary.or(self.error).unwrap_or(self.status)
    }
}

fn completion_notice(value: &Value) -> Option<CompletionNotice<'_>> {
    value["deliveryId"].as_str()?;
    value["parentSessionId"].as_str()?;
    let status = value["status"].as_str()?;
    if !matches!(status, "completed" | "failed" | "timed_out" | "cancelled") {
        return None;
    }
    Some(CompletionNotice {
        execution_id: value["executionId"].as_str()?,
        label: value["label"].as_str()?,
        status,
        summary: match value.get("summary") {
            Some(summary) => Some(summary.as_str()?),
            None => None,
        },
        error: match value.get("error") {
            Some(error) => Some(error["message"].as_str()?),
            None => None,
        },
    })
}

pub fn completion_notices(details: &Value) -> Vec<CompletionNotice<'_>> {
    let notices: Vec<_> = details["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(completion_notice)
        .collect();
    if notices.is_empty() {
        completion_notice(&details["notice"]).into_iter().collect()
    } else {
        notices
    }
}

pub struct SubagentCompletionComponent {
    title: String,
    icon: (ThemeColor, &'static str),
    short_id: Option<String>,
    count: usize,
    detail_lines: Vec<String>,
    expanded: bool,
    output_pad: usize,
    theme: Rc<Theme>,
    cached: Option<(usize, Lines)>,
}

impl SubagentCompletionComponent {
    pub fn new(
        notices: &[CompletionNotice<'_>],
        fallback: &str,
        expanded: bool,
        output_pad: usize,
        theme: Rc<Theme>,
    ) -> Self {
        let (title, short_id, icon, detail_lines) = match notices {
            [] => (
                "Subagent completed".into(),
                None,
                (ThemeColor::Success, "✓"),
                summary_lines(fallback),
            ),
            [notice] => {
                let (status, icon) = match notice.status {
                    "completed" => ("completed", (ThemeColor::Success, "✓")),
                    "failed" => ("failed", (ThemeColor::Error, "✗")),
                    "timed_out" => ("timed out", (ThemeColor::Warning, "◷")),
                    _ => ("cancelled", (ThemeColor::Dim, "■")),
                };
                (
                    format!("Subagent {} {status}", inline_text(notice.label)),
                    Some(short_id(notice.execution_id)),
                    icon,
                    summary_lines(notice.detail()),
                )
            }
            many => (
                format!("{} subagents completed", many.len()),
                None,
                (ThemeColor::Success, "✓"),
                summary_lines(
                    &many
                        .iter()
                        .map(|notice| {
                            format!(
                                "{} {}: {}",
                                notice.label,
                                short_id(notice.execution_id),
                                notice.detail()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
            ),
        };
        Self {
            title,
            icon,
            short_id,
            count: notices.len(),
            detail_lines,
            expanded,
            output_pad,
            theme,
            cached: None,
        }
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        if expanded != self.expanded {
            self.expanded = expanded;
            self.invalidate();
        }
    }

    fn text(&self) -> String {
        use ThemeColor::*;
        let theme = &self.theme;
        let mut text = format!(
            "{} {}",
            theme.fg(self.icon.0, self.icon.1),
            theme.bold(&self.title)
        );
        let first = self.detail_lines.first().map(String::as_str);
        match self.count {
            0 => {
                if let Some(first) = first {
                    text.push_str(&theme.fg(Muted, &format!(" · {first}")));
                }
                text.push_str(&theme.fg(Muted, " · Alt+A details"));
            }
            1 => {
                let mut metadata = self.short_id.clone().unwrap_or_default();
                if !self.expanded
                    && let Some(first) = first
                {
                    metadata.push_str(" · ");
                    metadata.push_str(first);
                }
                text.push_str(&theme.fg(Muted, &format!(" · {metadata} · Alt+A details")));
            }
            _ => {
                text.push(' ');
                text.push_str(&theme.fg(
                    Muted,
                    &format!("· {} · Alt+A details", first.unwrap_or_default()),
                ));
            }
        }
        if self.expanded {
            for line in self.detail_lines.iter().take(MAX_DETAIL_LINES) {
                text.push('\n');
                text.push_str(&theme.fg(Dim, &format!("  {line}")));
            }
            if self.detail_lines.len() > MAX_DETAIL_LINES {
                text.push('\n');
                text.push_str(&theme.fg(
                    Dim,
                    &format!(
                        "  … {} more lines · Alt+A full details",
                        self.detail_lines.len() - MAX_DETAIL_LINES
                    ),
                ));
            }
        }
        text
    }
}

impl Component for SubagentCompletionComponent {
    fn render(&mut self, width: usize) -> Lines {
        if width == 0 {
            return Lines::default();
        }
        if let Some((cached_width, lines)) = &self.cached
            && width == *cached_width
        {
            return lines.clone();
        }
        let lines = render_group_lines(&self.text(), width, self.output_pad);
        self.cached = Some((width, lines.clone()));
        lines
    }
    fn invalidate(&mut self) {
        self.cached = None;
    }
}

fn short_id(id: &str) -> String {
    String::from_utf16_lossy(&inline_text(id).encode_utf16().take(8).collect::<Vec<_>>())
}
