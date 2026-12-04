use std::{rc::Rc, sync::LazyLock};

use felan_client::ui::decode_ui_markdown;
use felan_protocol::wire::parse_ui_presentation;
use felan_tui_core::{
    Component, Lines, lines,
    terminal_image::TerminalImagesHandle,
    utils::{truncate_to_width, wrap_text_with_ansi},
};
use felan_tui_markdown::{Markdown, MarkdownOptions};
use regex::Regex;
use serde_json::Value;

use super::panel_actions::checked_action;
use crate::{
    markdown_view::MarkdownView,
    theme::{Theme, ThemeColor, client_markdown_theme},
    transcript::{items, string},
};

pub fn fusion_source(source: &Value, picker: bool) -> Result<Value, String> {
    let element = parse_ui_presentation(source).map_err(|error| error.to_string())?;
    if element["kind"] != if picker { "view" } else { "document" } {
        return Err(if picker {
            "Fusion picker requires a view."
        } else {
            "Fusion review requires a document."
        }
        .into());
    }
    if items(&element["actions"])
        .flat_map(|action| items(&action["input"]["fields"]))
        .any(|field| field["kind"] != "string")
    {
        return Err("Fusion hint renderer requires string action inputs.".into());
    }
    Ok(element)
}

pub struct FusionView {
    element: Value,
    theme: Rc<Theme>,
    rows: Rc<dyn Fn() -> usize>,
    body: Option<MarkdownView>,
    pub selected_item: usize,
    pub selected_action: usize,
    pub scroll: usize,
    pub viewport: usize,
    pub maximum_scroll: usize,
    pub error: Option<String>,
}

impl FusionView {
    pub fn new(
        element: Value,
        theme: Rc<Theme>,
        rows: Rc<dyn Fn() -> usize>,
        navigation: Option<(&str, &str, usize)>,
    ) -> Self {
        let assistant_theme = theme.clone();
        let body = (element["kind"] == "document").then(|| {
            MarkdownView::new(Markdown::new(
                clean_text(&decode_ui_markdown(string(&element["markdown"]), false)),
                0,
                0,
                Rc::new(client_markdown_theme(move || assistant_theme.clone())),
                None,
                MarkdownOptions {
                    preserve_ordered_list_markers: true,
                    ..Default::default()
                },
            ))
        });
        let (selected_item, selected_action, scroll) =
            if let Some((item, action, scroll)) = navigation {
                (
                    items(&element["items"])
                        .position(|row| row["id"] == item)
                        .unwrap_or_default(),
                    items(&element["actions"])
                        .position(|row| row["id"] == action)
                        .unwrap_or_default(),
                    scroll,
                )
            } else {
                (
                    0,
                    items(&element["actions"])
                        .position(|row| row["target"] == "item")
                        .unwrap_or_default(),
                    0,
                )
            };
        Self {
            element,
            theme,
            rows,
            body,
            selected_item,
            selected_action,
            scroll,
            viewport: 12,
            maximum_scroll: 0,
            error: None,
        }
    }

    pub fn with_terminal_images(mut self, images: TerminalImagesHandle) -> Self {
        if let Some(body) = &mut self.body {
            body.set_terminal_images(Some(images));
        }
        self
    }

    pub fn element(&self) -> &Value {
        &self.element
    }
    pub fn action(&self, id: &str, values: Value) -> Result<Option<Value>, String> {
        let item = items(&self.element["items"])
            .nth(self.selected_item)
            .and_then(|item| item["id"].as_str());
        checked_action(&self.element, id, item, values)
    }

    fn header(&self, width: usize) -> Vec<String> {
        let mut header = vec![
            self.theme.fg(
                ThemeColor::Accent,
                &self
                    .theme
                    .bold(&clean_label(string(&self.element["title"]))),
            ),
        ];
        header.extend(wrap_text_with_ansi(
            &clean_label(string(&self.element["fallback"])),
            width,
        ));
        header
    }
}

impl Component for FusionView {
    fn render(&mut self, width: usize) -> Lines {
        let width = width.max(1);
        let header = self.header(width);
        let view = self.element["kind"] == "view";
        let mut footer: Vec<_> = items(&self.element["actions"])
            .enumerate()
            .map(|(index, action)| {
                format!(
                    "{} {}{}",
                    if self.selected_action == index {
                        '→'
                    } else {
                        ' '
                    },
                    clean_label(string(&action["label"])),
                    if action["target"] == "item" {
                        " (selected model)"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        if let Some(error) = &self.error {
            footer.push(self.theme.fg(ThemeColor::Warning, error));
        }
        footer.push(if view { "↑/↓ models · Tab actions · Enter select · / search · ←/→ pages · Ctrl+S save · Ctrl+L clear · Esc cancel" }
            else { "↑/↓ actions · Enter select · PgUp/PgDn / mouse wheel scroll · Esc close" }.into());
        let mut offset = 0;
        let body = if let Some(body) = &mut self.body {
            body.render(width)
        } else {
            lines(
                items(&self.element["items"])
                    .enumerate()
                    .flat_map(|(index, item)| {
                        let columns = items(&self.element["fields"])
                            .map(|field| {
                                let value = &item["values"][string(&field["id"])];
                                let value = if value.is_null() {
                                    "—".into()
                                } else if let Some(value) = value.as_str() {
                                    value.into()
                                } else {
                                    felan_json::to_string(value)
                                };
                                format!(
                                    "{}: {}",
                                    clean_label(string(&field["label"])),
                                    clean_label(&value)
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" · ");
                        let lines = wrap_text_with_ansi(
                            &format!(
                                "{} {columns}",
                                if index == self.selected_item {
                                    '→'
                                } else {
                                    ' '
                                }
                            ),
                            width,
                        );
                        if index < self.selected_item {
                            offset += lines.len();
                        }
                        lines
                    }),
            )
        };
        self.viewport = (self.rows)()
            .saturating_sub(header.len() + footer.len() + 2)
            .max(1);
        self.maximum_scroll = body.len().saturating_sub(self.viewport);
        if view && (offset < self.scroll || offset >= self.scroll + self.viewport) {
            self.scroll = offset;
        }
        self.scroll = self.scroll.min(self.maximum_scroll);
        let cut = |line: &str| truncate_to_width(line, width, "...", false);
        lines(
            header
                .iter()
                .map(|line| cut(line))
                .chain([String::new()])
                .chain(
                    body.iter()
                        .skip(self.scroll)
                        .take(self.viewport)
                        .map(|line| cut(line)),
                )
                .chain([String::new()])
                .chain(footer.iter().map(|line| cut(line))),
        )
    }
    fn invalidate(&mut self) {
        if let Some(body) = &mut self.body {
            body.invalidate();
        }
    }
}

fn clean_text(value: &str) -> String {
    static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b(?:\][^\x07]*(?:\x07|\x1b\\)|\[[0-?]*[ -/]*[@-~]|[@-_])")
            .expect("valid Fusion escape pattern")
    });
    ESCAPES
        .replace_all(value, "")
        .chars()
        .map(|c| {
            if c.is_control() && !matches!(c, '\t' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        })
        .collect()
}
fn clean_label(value: &str) -> String {
    clean_text(value).replace(['\t', '\n', '\r'], " ")
}
