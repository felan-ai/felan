use std::rc::Rc;

use felan_client::ui::ui_text;
use felan_tui_core::{Component, Lines, lines};
use felan_tui_input::SharedKeybindings;
use felan_tui_widgets::Text;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    text::whitespace,
    theme::{Theme, ThemeColor},
};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellExecutionMessage {
    pub command: String,
    pub output: String,
    pub exclude_from_context: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    pub cancelled: bool,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_output_path: Option<String>,
}

pub fn shell_execution_message(element: &Value) -> Option<ShellExecutionMessage> {
    if element["kind"] != "document"
        || element["hint"]["id"] != "shell.execution"
        || element["hint"]["version"] != "1.0.0"
    {
        return None;
    }
    let length = element["data"]["commandLength"]
        .as_f64()
        .filter(|n| n.trunc() == *n && (0. ..=9_007_199_254_740_991.).contains(n))?
        as usize;
    let exclude_from_context = element["data"]["excludeFromContext"].as_bool()?;
    let markdown = element["markdown"].as_str()?;
    let fence = &markdown[..markdown.bytes().take_while(|&b| b == b'`').count()];
    if fence.len() < 3 {
        return None;
    }
    let content = markdown
        .strip_prefix(fence)?
        .strip_prefix("\n$ ")?
        .strip_suffix(fence)?
        .strip_suffix('\n')?;
    let mut utf16 = 0;
    for (offset, ch) in content.char_indices() {
        if utf16 >= length {
            if utf16 != length || ch != '\n' {
                return None;
            }
            return Some(ShellExecutionMessage {
                command: content[..offset].into(),
                output: content[offset + 1..].into(),
                exclude_from_context,
                exit_code: None,
                cancelled: false,
                truncated: false,
                full_output_path: None,
            });
        }
        utf16 += ch.len_utf16();
    }
    None
}

pub struct ShellExecution {
    message: ShellExecutionMessage,
    running: bool,
    padding: usize,
    expanded: bool,
    theme: Rc<dyn Fn() -> Rc<Theme>>,
    keys: SharedKeybindings,
    cached: Option<(usize, Rc<Theme>, Lines)>,
}

impl ShellExecution {
    pub fn new(
        message: ShellExecutionMessage,
        running: bool,
        padding: usize,
        theme: Rc<dyn Fn() -> Rc<Theme>>,
        keys: SharedKeybindings,
    ) -> Self {
        Self {
            message,
            running,
            padding,
            expanded: false,
            theme,
            keys,
            cached: None,
        }
    }

    pub fn set_expanded(&mut self, value: bool) {
        if self.expanded != value {
            self.expanded = value;
            self.invalidate();
        }
    }
}

impl Component for ShellExecution {
    fn render(&mut self, width: usize) -> Lines {
        if width == 0 {
            return Lines::default();
        }
        let theme = (self.theme)();
        if let Some((cached_width, cached_theme, lines)) = &self.cached
            && width == *cached_width
            && Rc::ptr_eq(&theme, cached_theme)
        {
            return lines.clone();
        }
        let message = &self.message;
        let color = if message.exclude_from_context {
            ThemeColor::Dim
        } else {
            ThemeColor::BashMode
        };
        let title = theme.fg(
            color,
            &theme.bold(&format!("$ {}", ui_text(&message.command))),
        );
        let command = Text::new(title, self.padding, 0, None).render(width);
        let output = ui_text(&message.output);
        let output = output.trim_end_matches(whitespace);
        let body = if output.is_empty() {
            Lines::default()
        } else {
            Text::new(theme.fg(ThemeColor::Muted, output), self.padding, 0, None).render(width)
        };
        let hidden = if self.expanded {
            0
        } else {
            body.len().saturating_sub(20)
        };
        let keys = self.keys.read().unwrap_or_else(|error| error.into_inner());
        let binding = |action| {
            let key = keys.get_keys(action).join("/");
            if key.is_empty() {
                "unbound".into()
            } else {
                key
            }
        };
        let mut status = Vec::new();
        let mut item = |color, value: &str| status.push(theme.fg(color, value));
        if self.running {
            item(
                ThemeColor::Muted,
                &format!("Running... ({} to cancel)", binding("app.interrupt")),
            );
        }
        if hidden > 0 {
            item(
                ThemeColor::Muted,
                &format!(
                    "... {hidden} more lines ({} to expand)",
                    binding("app.tools.expand")
                ),
            );
        }
        if message.cancelled {
            item(ThemeColor::Warning, "(cancelled)");
        } else if let Some(exit) = message.exit_code.filter(|code| *code != 0) {
            item(ThemeColor::Error, &format!("(exit {exit})"));
        }
        if message.truncated {
            let path = message
                .full_output_path
                .as_ref()
                .filter(|path| !path.is_empty())
                .map_or_else(String::new, |path| {
                    format!(" Full output: {}", ui_text(path))
                });
            item(ThemeColor::Warning, &format!("Output truncated.{path}"));
        }
        drop(keys);
        let status = if status.is_empty() {
            Lines::default()
        } else {
            Text::new(format!("\n{}", status.join("\n")), self.padding, 0, None).render(width)
        };
        let border: Rc<str> = theme.fg(color, &"─".repeat(width)).into();
        let rendered = lines(
            [Rc::from(""), border.clone()]
                .into_iter()
                .chain(command.iter().cloned())
                .chain((!body.is_empty()).then(|| Rc::from("")))
                .chain(body.iter().skip(hidden).cloned())
                .chain(status.iter().cloned())
                .chain([border]),
        );
        self.cached = Some((width, theme, rendered.clone()));
        rendered
    }

    fn invalidate(&mut self) {
        self.cached = None;
    }
}
