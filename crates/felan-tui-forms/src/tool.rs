use std::rc::Rc;

use felan_ext_ask_user::normalize_ask_user_option;
use felan_tui_core::{component_handle, utils::truncate_to_width};
use felan_tui_view::{
    subagents::transcript_components::AgentToolPresentation,
    theme::{Theme, ThemeColor::*},
    tool_activity::ToolActivityResult,
};
use felan_tui_widgets::Text;
use serde_json::Value;

use crate::{
    Response,
    preferences::{js_string, truthy},
};

pub fn ask_user_tool_presentation(name: &str) -> Option<AgentToolPresentation> {
    (name == "ask_user").then(|| AgentToolPresentation {
        render_call: Some(Rc::new(|call, theme, _| {
            Some(component_handle(Text::new(
                render_call(call.args.as_ref().unwrap_or(&Value::Null), theme),
                0,
                0,
                None,
            )))
        })),
        render_result: Some(Rc::new(|call, theme, context| {
            let result = call.result.as_ref()?;
            Some(component_handle(Text::new(
                render_result(result, call.is_partial, context.expanded, theme),
                0,
                0,
                None,
            )))
        })),
        ..Default::default()
    })
}

fn render_call(args: &Value, theme: &Theme) -> String {
    let title = theme.fg(ToolTitle, &theme.bold("ask_user "));
    if let Some(questions) = args["questions"].as_array().filter(|q| !q.is_empty()) {
        let labels = questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                q.get("header")
                    .filter(|v| truthy(v))
                    .or_else(|| q.get("question").filter(|v| truthy(v)))
                    .map_or_else(|| format!("Q{}", i + 1), js_string)
            })
            .collect::<Vec<_>>()
            .join(", ");
        return format!(
            "{title}{}\n{}",
            theme.fg(Muted, &format!("{} questions", questions.len())),
            theme.fg(
                Dim,
                &format!("  {}", truncate_to_width(&labels, 80, "…", false))
            )
        );
    }
    let labels: Vec<_> = args["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| normalize_ask_user_option(o).map_or_else(|| "<invalid>".into(), |o| o.title))
        .collect();
    let option_line = if labels.is_empty() {
        String::new()
    } else {
        format!(
            "\n{}",
            theme.fg(
                Dim,
                &format!("  {} option(s): {}", labels.len(), labels.join(", "))
            )
        )
    };
    let modes = format!(
        "{}{}",
        if truthy(&args["allowMultiple"]) {
            " [multi-select]"
        } else {
            ""
        },
        if truthy(&args["allowComment"]) {
            " [optional comment]"
        } else {
            ""
        }
    );
    let question = args
        .get("question")
        .filter(|v| !v.is_null())
        .map_or_else(String::new, js_string);
    format!(
        "{title}{}{option_line}{}",
        theme.fg(Muted, &question),
        theme.fg(Dim, &modes)
    )
}

fn render_result(
    result: &ToolActivityResult,
    partial: bool,
    expanded: bool,
    theme: &Theme,
) -> String {
    if let Some(error) = result.details.as_ref().and_then(|d| d.get("error")) {
        return theme.fg(Error, &format!("✗ {}", js_string(error)));
    }
    if partial {
        let text = result
            .content
            .iter()
            .filter(|part| part["type"] == "text")
            .map(|part| part["text"].as_str().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        return theme.fg(
            Muted,
            if text.is_empty() {
                "Waiting for user input..."
            } else {
                &text
            },
        );
    }
    let Some(details) = result.details.as_ref().filter(|d| truthy(d)) else {
        return theme.fg(Warning, "No result");
    };
    let message = details["message"].as_str();
    match details["status"].as_str() {
        Some("cancelled") => return theme.fg(Warning, message.unwrap_or("Cancelled")),
        Some("deferred") => {
            let interaction = details
                .get("interactionId")
                .filter(|v| truthy(v))
                .map(|v| format!(" (interaction: {})", js_string(v)))
                .unwrap_or_default();
            return theme.fg(
                Muted,
                &format!("{}{interaction}", message.unwrap_or("Question sent")),
            );
        }
        Some("pending") => return theme.fg(Muted, "Waiting for user input..."),
        _ => (),
    }
    let response = |v: &Value| serde_json::from_value::<Response>(v.clone()).ok();
    if details["kind"] == "single" {
        let Some(response) = response(&details["response"]) else {
            return theme.fg(Warning, "Skipped");
        };
        let mut output = format!(
            "{}{}",
            theme.fg(Success, "✓ "),
            theme.fg(Accent, &response.formatted())
        );
        if expanded {
            let q = &details["question"];
            let question = q
                .get("question")
                .map_or_else(|| "undefined".into(), js_string);
            output.push_str(&format!("\n{}", theme.fg(Dim, &format!("Q: {question}"))));
            if let Some(context) = q["context"].as_str().filter(|s| !s.is_empty()) {
                output.push_str(&format!("\n{}", theme.fg(Dim, context)));
            }
        }
        return output;
    }
    details["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| {
            let header = q["header"].as_str().unwrap_or_default();
            match response(&details["responses"][q["id"].as_str().unwrap_or_default()]) {
                Some(r) => format!(
                    "{}{}: {}",
                    theme.fg(Success, "✓ "),
                    theme.fg(Accent, header),
                    r.formatted()
                ),
                None => format!(
                    "{}{}: skipped",
                    theme.fg(Muted, "○ "),
                    theme.fg(Muted, header)
                ),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
