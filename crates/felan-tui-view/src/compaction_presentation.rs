use std::{fmt, rc::Rc};

use felan_tui_core::{
    Component, Container, Lines, MouseButton, MouseEvent, MouseEventType, MouseResponse,
    MouseResult, component_handle, terminal_image::TerminalImagesHandle,
};
use felan_tui_markdown::{Markdown, MarkdownTheme};
use felan_tui_widgets::{Box, Spacer, Text};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    markdown_view::MarkdownView,
    theme::{Theme, ThemeBg, ThemeColor},
    tool_activity::timestamp,
};

pub const COMPACTION_MESSAGE_TYPE: &str = "felan.compaction.v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum CompactionMethod {
    Classifier,
    Summary,
    Native,
}

impl fmt::Display for CompactionMethod {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Classifier => "Classifier",
            Self::Summary => "Summary",
            Self::Native => "Native",
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionPresentation {
    pub tokens_before: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<CompactionMethod>,
}

pub fn parse_compaction_presentation(
    value: &Value,
) -> Result<CompactionPresentation, &'static str> {
    const ERROR: &str = "Invalid compaction presentation.";
    if value.as_object().is_none_or(|object| {
        object
            .keys()
            .any(|key| !matches!(key.as_str(), "tokensBefore" | "method"))
    }) {
        return Err(ERROR);
    }
    let tokens_before = value["tokensBefore"]
        .as_f64()
        .filter(|n| n.trunc() == *n && (0. ..=9_007_199_254_740_991.).contains(n))
        .ok_or(ERROR)? as u64;
    let method = match value.get("method") {
        None => None,
        Some(value) => Some(match value.as_str() {
            Some("Classifier") => CompactionMethod::Classifier,
            Some("Summary") => CompactionMethod::Summary,
            Some("Native") => CompactionMethod::Native,
            _ => return Err(ERROR),
        }),
    };
    Ok(CompactionPresentation {
        tokens_before,
        method,
    })
}

pub fn compaction_method_for_entry(entry: &Value) -> Option<CompactionMethod> {
    let details = &entry["details"];
    if details["namespace"] == "felan.session-compaction" && details["schemaVersion"] == 1 {
        match details["method"].as_str() {
            Some("classifier") => return Some(CompactionMethod::Classifier),
            Some("summary") => return Some(CompactionMethod::Summary),
            _ => (),
        }
    }
    (entry["fromHook"] != true).then_some(CompactionMethod::Native)
}

pub fn compaction_method_for_message(
    entries: &[Value],
    message: &Value,
) -> Option<CompactionMethod> {
    let mut closest = None;
    let mut distance = f64::INFINITY;
    for entry in entries.iter().filter(|entry| {
        entry["type"] == "compaction"
            && entry["summary"] == message["summary"]
            && entry["tokensBefore"] == message["tokensBefore"]
            && entry["timestamp"].is_string()
    }) {
        let next = (timestamp(&entry["timestamp"]).unwrap_or(f64::NAN)
            - timestamp(&message["timestamp"]).unwrap_or(f64::NAN))
        .abs();
        if closest.is_some() && next >= distance {
            continue;
        }
        closest = Some(entry);
        distance = next;
    }
    closest.and_then(compaction_method_for_entry)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionLayout {
    Inline,
    Boxed,
}

pub struct TranscriptCompaction {
    message: Rc<Value>,
    method: Option<CompactionMethod>,
    layout: CompactionLayout,
    theme: Rc<dyn Fn() -> Rc<Theme>>,
    markdown: Rc<MarkdownTheme>,
    hint: Rc<dyn Fn() -> String>,
    pad: usize,
    expanded: bool,
    rendered: Option<(Rc<Theme>, std::boxed::Box<dyn Component>)>,
    images: Option<TerminalImagesHandle>,
}

impl TranscriptCompaction {
    pub fn new(
        message: Rc<Value>,
        method: Option<CompactionMethod>,
        layout: CompactionLayout,
        theme: Rc<dyn Fn() -> Rc<Theme>>,
        markdown: Rc<MarkdownTheme>,
        hint: Rc<dyn Fn() -> String>,
        padding: usize,
    ) -> Self {
        Self {
            message,
            method,
            layout,
            theme,
            markdown,
            hint,
            pad: padding,
            expanded: false,
            rendered: None,
            images: None,
        }
    }

    pub fn with_terminal_images(mut self, images: Option<TerminalImagesHandle>) -> Self {
        self.images = images;
        self
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        if expanded != self.expanded {
            self.expanded = expanded;
            self.invalidate();
        }
    }
    pub fn set_output_pad(&mut self, pad: usize) {
        if pad != self.pad {
            self.pad = pad;
            self.invalidate();
        }
    }

    fn build(&self, theme: &Rc<Theme>) -> std::boxed::Box<dyn Component> {
        let method = self
            .method
            .map_or_else(String::new, |method| format!(" · {method}"));
        let action = if self.expanded {
            "hide details"
        } else {
            "details"
        };
        let title = format!("Context compacted{method} · {} {action}", (self.hint)());
        let (color, pad) = if self.layout == CompactionLayout::Inline {
            (ThemeColor::Muted, self.pad)
        } else {
            (ThemeColor::CustomMessageLabel, 0)
        };
        let mut content = Container::default();
        content.add_child(component_handle(Text::new(
            theme.fg(color, &title),
            pad,
            0,
            None,
        )));
        if self.expanded {
            if self.layout == CompactionLayout::Inline {
                content.add_child(component_handle(Spacer::new(1)));
            }
            let count = self.message["tokensBefore"]
                .as_u64()
                .unwrap_or_default()
                .to_string();
            let mut grouped = String::new();
            for (i, c) in count.chars().enumerate() {
                if i > 0 && (count.len() - i).is_multiple_of(3) {
                    grouped.push(',');
                }
                grouped.push(c);
            }
            let summary = self.message["summary"].as_str().unwrap_or_default();
            let markdown = format!("**Compacted from {grouped} tokens**\n\n{summary}");
            content.add_child(component_handle(
                MarkdownView::new(Markdown::new(
                    markdown,
                    pad,
                    0,
                    self.markdown.clone(),
                    None,
                    Default::default(),
                ))
                .with_terminal_images(self.images.clone()),
            ));
        }
        match self.layout {
            CompactionLayout::Inline => std::boxed::Box::new(content),
            CompactionLayout::Boxed => {
                let theme = self.theme.clone();
                let mut boxed = Box::new(
                    self.pad,
                    1,
                    Some(Rc::new(move |text| {
                        theme().bg(ThemeBg::CustomMessageBg, text)
                    })),
                );
                boxed.add_child(component_handle(content));
                std::boxed::Box::new(boxed)
            }
        }
    }
}

impl Component for TranscriptCompaction {
    fn render(&mut self, width: usize) -> Lines {
        let theme = (self.theme)();
        if self
            .rendered
            .as_ref()
            .is_none_or(|(current, _)| !Rc::ptr_eq(current, &theme))
        {
            let built = self.build(&theme);
            self.rendered = Some((theme, built));
        }
        self.rendered
            .as_mut()
            .expect("built compaction component")
            .1
            .render(width)
    }
    fn invalidate(&mut self) {
        self.rendered = None;
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if event.kind != MouseEventType::Click || event.button != MouseButton::Left {
            return None;
        }
        if self.layout == CompactionLayout::Boxed
            && (event.y == 0
                || event.y as usize + 1 >= event.height
                || event.x < self.pad as isize
                || event.x as usize >= event.width.saturating_sub(self.pad))
        {
            return None;
        }
        self.set_expanded(!self.expanded);
        Some(MouseResponse::Direct(MouseResult {
            handled: true,
            ..Default::default()
        }))
    }
}
