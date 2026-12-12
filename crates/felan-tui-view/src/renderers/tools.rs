use std::rc::Rc;

use felan_tui_core::component_handle;
use felan_tui_widgets::Text;
use serde_json::Value;

use crate::{
    subagents::transcript_components::AgentToolPresentation,
    theme::{Theme, ThemeColor},
    tool_activity::ToolActivityCall,
    transcript::string,
};

pub fn terminal_tool_presentation(name: &str) -> Option<AgentToolPresentation> {
    if !matches!(
        name,
        "apply_patch" | "bash" | "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet"
    ) {
        return None;
    }
    let name = name.to_owned();
    let render_call: crate::subagents::transcript_components::ToolRenderer =
        Rc::new(move |call: &ToolActivityCall, theme: &Theme, _| {
            let args = call.args.as_ref().unwrap_or(&Value::Null);
            let title = match name.as_str() {
                "apply_patch" => render_codex_patch(
                    theme,
                    call.is_error,
                    call.is_partial && call.result.is_some(),
                ),
                "bash" => render_background_bash_call(theme, args),
                task => render_task_call(theme, task, args)?,
            };
            Some(component_handle(Text::new(title, 0, 0, None)))
        });
    Some(AgentToolPresentation {
        render_call: Some(render_call),
        ..Default::default()
    })
}

pub fn render_codex_patch(theme: &Theme, error: bool, partial: bool) -> String {
    let heading = theme.bold(if error {
        "Patch failed"
    } else if partial {
        "Patching"
    } else {
        "Patched"
    });
    format!(
        "{} {}",
        theme.fg(ThemeColor::Dim, "•"),
        if error {
            theme.fg(ThemeColor::Error, &heading)
        } else {
            heading
        }
    )
}

pub fn render_background_bash_call(theme: &Theme, args: &Value) -> String {
    let suffix = if args["tty"] == true {
        " (pty)"
    } else if args["background"] == true {
        " (background)"
    } else {
        ""
    };
    format!(
        "{}{}",
        theme.fg(
            ThemeColor::ToolTitle,
            &theme.bold(&format!("$ {}", string(&args["command"])))
        ),
        theme.fg(ThemeColor::Muted, suffix)
    )
}

pub fn render_task_call(theme: &Theme, name: &str, args: &Value) -> Option<String> {
    let field = |key| string(&args[key]);
    let (title, muted) = match name {
        "TaskCreate" => ("TaskCreate ".into(), Some(field("title").into())),
        "TaskList" => (
            "TaskList ".into(),
            Some(
                if field("view").is_empty() {
                    "current"
                } else {
                    field("view")
                }
                .into(),
            ),
        ),
        "TaskGet" => (format!("TaskGet {}", field("task_id")), None),
        "TaskUpdate" => (
            format!("TaskUpdate {}", field("task_id")),
            (!field("status").is_empty()).then(|| format!(" → {}", field("status"))),
        ),
        _ => return None,
    };
    let title = theme.fg(ThemeColor::ToolTitle, &theme.bold(&title));
    Some(muted.map_or_else(
        || title.clone(),
        |muted| format!("{title}{}", theme.fg(ThemeColor::Muted, &muted)),
    ))
}
