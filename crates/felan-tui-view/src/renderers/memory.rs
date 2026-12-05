use felan_tui_core::terminal_image::TerminalImagesHandle;

use felan_client::ui::ui_text;
use serde_json::{Value, json};

use crate::markdown_view::MarkdownView;
use crate::transcript::{items, string};

use super::panel_actions::element_action;

pub struct MemoryTranscript<'a> {
    pub cwd: &'a str,
    pub page: i64,
    pub pages: i64,
    pub details: &'a [Value],
    pub messages: &'a [Value],
}

pub fn memory_transcript(data: &Value) -> Option<MemoryTranscript<'_>> {
    let data = &data["transcript"];
    let cwd = data["cwd"].as_str()?;
    let safe_integer = |field: &str| {
        data[field]
            .as_f64()
            .filter(|n| n.trunc() == *n && n.abs() <= 9_007_199_254_740_991.)
            .map(|n| n as i64)
    };
    let details = data["details"].as_array()?;
    let messages = data["messages"].as_array()?;
    if !details.iter().all(Value::is_string)
        || !messages
            .iter()
            .all(|message| message.is_object() && message["role"].is_string())
    {
        return None;
    }
    Some(MemoryTranscript {
        cwd,
        page: safe_integer("page")?,
        pages: safe_integer("pages")?,
        details,
        messages,
    })
}

pub fn memory_row(element: &Value, index: usize, selected: usize) -> Option<String> {
    let item = element["items"].as_array()?.get(index)?;
    let columns = items(&element["fields"])
        .map(|field| {
            let value = &item["values"][string(&field["id"])];
            let value = if value.is_null() {
                String::new()
            } else if let Some(value) = value.as_str() {
                value.into()
            } else {
                felan_json::to_string(value)
            };
            format!("{}: {}", ui_text(string(&field["label"])), ui_text(&value))
        })
        .collect::<Vec<_>>()
        .join(" · ");
    Some(format!(
        "{} {columns}",
        if index == selected { '›' } else { ' ' }
    ))
}

pub fn memory_action(
    element: &Value,
    id: &str,
    item_id: Option<&str>,
    query: Option<&str>,
) -> Option<Value> {
    element_action(
        element,
        id,
        item_id,
        query.map_or_else(|| json!({}), |query| json!({"query": query})),
    )
}

pub struct MemoryHistory {
    element: std::rc::Rc<Value>,
    theme: std::rc::Rc<crate::theme::Theme>,
    body: Option<MarkdownView>,
    transcript: Option<crate::subagents::agent_transcript::AgentTranscript>,
    visible_rows: std::rc::Rc<dyn Fn() -> usize>,
    selected: usize,
    offset: usize,
}

impl MemoryHistory {
    pub fn new(
        element: std::rc::Rc<Value>,
        theme: std::rc::Rc<crate::theme::Theme>,
        visible_rows: std::rc::Rc<dyn Fn() -> usize>,
        selected_id: Option<&str>,
        offset: usize,
    ) -> Result<Self, &'static str> {
        use crate::theme::ThemeColor::*;
        use felan_tui_markdown::{Markdown, MarkdownTheme, Style};
        use std::rc::Rc;
        if !matches!(element["kind"].as_str(), Some("view" | "document")) {
            return Err("Expected a memory history view or document.");
        }
        let selected = items(&element["items"])
            .position(|item| item["id"].as_str() == selected_id)
            .unwrap_or_default();
        let body = (element["kind"] == "document").then(|| {
            let color = |token| -> Style {
                let theme = theme.clone();
                Rc::new(move |text| theme.fg(token, text))
            };
            let plain = color(Text);
            let bold = {
                let theme = theme.clone();
                Rc::new(move |text: &str| theme.bold(text))
            };
            let markdown = MarkdownTheme {
                heading: color(Accent),
                link: plain.clone(),
                link_url: plain.clone(),
                code: plain.clone(),
                code_block: plain.clone(),
                code_block_border: color(Border),
                quote: plain.clone(),
                quote_border: plain.clone(),
                hr: plain.clone(),
                list_bullet: plain.clone(),
                bold,
                italic: plain.clone(),
                strikethrough: plain.clone(),
                underline: plain,
                ..Default::default()
            };
            MarkdownView::new(Markdown::new(
                ui_text(&felan_client::ui::decode_ui_markdown(
                    string(&element["markdown"]),
                    false,
                )),
                1,
                0,
                Rc::new(markdown),
                None,
                Default::default(),
            ))
        });
        Ok(Self {
            element,
            theme,
            body,
            transcript: None,
            visible_rows,
            selected,
            offset,
        })
    }

    pub fn with_terminal_images(mut self, images: TerminalImagesHandle) -> Self {
        if let Some(body) = &mut self.body {
            body.set_terminal_images(Some(images));
        }
        self
    }

    pub fn set_transcript(
        &mut self,
        value: crate::subagents::agent_transcript::AgentTranscript,
    ) -> bool {
        if self.element["kind"] != "document"
            || memory_transcript(&self.element["hint"]["data"]).is_none()
        {
            return false;
        }
        self.transcript = Some(value);
        true
    }

    pub fn selection(&self) -> Option<&str> {
        self.element["items"].as_array()?.get(self.selected)?["id"].as_str()
    }
    pub fn handle_transcript_input(&mut self, data: &str) -> bool {
        self.transcript
            .as_mut()
            .is_some_and(|transcript| transcript.handle_shortcut(data))
    }
    pub fn offset(&self) -> usize {
        self.offset
    }
    pub fn action(&self, id: &str, query: Option<&str>) -> Option<Value> {
        memory_action(&self.element, id, self.selection(), query)
    }

    pub fn navigate(&mut self, movement: MemoryMovement) {
        let page = (self.visible_rows)().saturating_sub(6).max(1);
        let (position, maximum) = if self.element["kind"] == "view" {
            (
                &mut self.selected,
                items(&self.element["items"]).count().saturating_sub(1),
            )
        } else {
            (&mut self.offset, usize::MAX)
        };
        *position = match movement {
            MemoryMovement::Up => position.saturating_sub(1),
            MemoryMovement::Down => position.saturating_add(1),
            MemoryMovement::PageUp => position.saturating_sub(page),
            MemoryMovement::PageDown => position.saturating_add(page),
            MemoryMovement::Home => 0,
            MemoryMovement::End => maximum,
        }
        .min(maximum);
    }

    fn hints(&self, in_view: bool, has_rows: bool) -> String {
        let available = |id| items(&self.element["actions"]).any(|action| action["id"] == id);
        let mut hints = Vec::new();
        if has_rows {
            hints.push(
                if in_view {
                    "↑↓ navigate"
                } else {
                    "↑↓ scroll"
                }
                .to_owned(),
            );
        }
        if let Some(transcript) = &self.transcript {
            let (tools, thinking) = transcript.toggle_hints();
            hints.extend([tools, thinking]);
        }
        for (show, hint) in [
            (in_view && has_rows && available("inspect"), "Enter inspect"),
            (available("previous"), "← previous"),
            (available("next"), "→ next"),
            (
                in_view && self.element.get("query").is_some(),
                "Ctrl+F search",
            ),
            (available("refresh"), "Ctrl+R refresh"),
            (available("back"), "Backspace back"),
            (available("close"), "q close"),
        ] {
            if show {
                hints.push(hint.into());
            }
        }
        hints.push("Esc close".into());
        hints.join(" · ")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemoryMovement {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

impl felan_tui_core::Component for MemoryHistory {
    fn render(&mut self, width: usize) -> felan_tui_core::Lines {
        use crate::theme::ThemeColor;
        use felan_tui_core::{
            lines,
            utils::{truncate_to_width, wrap_text_with_ansi},
        };
        use std::rc::Rc;
        let height = (self.visible_rows)().saturating_sub(6).max(1);
        let view = self.element["kind"] == "view";
        let count = items(&self.element["items"]).count();
        let own_transcript = self.transcript.is_some();
        let body = if let Some(transcript) = &mut self.transcript {
            let run = memory_transcript(&self.element["hint"]["data"])
                .expect("validated memory transcript");
            let page = format!("Page {} of {}", run.page, run.pages);
            let details = std::iter::once(page.as_str())
                .chain(run.details.iter().map(string))
                .flat_map(|line| {
                    wrap_text_with_ansi(&self.theme.fg(ThemeColor::Dim, &ui_text(line)), width)
                });
            lines(
                details
                    .map(Rc::from)
                    .chain([Rc::from("")])
                    .chain(transcript.render(width).iter().cloned()),
            )
        } else if let Some(body) = &mut self.body {
            body.render(width)
        } else if count > 0 {
            lines((0..count).filter_map(|index| memory_row(&self.element, index, self.selected)))
        } else {
            let message = if self.element["query"]["values"]["query"]
                .as_str()
                .is_some_and(|query| !query.is_empty())
            {
                "No matching memory runs."
            } else {
                "No retained memory runs."
            };
            lines([self.theme.fg(ThemeColor::Dim, message)])
        };
        if view {
            if self.selected < self.offset {
                self.offset = self.selected;
            }
            if self.selected >= self.offset.saturating_add(height) {
                self.offset = self.selected - height + 1;
            }
        }
        self.offset = self.offset.min(body.len().saturating_sub(height));
        let title = self
            .theme
            .fg(ThemeColor::Accent, &ui_text(string(&self.element["title"])));
        let fallback = (!own_transcript).then(|| ui_text(string(&self.element["fallback"])));
        let cut = |line: &str| truncate_to_width(line, width, "...", false);
        lines(
            std::iter::once(title)
                .chain(fallback)
                .chain(
                    body.iter()
                        .skip(self.offset)
                        .take(height)
                        .map(|row| cut(row)),
                )
                .chain([cut(&self.hints(view, !view || count > 0))]),
        )
    }
    fn invalidate(&mut self) {
        if let Some(body) = &mut self.body {
            body.invalidate();
        }
        if let Some(transcript) = &mut self.transcript {
            transcript.invalidate();
        }
    }
}
