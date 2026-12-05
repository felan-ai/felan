use std::{rc::Rc, sync::LazyLock};

use felan_tui_core::component_handle;
use felan_tui_widgets::Text;
use regex::Regex;
use serde_json::Value;

use crate::{
    subagents::transcript_components::AgentToolPresentation,
    text::one_line,
    theme::{Theme, ThemeColor},
    tool_activity::ToolActivityCall,
    transcript::string,
};

pub fn terminal_tool_presentation(name: &str) -> Option<AgentToolPresentation> {
    if !matches!(
        name,
        "apply_patch"
            | "bash"
            | "TaskCreate"
            | "TaskUpdate"
            | "TaskList"
            | "TaskGet"
            | "codebase_memory"
            | "read_symbol"
            | "search_and_read_symbols"
            | "search_code"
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
                "codebase_memory" | "read_symbol" | "search_and_read_symbols" | "search_code" => {
                    render_codebase_memory_call(CodebaseMode::Curated, theme, &name, args)
                }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodebaseMode {
    Curated,
    Direct,
    Proxy,
}

pub fn render_codebase_memory_call(
    mode: CodebaseMode,
    theme: &Theme,
    name: &str,
    args: &Value,
) -> String {
    fn first<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
        keys.iter()
            .find_map(|key| input[*key].as_str().filter(|s| !s.is_empty()))
    }
    fn nullish<'a>(input: &'a Value, key: &str, fallback: &str) -> Option<&'a str> {
        if input[key].is_null() {
            input[fallback].as_str()
        } else {
            input[key].as_str()
        }
    }
    static CONTROLS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").expect("valid control categories"));
    let [a, b] = match (mode, name) {
        (CodebaseMode::Proxy, _) => [args["command"].as_str(), None],
        (CodebaseMode::Direct, _) => [
            first(
                args,
                &["query", "pattern", "qualified_name", "file_pattern"],
            ),
            None,
        ],
        (_, "codebase_memory") => [
            args["command"].as_str(),
            first(
                &args["arguments"],
                &[
                    "query",
                    "pattern",
                    "function_name",
                    "qualified_name",
                    "name",
                    "qn_pattern",
                    "name_pattern",
                    "file_pattern",
                    "path_filter",
                ],
            ),
        ],
        (_, "read_symbol") => [
            nullish(args, "name", "qualified_name"),
            args["file_path"].as_str(),
        ],
        (_, "search_and_read_symbols") => [args["query"].as_str(), args["file_pattern"].as_str()],
        _ => [
            args["pattern"].as_str(),
            nullish(args, "file_pattern", "path_filter"),
        ],
    };
    let detail = [a, b]
        .into_iter()
        .flatten()
        .map(|value| one_line(&CONTROLS.replace_all(value, " ")))
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let detail = if detail.chars().count() > 120 {
        format!("{}…", detail.chars().take(119).collect::<String>())
    } else {
        detail
    };
    let title = theme.fg(ThemeColor::ToolTitle, &theme.bold(name));
    if detail.is_empty() {
        title
    } else {
        format!("{title} {}", theme.fg(ThemeColor::Accent, &detail))
    }
}
