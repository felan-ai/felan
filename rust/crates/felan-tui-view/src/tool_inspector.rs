use std::rc::Rc;

use felan_client::{message_display::projected_streaming_message, ui::ui_text};
use felan_tui_core::{Component, Lines, lines};
use felan_tui_input::matches_key;
use felan_tui_widgets::Text;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::theme::{Theme, ThemeColor};

#[derive(Debug, Deserialize, Serialize)]
pub struct InspectedTool {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    pub result: String,
    pub state: String,
}

pub fn inspect_tools(history: &[Value], snapshot: Option<&Value>) -> Vec<InspectedTool> {
    let mut calls = IndexMap::new();
    let captured = |part: &Value, state: &str| InspectedTool {
        id: string(&part["id"]).into(),
        name: string(&part["name"]).into(),
        arguments: part["arguments"].clone(),
        result: String::new(),
        state: state.into(),
    };
    for part in history
        .iter()
        .flat_map(|message| items(&message["content"]))
    {
        let id = string(&part["id"]);
        if part["type"] == "tool_call" {
            calls.insert(id.to_owned(), captured(part, "pending"));
        } else if part["type"] == "tool_result"
            && let Some(call) = calls.get_mut(id)
        {
            call.result = with_details(string(&part["text"]), part);
            call.state = if part["isError"] == true {
                "failed"
            } else {
                "completed"
            }
            .into();
        }
    }
    if let Some(snapshot) = snapshot {
        if let Ok(Some(message)) = projected_streaming_message(snapshot)
            && message["role"] == "assistant"
        {
            for part in items(&message["content"]).filter(|part| part["type"] == "toolCall") {
                calls
                    .entry(string(&part["id"]).into())
                    .or_insert_with(|| captured(part, "pending"));
            }
        }
        for tool in items(&snapshot["tools"]) {
            let state = string(&tool["state"]);
            let call = calls.entry(string(&tool["id"]).into()).or_insert_with(|| {
                let mut call = captured(tool, state);
                call.arguments = Value::String("(Arguments unavailable in loaded history)".into());
                call
            });
            if call.result.is_empty() || state == "running" {
                let mut output = string(&tool["output"]).to_owned();
                if tool["truncated"] == true {
                    output.push_str("\n[Tool output truncated]");
                }
                call.result = with_details(&output, tool);
            }
            state.clone_into(&mut call.state);
        }
    }
    calls.into_values().collect()
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
fn with_details(text: &str, item: &Value) -> String {
    item.get("details").map_or_else(
        || text.to_owned(),
        |detail| {
            format!(
                "{text}\n\nDetails\n{}",
                felan_json::to_string_pretty(detail)
            )
        },
    )
}

pub struct ToolInspector {
    tools: Box<dyn Fn() -> Rc<[InspectedTool]>>,
    theme: Box<dyn Fn() -> Rc<Theme>>,
    request: Box<dyn FnMut()>,
    close: Box<dyn FnMut()>,
    selected: usize,
    offset: usize,
    body: Option<(Rc<[InspectedTool]>, usize, Text)>,
}

impl ToolInspector {
    pub fn new(
        tools: impl Fn() -> Rc<[InspectedTool]> + 'static,
        theme: impl Fn() -> Rc<Theme> + 'static,
        request: impl FnMut() + 'static,
        close: impl FnMut() + 'static,
    ) -> Self {
        Self {
            tools: Box::new(tools),
            theme: Box::new(theme),
            request: Box::new(request),
            close: Box::new(close),
            selected: 0,
            offset: 0,
            body: None,
        }
    }
}

impl Component for ToolInspector {
    fn render(&mut self, width: usize) -> Lines {
        let tools = (self.tools)();
        self.selected = self.selected.min(tools.len().saturating_sub(1));
        let heading = Text::new(
            (self.theme)().fg(ThemeColor::Accent, "Tool Activity"),
            1,
            1,
            None,
        )
        .render(width);
        let hints = Text::new("↑↓ calls · PgUp/PgDn details · Esc close", 1, 0, None).render(width);
        let body = if let Some(tool) = tools.get(self.selected) {
            if self.body.as_ref().is_none_or(|(previous, selected, _)| {
                *selected != self.selected || !Rc::ptr_eq(previous, &tools)
            }) {
                let result = if tool.result.is_empty() {
                    "(No result yet)"
                } else {
                    &tool.result
                };
                let content = format!(
                    "{}/{} · {} · {}\nCall: {}\n\nArguments\n{}\n\nResult\n{result}",
                    self.selected + 1,
                    tools.len(),
                    tool.name,
                    tool.state,
                    tool.id,
                    felan_json::to_string_pretty(&tool.arguments)
                );
                self.body = Some((
                    tools,
                    self.selected,
                    Text::new(ui_text(&content), 1, 1, None),
                ));
            }
            self.body
                .as_mut()
                .expect("tool inspector body")
                .2
                .render(width)
        } else {
            let empty = Text::new("No tool calls in this session.", 1, 1, None).render(width);
            return lines(
                heading
                    .iter()
                    .chain(hints.iter())
                    .chain(empty.iter())
                    .cloned(),
            );
        };
        self.offset = self.offset.min(body.len().saturating_sub(16));
        lines(
            heading
                .iter()
                .chain(hints.iter())
                .chain(body.iter().skip(self.offset).take(16))
                .cloned(),
        )
    }

    fn handles_input(&self) -> bool {
        true
    }
    fn handle_input(&mut self, data: &str) {
        let data = data.as_bytes();
        if matches_key(data, "escape") {
            (self.close)();
            return;
        }
        if matches_key(data, "up") {
            self.selected = self
                .selected
                .saturating_sub(1)
                .min((self.tools)().len().saturating_sub(1));
            self.offset = 0;
        }
        if matches_key(data, "down") {
            self.selected = self
                .selected
                .saturating_add(1)
                .min((self.tools)().len().saturating_sub(1));
            self.offset = 0;
        }
        if matches_key(data, "pageUp") {
            self.offset = self.offset.saturating_sub(12);
        }
        if matches_key(data, "pageDown") {
            self.offset = self.offset.saturating_add(12);
        }
        (self.request)();
    }
}
