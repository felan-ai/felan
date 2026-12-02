use crate::{GUIDANCE, Lifecycle, Session, boundary, js_whitespace, manager::McpError, trim_utf16};
use felan_agent::{AgentToolResult, CancellationToken};
use felan_extension::{
    CompletionItem, ExtensionContext, Result,
    ui::{Dialog, DialogAnswer, PresentationChange, RequestOptions, UiStatusSeverity},
};
use serde_json::{Map, Value, json};

const ACTIONS: &[&str] = &[
    "status",
    "reconnect",
    "list",
    "search",
    "describe",
    "call",
    "authenticate",
    "logout",
];
const COMMANDS: &[(&str, &str)] = &[
    ("status", "status — Show configured server status"),
    ("tools", "tools — List tools exposed by a server"),
    ("reconnect", "reconnect — Reconnect one or all servers"),
    ("auth", "auth — Authenticate with a server"),
    ("logout", "logout — Clear a server’s credentials"),
];
const NO_SERVERS: &str = "No OAuth HTTP MCP servers are configured. Add one to the agent or project MCP config and run /reload.";

pub(crate) fn completions(prefix: &str, names: &[String]) -> Option<Vec<CompletionItem>> {
    let prefix = prefix.trim_start_matches(js_whitespace);
    let result: Vec<_> = if let Some((command, remainder)) = prefix.split_once(js_whitespace) {
        let server_prefix = remainder.trim_start_matches(js_whitespace);
        if command != "authenticate" && !COMMANDS.iter().any(|(value, _)| value == &command) {
            return None;
        }
        names
            .iter()
            .filter(|name| name.starts_with(server_prefix))
            .map(|name| CompletionItem {
                value: format!("{command} {name}"),
                label: name.clone(),
                description: None,
            })
            .collect()
    } else {
        COMMANDS
            .iter()
            .filter(|(value, _)| value.starts_with(prefix))
            .map(|(value, label)| CompletionItem {
                value: (*value).into(),
                label: (*label).into(),
                description: None,
            })
            .collect()
    };
    (!result.is_empty()).then_some(result)
}

fn text_result(text: impl Into<String>, details: Value, is_error: bool) -> AgentToolResult {
    let mut result = Map::new();
    result.insert(
        "content".into(),
        json!([{ "type": "text", "text": text.into() }]),
    );
    if is_error {
        result.insert("isError".into(), Value::Bool(true));
    }
    result.insert("details".into(), details);
    result
}

fn required_parameter<'a>(
    input: &'a Value,
    parameter: &str,
    action: &str,
) -> std::result::Result<&'a str, McpError> {
    get_str(input, parameter)
        .map(|part| part.trim_matches(js_whitespace))
        .filter(|part| !part.is_empty())
        .ok_or_else(|| format!("MCP action {action} requires {parameter}").into())
}

fn get_str<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str)
}

fn check_nested(input: &Value) -> bool {
    let Some(object) = input.as_object() else {
        return false;
    };
    let Some(action) = get_str(input, "action") else {
        return false;
    };
    if !ACTIONS.contains(&action)
        || !object.iter().all(|(key, value)| {
            let max = match key.as_str() {
                "action" => return true,
                "args" => return value.is_object() || value.is_string(),
                "server" => 64,
                "tool" => 256,
                "query" => 500,
                _ => return false,
            };
            value
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.encode_utf16().count() <= max)
        })
    {
        return false;
    }
    let non_blank =
        |key| get_str(input, key).is_some_and(|s| !s.trim_matches(js_whitespace).is_empty());
    match action {
        "status" => input.get("server").is_none() || non_blank("server"),
        "search" => non_blank("server") && non_blank("query"),
        "describe" | "call" => non_blank("server") && non_blank("tool"),
        _ => non_blank("server"),
    }
}

fn recover_nested(mut input: Value) -> Option<Value> {
    if input.get("action").is_some() || input.get("args").is_none() {
        return Some(input);
    }
    if ["server", "tool", "query"]
        .iter()
        .any(|key| input.get(key).is_some())
    {
        return None;
    }
    let raw = input.get_mut("args")?.take();
    let parsed = match raw {
        Value::String(s) => felan_json::parse(&s).ok()?,
        v => v,
    };
    check_nested(&parsed).then_some(parsed)
}

fn parse_arguments(input: &mut Value) -> std::result::Result<Value, McpError> {
    let Some(value) = input.get_mut("args") else {
        return Ok(json!({}));
    };
    let parsed = match value.take() {
        Value::String(s) => {
            felan_json::parse(&s).map_err(|_| String::from("Invalid MCP args JSON"))?
        }
        value => value,
    };
    if !parsed.is_object() {
        return Err("MCP args must be a JSON object".to_owned().into());
    }
    Ok(parsed)
}

fn quote(value: &str) -> String {
    felan_json::to_string(&Value::String(value.to_owned()))
}

fn auth_required(server: &str) -> AgentToolResult {
    text_result(
        format!(
            "MCP server {server} requires OAuth authentication. Call mcp with action \"authenticate\" and server \"{server}\", then retry after authentication succeeds."
        ),
        json!({"error":"authentication_required","server":server}),
        true,
    )
}

fn error_text(error: &McpError) -> String {
    boundary::mcp_error_diagnostic(&error.boundary()).user_error_text()
}

fn tool_error(error: &McpError, action: &str, server: Option<&str>) -> AgentToolResult {
    let info = boundary::mcp_error_diagnostic(&error.boundary());
    let diagnostic = info.summary();
    let reconnect = action == "reconnect" && server.is_some();
    let (text, mut details) = match server {
        Some(server) if reconnect => (
            format!(
                concat!(
                    "MCP reconnect for server {} failed. Diagnostic: {diagnostic}. Call status for this ",
                    "server; authenticate only if it reports \"needs-auth\", otherwise retry reconnect once and inspect the host MCP configuration or network policy."
                ),
                quote(server),
                diagnostic = diagnostic
            ),
            json!({"error":"mcp_reconnect_failed","action":action,"server":server}),
        ),
        Some(server) => (
            format!(
                concat!(
                    "MCP request for server {} failed. Diagnostic: {diagnostic}. Retry once; if it persists, ",
                    "call status and authenticate only if it reports \"needs-auth\"; otherwise inspect the host MCP configuration or network policy."
                ),
                quote(server),
                diagnostic = diagnostic
            ),
            json!({"error":"mcp_error","server":server}),
        ),
        None => (
            format!(
                "MCP request failed ({diagnostic}). Check the action parameters or host MCP configuration and retry."
            ),
            json!({"error":"mcp_error"}),
        ),
    };
    if let Some(details) = details.as_object_mut() {
        details.extend(info.details());
    }
    text_result(text, details, true)
}

pub(crate) async fn execute(
    lifecycle: &Lifecycle,
    input: Value,
    signal: &CancellationToken,
) -> Result<AgentToolResult> {
    let Some(mut input) = recover_nested(input) else {
        return Ok(text_result(
            concat!(
                "MCP gateway parameters nested inside \"args\" were invalid. Pass \"action\" and its gateway parameters ",
                "at the top level; reserve \"args\" for remote tool arguments when action is \"call\"."
            ),
            json!({"error":"invalid_nested_mcp_request"}),
            true,
        ));
    };
    let action = get_str(&input, "action").unwrap_or("status").to_owned();
    let server = get_str(&input, "server").map(str::to_owned);
    match match lifecycle.current().await {
        Ok(state) => execute_action(&state, &action, &mut input, signal).await,
        Err(error) => Err(error.into()),
    } {
        Ok(result) => Ok(result),
        Err(error) if signal.is_cancelled() => Err(error.to_string()),
        Err(error) => Ok(tool_error(&error, &action, server.as_deref())),
    }
}

type GatewayResult<T> = std::result::Result<T, McpError>;

async fn execute_action(
    state: &Session,
    action: &str,
    input: &mut Value,
    signal: &CancellationToken,
) -> GatewayResult<AgentToolResult> {
    if action == "status" {
        let filter = get_str(input, "server");
        if let Some(server) = filter {
            state.manager.server(server)?;
        }
        let statuses = state
            .manager
            .statuses()
            .into_iter()
            .filter(|s| filter.is_none_or(|f| f == s.server))
            .map(|s| json!({ "server": s.server, "status": s.status, "toolCount": s.tool_count }))
            .collect::<Vec<_>>();
        return Ok(text_result(
            felan_json::to_string_pretty(&json!({"servers":statuses,"guidance":GUIDANCE})),
            json!({"action":"status"}),
            false,
        ));
    }
    let server = required_parameter(input, "server", action)?.to_owned();
    if action == "authenticate" {
        let outcome = authenticate(state, &server, Some(signal)).await?;
        let text = if outcome.status == "authenticated" {
            format!("Authenticated with MCP server {server}. Retry the requested MCP operation.")
        } else {
            outcome.message
        };
        return Ok(text_result(
            text,
            json!({ "server": server, "status": outcome.status }),
            false,
        ));
    }
    if action == "logout" {
        logout(state, &server, Some(signal)).await?;
        return Ok(text_result(
            format!("Logged out of MCP server {server}."),
            json!({ "server": server, "status": "logged-out" }),
            false,
        ));
    }
    if action == "reconnect" {
        if signal.is_cancelled() || state.signal.is_cancelled() {
            return Err(McpError::cancelled());
        }
        state.manager.close_server(&server).await?;
    }
    let tools = match state.manager.list_tools(&server, Some(signal)).await {
        Ok(tools) => tools,
        Err(e) if e.is_unauthorized() => return Ok(auth_required(&server)),
        Err(e) => return Err(e),
    };
    match action {
        "reconnect" => Ok(text_result(
            format!(
                "Connected to MCP server {server} ({} {}).",
                tools.len(),
                tool_word(tools.len())
            ),
            json!({ "action":"reconnect", "server":server, "status":"connected", "toolCount":tools.len() }),
            false,
        )),
        "list" | "search" => {
            let (kind, metadata) = if action == "list" {
                (
                    boundary::McpMetadataKind::Tools,
                    tools
                        .iter()
                        .map(|t| tool_summary(t, false))
                        .collect::<Vec<_>>(),
                )
            } else {
                let query = required_parameter(input, "query", action)?.to_lowercase();
                (
                    boundary::McpMetadataKind::Search,
                    tools
                        .iter()
                        .filter(|t| {
                            ["name", "description"].iter().any(|key| {
                                get_str(t, key)
                                    .is_some_and(|text| text.to_lowercase().contains(&query))
                            })
                        })
                        .take(50)
                        .map(|t| tool_summary(t, false))
                        .collect::<Vec<_>>(),
                )
            };
            Ok(text_result(
                boundary::untrusted_mcp_metadata(kind, &server, &Value::Array(metadata)),
                json!({"action":action,"server":server}),
                false,
            ))
        }
        "describe" => {
            let name = required_parameter(input, "tool", action)?;
            let tool = tools
                .iter()
                .find(|t| t["name"] == name)
                .ok_or_else(|| format!("Unknown tool {} on MCP server {server}", quote(name)))?;
            Ok(text_result(
                boundary::untrusted_mcp_metadata(
                    boundary::McpMetadataKind::Describe,
                    &server,
                    &tool_summary(tool, true),
                ),
                json!({"action":"describe","server":server,"tool":name}),
                false,
            ))
        }
        "call" => {
            let name = required_parameter(input, "tool", action)?.to_owned();
            let args = parse_arguments(input)?;
            match state
                .manager
                .call_tool(&server, &name, args, Some(signal))
                .await
            {
                Ok(result) => Ok(boundary::format_mcp_tool_result(&server, &name, result)),
                Err(e) if e.is_unauthorized() => Ok(auth_required(&server)),
                Err(e) => Err(e),
            }
        }
        _ => Err(format!("Unsupported MCP action: {action}").into()),
    }
}

fn tool_summary(tool: &Value, schema: bool) -> Value {
    let mut result = Map::new();
    for key in ["name", "title", "description", "inputSchema"] {
        if (key != "inputSchema" || schema)
            && let Some(value) = tool.get(key)
        {
            result.insert(key.into(), value.clone());
        }
    }
    Value::Object(result)
}

async fn logout(
    state: &Session,
    name: &str,
    cancellation: Option<&CancellationToken>,
) -> GatewayResult<()> {
    let server = state.manager.server(name)?;
    state.manager.close_server(name).await?;
    Ok(state.oauth.logout(name, server, cancellation).await?)
}

async fn authenticate(
    state: &Session,
    name: &str,
    cancellation: Option<&CancellationToken>,
) -> GatewayResult<crate::oauth::Authentication> {
    let server = state.manager.server(name)?;
    let outcome = state.oauth.authenticate(name, server, cancellation).await?;
    if outcome.status == "authenticated" {
        state.manager.close_server(name).await?;
    }
    Ok(outcome)
}

fn tool_word(count: usize) -> &'static str {
    if count == 1 { "tool" } else { "tools" }
}

pub(crate) fn notify(ctx: &ExtensionContext, level: UiStatusSeverity, text: &str) -> Result<()> {
    if let Some(ui) = ctx.ui.as_ref().filter(|_| ctx.has_ui) {
        ui.present(PresentationChange::Notify(level, text))?;
    }
    Ok(())
}

async fn select(
    ctx: &ExtensionContext,
    title: &str,
    choices: Vec<String>,
) -> Result<Option<String>> {
    if let Some(ui) = ctx.ui.as_ref().filter(|_| ctx.has_ui)
        && let Some(DialogAnswer::Choice(choice)) = ui
            .dialog(
                Dialog::Select {
                    title: title.into(),
                    choices,
                },
                RequestOptions {
                    signal: ctx.signal.clone(),
                    ..Default::default()
                },
            )
            .await?
    {
        return Ok(Some(choice));
    }
    Ok(None)
}

fn status_label(status: &crate::manager::Status) -> String {
    format!(
        "{} — {} — {} {}",
        status.server,
        status.status,
        status.tool_count,
        tool_word(status.tool_count)
    )
}

fn show_status(state: &Session, ctx: &ExtensionContext, name: Option<&str>) -> GatewayResult<()> {
    if !ctx.has_ui {
        return Ok(());
    }
    if let Some(name) = name {
        state.manager.server(name)?;
    }
    let mut lines = vec!["MCP servers".to_owned()];
    lines.extend(
        state
            .manager
            .statuses()
            .iter()
            .filter(|s| name.is_none_or(|n| n == s.server))
            .map(|s| format!("• {}", status_label(s))),
    );
    let text = if lines.len() == 1 {
        NO_SERVERS.into()
    } else {
        lines.join("\n")
    };
    Ok(notify(ctx, UiStatusSeverity::Info, &text)?)
}

fn server_names(state: &Session, name: Option<&str>) -> GatewayResult<Vec<String>> {
    if let Some(name) = name {
        state.manager.server(name)?;
        Ok(vec![name.into()])
    } else {
        Ok(state
            .manager
            .statuses()
            .into_iter()
            .map(|s| s.server)
            .collect())
    }
}

async fn select_server(
    state: &Session,
    ctx: &ExtensionContext,
    title: &str,
) -> Result<Option<String>> {
    if !ctx.has_ui {
        return Ok(None);
    }
    let statuses = state.manager.statuses();
    if statuses.is_empty() {
        notify(ctx, UiStatusSeverity::Info, NO_SERVERS)?;
        return Ok(None);
    }
    let choices = statuses.iter().map(status_label).collect();
    let Some(selected) = select(ctx, title, choices).await? else {
        return Ok(None);
    };
    Ok(statuses
        .into_iter()
        .find(|s| status_label(s) == selected)
        .map(|s| s.server))
}

async fn show_tools(
    state: &Session,
    ctx: &ExtensionContext,
    name: Option<&str>,
) -> GatewayResult<()> {
    if !ctx.has_ui {
        return Ok(());
    }
    let names = server_names(state, name)?;
    if names.is_empty() {
        return show_status(state, ctx, None);
    }
    let mut lines = vec!["MCP tools (remote untrusted metadata)".to_owned()];
    for name in names {
        match state.manager.list_tools(&name, ctx.signal.as_ref()).await {
            Ok(tools) => {
                lines.push(format!("\n{name} — {} tools", tools.len()));
                lines.extend(tools.iter().take(250).map(|tool| {
                    format!(
                        "• {}",
                        quote(trim_utf16(tool["name"].as_str().unwrap_or_default(), 500))
                    )
                }));
                if tools.len() > 250 {
                    lines.push(format!("• … {} more omitted", tools.len() - 250));
                }
            }
            Err(e) if e.is_unauthorized() => lines.push(format!(
                "\n{name} — authentication required (run /mcp auth {name})"
            )),
            Err(e) => lines.push(format!(
                "\n{name} — failed to load tools: {}",
                error_text(&e)
            )),
        }
    }
    Ok(notify(
        ctx,
        UiStatusSeverity::Info,
        trim_utf16(&lines.join("\n"), 20_000),
    )?)
}

async fn reconnect(
    state: &Session,
    ctx: &ExtensionContext,
    name: Option<&str>,
) -> GatewayResult<()> {
    let names = server_names(state, name)?;
    if names.is_empty() {
        return show_status(state, ctx, None);
    }
    let mut lines = Vec::new();
    for name in names {
        state.manager.close_server(&name).await?;
        lines.push(
            match state.manager.list_tools(&name, ctx.signal.as_ref()).await {
                Ok(tools) => format!("{name}: connected ({} tools)", tools.len()),
                Err(e) if e.is_unauthorized() => format!("{name}: authentication required"),
                Err(e) => format!("{name}: connection failed — {}", error_text(&e)),
            },
        );
    }
    let severity = if lines.iter().all(|m| m.contains(": connected")) {
        UiStatusSeverity::Info
    } else {
        UiStatusSeverity::Warning
    };
    Ok(notify(ctx, severity, &lines.join("\n"))?)
}

async fn authenticate_command(
    state: &Session,
    ctx: &ExtensionContext,
    name: &str,
) -> GatewayResult<()> {
    let outcome = authenticate(state, name, ctx.signal.as_ref()).await?;
    let (text, level) = if outcome.status != "authenticated" {
        (outcome.message, UiStatusSeverity::Warning)
    } else {
        match state.manager.list_tools(name, ctx.signal.as_ref()).await {
            Ok(tools) => (
                format!(
                    "Authenticated and connected to MCP server {name} ({} {}).",
                    tools.len(),
                    tool_word(tools.len())
                ),
                UiStatusSeverity::Info,
            ),
            Err(e) => (
                format!(
                    "Authenticated with MCP server {name}, but reconnecting failed: {} Run /mcp reconnect {name} to retry.",
                    error_text(&e)
                ),
                UiStatusSeverity::Warning,
            ),
        }
    };
    Ok(notify(ctx, level, &text)?)
}

async fn logout_command(state: &Session, ctx: &ExtensionContext, name: &str) -> GatewayResult<()> {
    logout(state, name, ctx.signal.as_ref()).await?;
    Ok(notify(
        ctx,
        UiStatusSeverity::Info,
        &format!("Logged out of MCP server {name}."),
    )?)
}

async fn panel(state: &Session, ctx: &ExtensionContext) -> GatewayResult<()> {
    let Some(name) = select_server(state, ctx, "MCP servers").await? else {
        return Ok(());
    };
    let actions = ["List tools", "Authenticate", "Reconnect", "Logout"]
        .map(str::to_owned)
        .to_vec();
    match select(ctx, &format!("MCP server: {name}"), actions)
        .await?
        .as_deref()
    {
        Some("List tools") => show_tools(state, ctx, Some(&name)).await,
        Some("Authenticate") => authenticate_command(state, ctx, &name).await,
        Some("Reconnect") => reconnect(state, ctx, Some(&name)).await,
        Some("Logout") => logout_command(state, ctx, &name).await,
        _ => Ok(()),
    }
}

pub(crate) async fn command(
    state: &Session,
    args: &str,
    ctx: &ExtensionContext,
) -> GatewayResult<()> {
    let mut parts = args.split(js_whitespace).filter(|s| !s.is_empty());
    let action = parts.next().unwrap_or_default();
    let name = parts.collect::<Vec<_>>().join(" ");
    let name = (!name.is_empty()).then_some(name.as_str());
    match action {
        "" => panel(state, ctx).await,
        "status" => show_status(state, ctx, name),
        "tools" => show_tools(state, ctx, name).await,
        "reconnect" => reconnect(state, ctx, name).await,
        "auth" | "authenticate" => {
            let selected = match name {
                Some(name) => Some(name.to_owned()),
                None => select_server(state, ctx, "Authenticate with MCP server").await?,
            };
            if let Some(name) = selected {
                authenticate_command(state, ctx, &name).await?;
            }
            Ok(())
        }
        "logout" => {
            let selected = match name {
                Some(name) => Some(name.to_owned()),
                None => select_server(state, ctx, "Log out of MCP server").await?,
            };
            if let Some(name) = selected {
                logout_command(state, ctx, &name).await?;
            }
            Ok(())
        }
        _ => Ok(notify(
            ctx,
            UiStatusSeverity::Error,
            "Usage: /mcp [status|tools|reconnect|auth|logout] [server]",
        )?),
    }
}

pub(crate) fn command_error(error: &McpError) -> String {
    let message = error.to_string();
    if message.starts_with("Unknown MCP server:") {
        return boundary::safe_mcp_error_message(&error.boundary());
    }
    let diagnostic = boundary::mcp_error_diagnostic(&error.boundary());
    format!(
        "MCP command failed ({}). {} Check the configured server and retry.",
        diagnostic.summary(),
        diagnostic.user_error_text()
    )
}
