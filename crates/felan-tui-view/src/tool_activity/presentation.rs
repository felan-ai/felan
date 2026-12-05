use std::{borrow::Cow, cell::RefCell, collections::HashSet, rc::Rc, sync::LazyLock};

use felan_tui_core::{
    Component, Lines, lines,
    utils::{strip_terminal_sequences, truncate_to_width},
};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;

use super::{
    ToolActivityCall, ToolActivityState, ToolActivityStatus,
    read_command::read_only_path,
    state::{is_background_tool, is_command_start, is_write_stdin},
};
use crate::{
    text::{first_string, one_line, trim, truncate_utf16, whitespace},
    theme::{Theme, ThemeColor},
};

const PREVIEW_LINES: usize = 3;
const MAX_PREVIEW_WIDTH: usize = 120;

pub struct ToolActivityGroupComponent {
    state: Rc<RefCell<ToolActivityState>>,
    group_id: String,
    theme: Rc<Theme>,
    expanded: bool,
    output_pad: usize,
    text: Option<(Option<u64>, String)>,
    cached: Option<(usize, Lines)>,
}

impl ToolActivityGroupComponent {
    pub fn new(
        state: Rc<RefCell<ToolActivityState>>,
        group_id: String,
        theme: Rc<Theme>,
        expanded: bool,
        output_pad: usize,
    ) -> Self {
        Self {
            state,
            group_id,
            theme,
            expanded,
            output_pad,
            text: None,
            cached: None,
        }
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        if self.expanded != expanded {
            self.expanded = expanded;
            self.invalidate();
        }
    }

    pub fn set_theme(&mut self, theme: Rc<Theme>) {
        if !Rc::ptr_eq(&self.theme, &theme) {
            self.theme = theme;
            self.invalidate();
        }
    }
}

impl Component for ToolActivityGroupComponent {
    fn render(&mut self, width: usize) -> Lines {
        let state = self.state.borrow();
        let revision = state.group(&self.group_id).map(|group| group.revision());
        if self
            .text
            .as_ref()
            .is_none_or(|(current, _)| revision != *current)
        {
            self.text = Some((
                revision,
                render_tool_activity_group(&state, &self.group_id, &self.theme, self.expanded),
            ));
            self.cached = None;
        }
        drop(state);
        if let Some((cached_width, lines)) = &self.cached
            && width == *cached_width
        {
            return lines.clone();
        }
        let text = &self.text.as_ref().expect("group render text").1;
        let rendered = render_group_lines(text, width, self.output_pad);
        self.cached = Some((width, rendered.clone()));
        rendered
    }

    fn invalidate(&mut self) {
        self.text = None;
        self.cached = None;
    }
}

pub fn render_group_lines(text: &str, width: usize, output_pad: usize) -> Lines {
    let padding = output_pad.min(width.saturating_sub(1));
    let available = width.saturating_sub(padding.saturating_mul(2)).max(1);
    let left = " ".repeat(padding);
    lines(
        text.split('\n')
            .map(|line| format!("{left}{}", truncate_to_width(line, available, "…", false))),
    )
}

pub fn render_tool_activity_group(
    state: &ToolActivityState,
    group_id: &str,
    theme: &Theme,
    expanded: bool,
) -> String {
    let calls: Vec<_> = state
        .group(group_id)
        .iter()
        .flat_map(|group| &group.call_ids)
        .filter_map(|id| state.call(id))
        .collect();
    if calls.is_empty() {
        return theme.fg(ThemeColor::Warning, "Tool activity unavailable");
    }
    let presentations: Vec<_> = calls.iter().map(|call| Presentation::new(call)).collect();
    let summary = group_summary(&presentations);
    let status = status_symbol(
        calls.iter().any(|call| call.is_error),
        calls.iter().any(|call| call.status.is_active()),
        theme,
    );
    let metadata = group_metadata(&calls);
    let inspect = if expanded && state.inspector_hint_enabled() {
        " · Alt+T full details"
    } else {
        ""
    };
    let mut output = format!(
        "{status} {}{}",
        theme.bold(&summary),
        theme.fg(ThemeColor::Muted, &format!("{metadata}{inspect}"))
    );
    for presentation in presentations {
        let call = presentation.call;
        output.push_str(&format!(
            "\n  {} {}",
            status_symbol(call.is_error, call.status.is_active(), theme),
            presentation.label()
        ));
        if expanded {
            for preview in result_preview(call) {
                output.push_str(&format!(
                    "\n{}",
                    theme.fg(ThemeColor::Dim, &format!("      {preview}"))
                ));
            }
        }
    }
    output
}

pub fn tool_call_label(call: &ToolActivityCall) -> String {
    Presentation::new(call).label()
}
pub fn tool_group_summary(calls: &[&ToolActivityCall]) -> String {
    group_summary(
        &calls
            .iter()
            .map(|call| Presentation::new(call))
            .collect::<Vec<_>>(),
    )
}

fn group_summary(presentations: &[Presentation<'_>]) -> String {
    let active = presentations
        .iter()
        .any(|presentation| presentation.call.status.is_active());
    let mut counts = IndexMap::new();
    for presentation in presentations {
        *counts.entry(presentation.category).or_insert(0) += 1;
    }
    let mut parts = counts
        .iter()
        .map(|(&category, &count)| category_summary(category, count, active));
    let first = parts.next().unwrap_or_else(|| "undefined".into());
    let result = match (parts.next(), counts.len()) {
        (None, 0) => "undefined, undefined, and 0 more actions".into(),
        (None, _) => first,
        (Some(second), 2) => format!("{first} and {second}"),
        (Some(second), _) => {
            let remaining: usize = counts.values().skip(2).sum();
            format!(
                "{first}, {second}, and {remaining} more action{}",
                plural(remaining)
            )
        }
    };
    capitalize(&result)
}

fn status_symbol(error: bool, active: bool, theme: &Theme) -> String {
    let (color, symbol) = if error {
        (ThemeColor::Error, "✗")
    } else if active {
        (ThemeColor::Warning, "◌")
    } else {
        (ThemeColor::Success, "✓")
    };
    theme.fg(color, symbol)
}

fn group_metadata(calls: &[&ToolActivityCall]) -> String {
    let failures = calls.iter().filter(|call| call.is_error).count();
    let running = calls.iter().filter(|call| call.status.is_active()).count();
    match (failures, running) {
        (0, 0) => {
            let (start, end) = calls
                .iter()
                .try_fold((f64::INFINITY, f64::NEG_INFINITY), |(start, end), call| {
                    Some((start.min(call.started_at?), end.max(call.completed_at?)))
                })
                .unwrap_or((0., 0.));
            format_duration(end - start)
                .map_or_else(String::new, |duration| format!(" · {duration}"))
        }
        (0, n) => format!(" · {n} running"),
        (n, 0) => format!(" · {n} failed"),
        (n, m) => format!(" · {n} failed · {m} running"),
    }
}

fn format_duration(ms: f64) -> Option<String> {
    if ms <= 0. {
        None
    } else if ms < 1_000. {
        Some(format!("{}ms", ms.round()))
    } else if ms < 10_000. {
        let seconds = ms / 1_000.;
        let floor = (seconds * 10.).floor();
        let tenths = if seconds.mul_add(10., -floor) >= 0.5 {
            floor + 1.
        } else {
            floor
        };
        Some(format!("{}s", tenths / 10.))
    } else if ms < 60_000. {
        Some(format!("{}s", (ms / 1_000.).round()))
    } else {
        let minutes = (ms / 60_000.).floor();
        let seconds = ((ms % 60_000.) / 1_000.).round();
        Some(if seconds > 0. {
            format!("{minutes}m {seconds}s")
        } else {
            format!("{minutes}m")
        })
    }
}

fn result_preview(call: &ToolActivityCall) -> Vec<String> {
    if call.name.eq_ignore_ascii_case("list_subagents") && !call.is_error {
        return Vec::new();
    }
    let Some(result) = &call.result else {
        return Vec::new();
    };
    let mut text = String::new();
    let mut had_text = false;
    for part in &result.content {
        if part["type"] != "text" {
            continue;
        }
        let Some(raw) = part["text"].as_str().filter(|text| !text.is_empty()) else {
            continue;
        };
        if had_text {
            text.push('\n');
        }
        had_text = true;
        let stripped = strip_terminal_sequences(raw);
        let normalized = stripped.replace("\r\n", "\n");
        text.extend(normalized.chars().map(|c| match c {
            '\r' => '\n',
            '\n' => '\n',
            c if c.is_control() => ' ',
            c => c,
        }));
    }
    let text = trim(&text);
    if text.is_empty() {
        return result
            .content
            .iter()
            .filter(|part| part["type"] == "image")
            .take(PREVIEW_LINES)
            .map(|part| {
                let mime = one_line(part["mimeType"].as_str().unwrap_or("image"));
                let mime = if mime.is_empty() { "image" } else { &mime };
                format!("[{}]", truncate_utf16(mime, MAX_PREVIEW_WIDTH))
            })
            .collect();
    }
    let mut lines = text.split('\n');
    let preview = |line: &str| {
        truncate_utf16(line.trim_end_matches(whitespace), MAX_PREVIEW_WIDTH).into_owned()
    };
    let mut result: Vec<_> = lines.by_ref().take(PREVIEW_LINES).map(preview).collect();
    let (remaining, last) = lines.fold((0, None), |(n, _), line| (n + 1, Some(line)));
    if let Some(last) = last {
        if matches!(
            tool_category(&call.name.to_lowercase()),
            Category::Command | Category::Process
        ) {
            result[PREVIEW_LINES - 1] = preview(last);
        }
        result.push(format!("… {remaining} more lines"));
    }
    result
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Category {
    Memory,
    Skill,
    Read,
    Search,
    Edit,
    Command,
    Process,
    Wait,
    Interact,
    Task,
    Web,
    Mcp,
    Delegate,
    Other,
}

fn tool_category(name: &str) -> Category {
    use Category::*;
    match name {
        "mcp" => Mcp,
        "read" | "read_file" => Read,
        "web_search" | "fetch_content" => Web,
        _ if name.starts_with("mcp__") => Mcp,
        _ if matches!(name, "grep" | "find" | "ls") || name.contains("search") => Search,
        _ if is_background_tool(name) => Process,
        _ if is_command_start(name) || is_write_stdin(name) || name.contains("background_bash") => {
            Command
        }
        _ if name.contains("edit") || name.contains("write") || name.contains("patch") => Edit,
        _ if name.starts_with("task") => Task,
        _ if name == "agent" || name.contains("subagent") => Delegate,
        _ => Other,
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn category_summary(category: Category, count: usize, active: bool) -> String {
    let pick = |running, finished| if active { running } else { finished };
    let s = plural(count);
    use Category::*;
    match category {
        Memory if count == 1 => format!("{} memory", pick("recalling", "recalled")),
        Memory => format!("{} {count} memory recalls", pick("running", "completed")),
        Skill if count == 1 => format!("{} skill", pick("loading", "loaded")),
        Skill => format!("{} {count} skill files", pick("loading", "loaded")),
        Read => format!("{} {count} file{s}", pick("reading", "read")),
        Search if count == 1 => format!("{} code", pick("searching", "searched")),
        Search => format!("{} {count} searches", pick("running", "ran")),
        Edit => format!("{} {count} file{s}", pick("editing", "edited")),
        Command => format!("{} {count} command{s}", pick("running", "ran")),
        Process => format!("{} {count} process action{s}", pick("running", "completed")),
        Wait => format!("{} for {count} command{s}", pick("waiting", "waited")),
        Interact => format!(
            "{} with {count} command{s}",
            pick("interacting", "interacted")
        ),
        Task => format!("{} {count} task action{s}", pick("updating", "updated")),
        Web => format!("{} {count} web action{s}", pick("researching", "completed")),
        Mcp => format!("{} {count} MCP action{s}", pick("running", "completed")),
        Delegate => format!(
            "{} {count} subagent action{s}",
            pick("coordinating", "coordinated")
        ),
        Other => format!("{} {count} action{s}", pick("running", "completed")),
    }
}

struct Presentation<'a> {
    call: &'a ToolActivityCall,
    name: String,
    args: &'a Value,
    category: Category,
    skill: Option<(String, Option<String>)>,
}

impl<'a> Presentation<'a> {
    fn new(call: &'a ToolActivityCall) -> Self {
        let args = call.args.as_ref().unwrap_or(&Value::Null);
        let name = call.name.to_lowercase();
        let memory = memory_recall(&name, args);
        let skill = if memory {
            None
        } else {
            skill_read(&name, args)
        };
        let category = if memory {
            Category::Memory
        } else if skill.is_some() {
            Category::Skill
        } else if is_write_stdin(&name) {
            if has_chars(args) {
                Category::Interact
            } else {
                Category::Wait
            }
        } else {
            tool_category(&name)
        };
        Self {
            call,
            name,
            args,
            category,
            skill,
        }
    }

    fn label(&self) -> String {
        let label = self.call_label();
        let preview = self
            .choice_preview()
            .map(str::to_owned)
            .or_else(|| self.argument_preview());
        match preview.filter(|p| !p.is_empty()) {
            Some(preview) => format!("{label} · {preview}"),
            None => label.into_owned(),
        }
    }

    fn call_label(&self) -> Cow<'static, str> {
        let active = self.call.status.is_active();
        let pick = |running, finished| if active { running } else { finished };
        let name = self.name.as_str();
        if self.category == Category::Memory {
            return pick("Recalling memory", "Memory Recall").into();
        }
        if self.category == Category::Skill {
            return pick("Loading skill", "Skill").into();
        }
        if let Some([running, completed, error]) = process_labels(name) {
            return if self.call.is_error {
                error
            } else {
                pick(running, completed)
            }
            .into();
        }
        match name {
            "mcp" => mcp_call_label(self.args, active).into(),
            _ if name.starts_with("mcp__") => pick("Calling MCP tool", "Called MCP tool").into(),
            "browser_authorize" => pick(
                "Requesting browser authorization",
                "Requested browser authorization",
            )
            .into(),
            "read" | "read_file" => pick("Reading", "Read").into(),
            "grep" => pick("Searching", "Searched").into(),
            "find" => pick("Finding files", "Found files").into(),
            "ls" => pick("Listing files", "Listed files").into(),
            "bash"
                if self.args["background"] == true
                    || self.args["timeout"].as_f64() == Some(0.)
                    || self.details()["background"] == true =>
            {
                if self.call.is_error {
                    "Failed to start background process"
                } else {
                    pick("Starting background process", "Started background process")
                }
                .into()
            }
            _ if is_write_stdin(name) => if has_chars(self.args) {
                pick("Interacting with command", "Interacted with command")
            } else {
                pick("Waiting for command", "Waited for command")
            }
            .into(),
            _ if self.category == Category::Edit => pick("Editing", "Edited").into(),
            _ if self.category == Category::Command => {
                pick("Running command", "Ran command").into()
            }
            "web_search" => pick("Searching the web", "Searched the web").into(),
            "fetch_content" => pick("Fetching content", "Fetched content").into(),
            "agent" => pick("Starting subagent", "Started subagent").into(),
            "list_subagents" => pick("Listing subagents", "Listed subagents").into(),
            "get_subagent_result" => pick("Reading subagent result", "Read subagent result").into(),
            "steer_subagent" => pick("Steering subagent", "Steered subagent").into(),
            "cancel_subagent" => pick("Cancelling subagent", "Cancelled subagent").into(),
            _ if name.starts_with("task") || !active => format_tool_name(&self.call.name).into(),
            _ => format!("Running {}", format_tool_name(&self.call.name)).into(),
        }
    }

    fn details(&self) -> &Value {
        self.call
            .result
            .as_ref()
            .and_then(|r| r.details.as_ref())
            .unwrap_or(&Value::Null)
    }

    fn choice_preview(&self) -> Option<&'static str> {
        if self.name != "exit_plan_mode" || self.call.status != ToolActivityStatus::Completed {
            return None;
        }
        match self.details()["decision"].as_str()? {
            "approved" => Some("Approve plan"),
            "feedback" => Some("Provide feedback"),
            "cancelled" => Some("Cancel Prewalk"),
            _ => None,
        }
    }

    fn argument_preview(&self) -> Option<String> {
        let name = self.name.as_str();
        let first = |keys: &[&str]| first_string(self.args, keys);
        let related = || self.call.related_command.as_deref().map(Cow::Borrowed);
        let value = if let Some((name, file)) = &self.skill {
            join_preview([
                Some(Cow::Borrowed(name)),
                file.as_deref().map(Cow::Borrowed),
            ])
        } else {
            match name {
                "mcp" => mcp_argument_preview(self.args),
                "browser" => browser_argument_preview(self.args),
                "browser_authorize" => first(&["reason"])
                    .map(|reason| Cow::Owned(truncate_utf16(&one_line(&reason), 88).into_owned()))
                    .or_else(|| first(&["operation"])),
                "codebase_memory" => join_preview([
                    first(&["command"]),
                    first_string(
                        &self.args["arguments"],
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
                ]),
                _ if name.starts_with("mcp__") => {
                    Some(Cow::Owned(format_tool_name(&self.call.name)))
                }
                "apply_patch" => first(&["input", "patchText", "patch"])
                    .and_then(|patch| patch_paths(&patch).map(Cow::Owned)),
                "read" | "read_file" | "edit" | "write" | "view_image" => {
                    first(&["path", "file_path"])
                }
                "grep" => first(&["pattern"]),
                "find" => first(&["pattern", "path"]),
                "ls" => first(&["path"]),
                "list_background_bash" => first(&["status"]).or(Some(Cow::Borrowed("all"))),
                _ if is_background_tool(name) => related().or_else(|| first(&["id"])),
                _ if is_write_stdin(name) => related().or_else(|| first(&["cmd", "command"])),
                _ if tool_category(name) == Category::Command => first(&["cmd", "command", "id"]),
                "taskupdate" => first_string(&self.details()["task"], &["title"])
                    .or_else(|| first(&["title", "task_id", "view"])),
                _ if name.starts_with("task") => first(&["title", "task_id", "view"]),
                "web_search" => first(&["query"]).or_else(|| first_array(self.args, "queries")),
                "fetch_content" => first(&["url"]).or_else(|| first_array(self.args, "urls")),
                "agent" => join_preview([first(&["description"]), first(&["subagent_type"])]),
                "list_subagents" => (self.args["include_descendants"] == true)
                    .then_some(Cow::Borrowed("including descendants")),
                "get_subagent_result" | "steer_subagent" | "cancel_subagent" => {
                    first(&["agent_id"])
                }
                _ => first(&["description", "query", "path", "name", "id"]),
            }
        }?;
        Some(truncate_utf16(&one_line(&value), 88).into_owned())
    }
}

fn process_labels(name: &str) -> Option<[&'static str; 3]> {
    match name {
        "list_background_bash" => Some([
            "Listing processes",
            "Listed processes",
            "Failed to list processes",
        ]),
        "read_background_bash" => Some([
            "Reading process output",
            "Read process output",
            "Failed to read process output",
        ]),
        "wait_background_bash" => Some([
            "Waiting for process",
            "Waited for process",
            "Failed to wait for process",
        ]),
        "stop_background_bash" => Some([
            "Stopping process",
            "Stopped process",
            "Failed to stop process",
        ]),
        "write_background_bash" => Some([
            "Sending input to process",
            "Sent input to process",
            "Failed to send input to process",
        ]),
        _ => None,
    }
}

fn has_chars(args: &Value) -> bool {
    args["chars"]
        .as_str()
        .is_some_and(|chars| !chars.is_empty())
}

fn mcp_action(args: &Value) -> Cow<'_, str> {
    first_string(args, &["action"])
        .map(|action| Cow::Owned(action.to_lowercase()))
        .unwrap_or(Cow::Borrowed("status"))
}

fn mcp_call_label(args: &Value, active: bool) -> &'static str {
    let [running, completed] = match mcp_action(args).as_ref() {
        "status" => ["Checking MCP status", "Checked MCP status"],
        "reconnect" => ["Reconnecting MCP server", "Reconnected MCP server"],
        "list" => ["Listing MCP tools", "Listed MCP tools"],
        "search" => ["Searching MCP tools", "Searched MCP tools"],
        "describe" => ["Inspecting MCP tool", "Inspected MCP tool"],
        "call" => ["Calling MCP tool", "Called MCP tool"],
        "authenticate" => ["Authenticating MCP server", "Authenticated MCP server"],
        "logout" => ["Logging out of MCP server", "Logged out of MCP server"],
        _ => ["Running MCP action", "Completed MCP action"],
    };
    if active { running } else { completed }
}

fn mcp_argument_preview(args: &Value) -> Option<Cow<'_, str>> {
    let server = first_string(args, &["server"]);
    match mcp_action(args).as_ref() {
        "status" => server.or(Some(Cow::Borrowed("all servers"))),
        "call" | "describe" => join_preview([server, first_string(args, &["tool"])]),
        "search" => join_preview([server, first_string(args, &["query"])]),
        _ => server,
    }
}

fn browser_argument_preview(args: &Value) -> Option<Cow<'_, str>> {
    let operation = first_string(args, &["operation"])?.to_lowercase();
    match operation.as_str() {
        "skill" => join_preview([
            Some(Cow::Owned(operation)),
            first_string(args, &["skill"]),
            (args["full"] == true).then_some(Cow::Borrowed("full")),
        ]),
        "run" => join_preview([Some(Cow::Owned(operation)), first_array(args, "args")]),
        _ => Some(Cow::Owned(operation)),
    }
}

fn patch_paths(patch: &str) -> Option<String> {
    let mut seen = HashSet::new();
    let paths: Vec<_> = patch
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .filter_map(|line| {
            let line = line.strip_prefix("*** ")?;
            ["Add File: ", "Delete File: ", "Update File: ", "Move to: "]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
        })
        .map(trim)
        .filter(|path| !path.is_empty() && seen.insert(*path))
        .collect();
    (!paths.is_empty()).then(|| paths.join(", "))
}

fn path_tool(name: &str) -> bool {
    matches!(name, "read" | "read_file" | "grep" | "find" | "ls")
}

fn memory_recall(name: &str, args: &Value) -> bool {
    if path_tool(name) {
        return first_string(args, &["path", "file_path"]).is_some_and(|path| memory_path(&path));
    }
    is_command_start(name)
        && first_string(args, &["cmd", "command"])
            .is_some_and(|command| read_only_path(&command, memory_path).is_some())
}

fn memory_path(path: &str) -> bool {
    static SESSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:^|[\\/\x09-\x0d\x20\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}"'=])\.memory(?:[\\/]|$)"#).expect("valid session memory path")
    });
    static CANONICAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:^|[\\/])memory[\\/]v1[\\/]projects[\\/][a-f0-9]{64}[\\/]current(?:[\\/]|$)",
        )
        .expect("valid canonical memory path")
    });
    let path = path.strip_prefix('@').unwrap_or(path);
    SESSION.is_match(path) || CANONICAL.is_match(path)
}

fn skill_read(name: &str, args: &Value) -> Option<(String, Option<String>)> {
    if path_tool(name) {
        return skill_reference(&first_string(args, &["path", "file_path"])?);
    }
    if !is_command_start(name) {
        return None;
    }
    let command = first_string(args, &["cmd", "command"])?;
    skill_reference(&read_only_path(&command, |path| {
        skill_reference(path).is_some()
    })?)
}

fn skill_reference(path: &str) -> Option<(String, Option<String>)> {
    let path = path.strip_prefix('@').unwrap_or(path).replace('\\', "/");
    let parts: Vec<_> = path.split('/').collect();
    if parts.contains(&"..") {
        return None;
    }
    for (index, pair) in parts.windows(2).enumerate() {
        if pair == [".agents", "skills"]
            && let Some(&name) = parts.get(index + 2).filter(|name| !name.is_empty())
        {
            if name == "." {
                return None;
            }
            let file = parts[index + 3..].join("/");
            if !file.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
                let file = (!file.is_empty() && file != "SKILL.md").then_some(file);
                return Some((name.into(), file));
            }
        }
    }
    if parts.last() != Some(&"SKILL.md") {
        return None;
    }
    let name = parts.get(parts.len().checked_sub(2)?)?;
    (!name.is_empty() && *name != ".").then(|| ((*name).into(), None))
}

fn first_array<'a>(args: &'a Value, key: &str) -> Option<Cow<'a, str>> {
    args[key]
        .as_array()?
        .first()?
        .as_str()
        .map(trim)
        .filter(|s| !s.is_empty())
        .map(Cow::Borrowed)
}

fn join_preview<'a, const N: usize>(parts: [Option<Cow<'a, str>>; N]) -> Option<Cow<'a, str>> {
    let mut parts = parts.into_iter().flatten().filter(|part| !part.is_empty());
    let mut first = parts.next()?;
    for part in parts {
        first.to_mut().push_str(" · ");
        first.to_mut().push_str(&part);
    }
    Some(first)
}

fn format_tool_name(name: &str) -> String {
    static PUNCTUATION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[._-]+").expect("valid tool punctuation"));
    let name = one_line(name);
    let name = name
        .strip_prefix("mcp__")
        .unwrap_or(&name)
        .replace("__", " · ");
    let name = PUNCTUATION.replace_all(&name, " ");
    let mut out = String::with_capacity(name.len());
    let mut boundary = true;
    for c in name.chars() {
        let word = c.is_ascii_alphanumeric() || c == '_';
        out.push(if word && boundary {
            c.to_ascii_uppercase()
        } else {
            c
        });
        boundary = !word;
    }
    let out = trim(&out);
    if out.is_empty() {
        "Tool".into()
    } else {
        out.into()
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(chars)
        .collect()
}
