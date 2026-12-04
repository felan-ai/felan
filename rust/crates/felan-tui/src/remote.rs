use felan_protocol::Operation;
use serde_json::json;

use crate::controller::{Result, TuiSessionController, rows, string};

pub const USAGE: &str =
    "Usage: /remote [status|on|off|login [apiUrl]|logout|share all|on-request|open [name]|close]";
pub const COMPLETIONS: &[&str] = &[
    "status",
    "on",
    "off",
    "login",
    "logout",
    "share all",
    "share on-request",
    "open",
    "close",
];

pub fn history_input(text: &str) -> &str {
    let mut words = text
        .split(|ch: char| felan_tui_core::utils::is_whitespace_char(ch.encode_utf8(&mut [0; 4])))
        .filter(|word| !word.is_empty());
    if words.next() == Some("/remote") && words.next() == Some("login") {
        "/remote login"
    } else {
        text
    }
}

pub async fn submit(controller: &TuiSessionController, argument: &str) -> Result<bool> {
    if !controller.client.capabilities().is_some_and(|hello| {
        [
            Operation::RemoteStatus,
            Operation::RemoteConfigure,
            Operation::SessionRemote,
        ]
        .iter()
        .all(|op| hello.operations.iter().any(|name| name == op.as_str()))
    }) {
        controller.set_notice("Remote sessions are not available from this daemon");
        return Ok(false);
    }
    let (action, rest) = argument
        .trim()
        .split_once(char::is_whitespace)
        .map_or((argument.trim(), ""), |(action, rest)| {
            (action, rest.trim_start())
        });
    let (op, params, session, notice) = match action {
        "" | "status" => (Operation::RemoteStatus, json!({}), None, ""),
        "on" | "off" => (
            Operation::SessionRemote,
            json!({"shared":action == "on"}),
            controller.session_id(),
            if action == "on" {
                "Sharing this session with Felan."
            } else {
                "Stopped sharing this session with Felan."
            },
        ),
        "logout" => (
            Operation::RemoteConfigure,
            json!({"action":"logout"}),
            None,
            "Logged out of Felan. Already shared history stays on Felan.",
        ),
        "share" if matches!(rest, "all" | "on-request") => (
            Operation::RemoteConfigure,
            json!({"action":"share", "share":rest}),
            None,
            if rest == "all" {
                "Sharing all sessions with Felan"
            } else {
                "Sharing sessions on request. Use /remote on to share a session."
            },
        ),
        "open" | "close" => {
            let cwd =
                controller.with_snapshot(|s| s.and_then(|s| s["cwd"].as_str()).map(str::to_owned));
            let Some(cwd) = cwd else {
                controller.set_notice("Session is not ready.");
                return Ok(false);
            };
            if action == "open" {
                let mut params = json!({"action":"open_project", "path":cwd});
                if !rest.is_empty() {
                    params["name"] = json!(rest);
                }
                (
                    Operation::RemoteConfigure,
                    params,
                    None,
                    "Opened this directory as a remote project on Felan.",
                )
            } else {
                let reply = controller
                    .perform(Operation::RemoteStatus, json!({}), None)
                    .await?;
                let Some(project) = rows(&reply["result"]["projects"])
                    .iter()
                    .find(|row| row["path"] == cwd)
                else {
                    controller.set_notice("No remote project is open for this directory.");
                    return Ok(false);
                };
                (
                    Operation::RemoteConfigure,
                    json!({"action":"close_project", "id":project["id"]}),
                    None,
                    "Closed the remote project for this directory.",
                )
            }
        }
        _ => {
            controller.set_notice(USAGE);
            return Ok(false);
        }
    };
    let reply = controller.perform(op, params, session).await?;
    if notice.is_empty() {
        controller.set_notice(string(&reply["result"]["state"]));
    } else {
        controller.set_notice(notice);
    }
    Ok(true)
}
