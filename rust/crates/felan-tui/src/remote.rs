use std::{sync::Arc, time::Duration};

use felan_client::Error;
use felan_protocol::{Operation, RemoteStatus, RemoteStatusPairing, RemoteStatusState};
use felan_tui_dialogs::dialogs::DialogOptions;
use felan_tui_widgets::SelectItem;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{commands::CommandContext, controller::Result, interactions::choice};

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

pub async fn submit(context: &CommandContext, argument: &str) -> Result<bool> {
    let controller = &context.screen.controller;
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
    let session = controller.session_id();
    let cwd = controller.with_snapshot(|s| s.and_then(|s| s["cwd"].as_str()).map(str::to_owned));
    run(
        context,
        argument,
        session.as_deref(),
        cwd.as_deref(),
        &context.signal,
    )
    .await
}

trait RemoteIo {
    async fn request(
        &self,
        op: Operation,
        params: Value,
        session: Option<String>,
    ) -> Result<Arc<Value>>;
    fn notice(&self, text: &str);
    async fn select(
        &self,
        title: &str,
        choices: &[SelectItem],
        signal: &CancellationToken,
    ) -> Result<Option<String>>;
    async fn open(&self, url: &str);
}

impl RemoteIo for CommandContext {
    async fn request(
        &self,
        op: Operation,
        params: Value,
        session: Option<String>,
    ) -> Result<Arc<Value>> {
        self.screen.controller.perform(op, params, session).await
    }
    fn notice(&self, text: &str) {
        self.screen.controller.set_notice(text);
    }
    async fn select(
        &self,
        title: &str,
        choices: &[SelectItem],
        signal: &CancellationToken,
    ) -> Result<Option<String>> {
        self.screen
            .dialogs
            .select(title, choices, DialogOptions::default(), signal)
            .await
    }
    async fn open(&self, url: &str) {
        let _ = crate::browser::open_in_browser(url).await;
    }
}

async fn run(
    io: &impl RemoteIo,
    argument: &str,
    session: Option<&str>,
    cwd: Option<&str>,
    signal: &CancellationToken,
) -> Result<bool> {
    let whitespace =
        |ch: char| felan_tui_core::utils::is_whitespace_char(ch.encode_utf8(&mut [0; 4]));
    let argument = argument.trim_matches(whitespace);
    let (action, rest) = argument
        .split_once(whitespace)
        .map_or((argument, ""), |(action, rest)| {
            (action, rest.trim_start_matches(whitespace))
        });
    if !rest.is_empty() && !matches!(action, "login" | "share" | "open") {
        io.notice(USAGE);
        return Ok(false);
    }
    let require_session = || {
        session.ok_or_else(|| {
            Error::new(
                "not_found",
                "No session is attached. Use /new or /sessions.",
            )
        })
    };
    let (params, notice) = match action {
        "" | "status" => {
            let status = remote_status(io).await?;
            let (title, items) = status_dialog(&status);
            io.select(&title, &items, signal).await?;
            return Ok(true);
        }
        "on" | "off" => {
            let session = require_session()?;
            let sharing = action == "on";
            let configured = !sharing || remote_status(io).await?.configured;
            io.request(
                Operation::SessionRemote,
                json!({"shared":sharing}),
                Some(session.into()),
            )
            .await?;
            io.notice(if !sharing {
                "Stopped sharing this session. Already shared history stays on Felan."
            } else if configured {
                "Sharing this session with Felan"
            } else {
                "Sharing this session with Felan. Sharing starts after /remote login."
            });
            return Ok(true);
        }
        "login" => {
            let mut params = json!({"action":"login"});
            if !rest.is_empty() {
                if !valid_api_url(rest) {
                    io.notice("Usage: /remote login [http(s)://apiUrl]");
                    return Ok(false);
                }
                params["apiUrl"] = json!(rest);
            }
            let status = configure(io, params).await?;
            if let Some(pairing) = status.pairing {
                return await_pairing(io, &pairing, signal).await;
            }
            io.notice(&status_notice("Felan login saved", &status));
            return Ok(true);
        }
        "logout" => (
            json!({"action":"logout"}),
            "Logged out of Felan. Already shared history stays on Felan.",
        ),
        "share" if matches!(rest, "all" | "on-request") => (
            json!({"action":"share", "share":rest}),
            if rest == "all" {
                "Sharing all sessions with Felan"
            } else {
                "Sharing sessions on request. Use /remote on to share a session."
            },
        ),
        "open" | "close" => {
            require_session()?;
            let cwd = cwd
                .filter(|cwd| !cwd.is_empty())
                .ok_or_else(|| Error::new("not_found", "Session is not ready."))?;
            if action == "open" {
                let mut params = json!({"action":"open_project", "path":cwd});
                if !rest.is_empty() {
                    params["name"] = json!(rest);
                }
                (
                    params,
                    "Opened this directory as a remote project on Felan.",
                )
            } else {
                let status = remote_status(io).await?;
                let Some(project) = status.projects.iter().find(|row| row.path == cwd) else {
                    io.notice("No remote project is open for this directory.");
                    return Ok(false);
                };
                (
                    json!({"action":"close_project", "id":project.id}),
                    "Closed the remote project for this directory.",
                )
            }
        }
        _ => {
            io.notice(USAGE);
            return Ok(false);
        }
    };
    let status = configure(io, params).await?;
    io.notice(&status_notice(notice, &status));
    Ok(true)
}

fn valid_api_url(value: &str) -> bool {
    !value.contains("fln_pat_")
        && !value.chars().any(|ch| {
            ch == '\\'
                || ch.is_control()
                || felan_tui_core::utils::is_whitespace_char(ch.encode_utf8(&mut [0; 4]))
        })
        && url::Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none_or(str::is_empty)
        })
}

async fn remote_status(io: &impl RemoteIo) -> Result<RemoteStatus> {
    read_status(io.request(Operation::RemoteStatus, json!({}), None).await?)
}

async fn configure(io: &impl RemoteIo, params: Value) -> Result<RemoteStatus> {
    read_status(io.request(Operation::RemoteConfigure, params, None).await?)
}

fn read_status(reply: Arc<Value>) -> Result<RemoteStatus> {
    serde_json::from_value(reply["result"].clone())
        .map_err(|error| Error::new("invalid_response", error.to_string()))
}

async fn await_pairing(
    io: &impl RemoteIo,
    pairing: &RemoteStatusPairing,
    signal: &CancellationToken,
) -> Result<bool> {
    use tokio::time::{Instant, MissedTickBehavior, interval_at};

    let title = format!(
        "Approve this machine on Felan\n\nCode: {}\nOpen: {}",
        pairing.user_code, pairing.verification_uri_complete
    );
    let items = [choice("cancel", "Cancel pairing", None)];
    let dismiss = signal.child_token();
    let prompt = io.select(&title, &items, &dismiss);
    tokio::pin!(prompt);
    let period = Duration::from_secs(2);
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let poll = async {
        loop {
            ticks.tick().await;
            let status = remote_status(io).await?;
            if status.pairing.is_none() && status.state != RemoteStatusState::Connecting {
                return Ok::<_, Error>(status);
            }
        }
    };
    let wait = async {
        tokio::select! {
            biased;
            result = &mut prompt => result.map(|_| None),
            result = poll => {
                dismiss.cancel();
                prompt.await?;
                if result.is_err() {
                    io.notice("Felan login status is unavailable. Run /remote status to check it.");
                }
                Ok(Some(result))
            }
        }
    };
    let (status, ()) = tokio::join!(biased; wait, io.open(&pairing.verification_uri_complete));
    if signal.is_cancelled() {
        return Ok(false);
    }
    let Some(status) = status? else {
        let status = configure(io, json!({"action":"cancel_pairing"})).await?;
        let notice = if status
            .message
            .as_deref()
            .is_some_and(|message| !message.is_empty())
        {
            status_notice("Felan login", &status)
        } else if status.configured {
            "Felan login cancelled · reconnecting with the existing pairing".into()
        } else {
            "Felan login cancelled.".into()
        };
        io.notice(&notice);
        return Ok(false);
    };
    let Ok(status) = status else { return Ok(false) };
    let (notice, accepted) = match status.state {
        RemoteStatusState::Stopped => (status_notice("Felan login not completed", &status), false),
        RemoteStatusState::Connected => ("Felan login saved · this machine is paired".into(), true),
        _ => (status_notice("Felan login saved", &status), true),
    };
    io.notice(&notice);
    Ok(accepted)
}

fn status_notice(notice: &str, status: &RemoteStatus) -> String {
    if let Some(message) = status
        .message
        .as_deref()
        .filter(|message| !message.is_empty())
    {
        format!("{notice} · {message}")
    } else if let Some(reason) = status.reason {
        format!("{notice} · {}: {}", status.state.as_str(), reason.as_str())
    } else if !status.configured && status.share.as_str() == "all" {
        format!("{notice}. Sharing starts after /remote login.")
    } else {
        notice.to_owned()
    }
}

fn status_dialog(status: &RemoteStatus) -> (String, Vec<SelectItem>) {
    let mut title = format!("Remote {}", status.state.as_str());
    if let Some(reason) = status.reason {
        title.push_str(&format!(" · {}", reason.as_str()));
    }
    let mut items = Vec::new();
    if let Some(message) = status
        .message
        .as_deref()
        .filter(|message| !message.is_empty())
    {
        items.push(choice("message", message, None));
    }
    let host = status.host.as_ref().map_or_else(
        || "not registered".into(),
        |host| host.id.chars().take(8).collect::<String>(),
    );
    let paired = if status.configured {
        "paired"
    } else {
        "not paired"
    };
    items.push(choice("host", &format!("Host: {host} · {paired}"), None));
    items.push(choice(
        "share",
        &format!("Share: {}", status.share.as_str()),
        None,
    ));
    items.push(choice(
        "summary",
        &format!(
            "{} pending events · {} shared sessions",
            status.pending, status.sessions
        ),
        None,
    ));
    for project in &status.projects {
        items.push(choice(
            &project.id,
            &format!("Project: {} · {}", project.name, project.path),
            None,
        ));
    }
    if status.projects.is_empty() {
        items.push(choice("projects", "No remote projects open", None));
    }
    items.push(choice("api", &format!("API: {}", status.api_url), None));
    if let Some(supported) = &status.supported {
        let versions = |numbers: &[u64]| {
            numbers
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        items.push(choice(
            "supported",
            &format!(
                "Supported protocol: {} · row schema: {}",
                versions(&supported.protocol),
                versions(&supported.row_schema_version)
            ),
            None,
        ));
    }
    (title, items)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::VecDeque};

    use super::*;

    struct Fixture {
        responses: RefCell<VecDeque<Value>>,
        events: RefCell<Vec<Value>>,
        approve: bool,
    }

    impl RemoteIo for Fixture {
        async fn request(
            &self,
            op: Operation,
            params: Value,
            session: Option<String>,
        ) -> Result<Arc<Value>> {
            self.events
                .borrow_mut()
                .push(json!(["request", op.as_str(), params, session]));
            Ok(Arc::new(
                json!({"result": self.responses.borrow_mut().pop_front().unwrap()}),
            ))
        }
        fn notice(&self, text: &str) {
            self.events.borrow_mut().push(json!(["notice", text]));
        }
        async fn select(
            &self,
            title: &str,
            choices: &[SelectItem],
            signal: &CancellationToken,
        ) -> Result<Option<String>> {
            let items = choices
                .iter()
                .map(|item| json!({"value":item.value,"label":item.label}))
                .collect::<Vec<_>>();
            self.events
                .borrow_mut()
                .push(json!(["select", title, items]));
            if self.approve {
                signal.cancelled().await;
            }
            Ok(None)
        }
        async fn open(&self, url: &str) {
            self.events.borrow_mut().push(json!(["open", url]));
        }
    }

    #[tokio::test]
    async fn remote_commands_match_original() {
        let recorded = felan_json::parse(include_str!("../cases/mounts.json")).unwrap();
        let cases = recorded["remote"].as_array().unwrap();
        for case in cases {
            let fixture = Fixture {
                responses: RefCell::new(
                    case["responses"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .cloned()
                        .collect(),
                ),
                events: RefCell::default(),
                approve: case["approve"] == true,
            };
            let argument = case["argument"].as_str().unwrap();
            let accepted = run(
                &fixture,
                argument,
                Some("session"),
                Some("/fixture"),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(json!(accepted), case["accepted"], "{argument}");
            assert_eq!(
                json!(fixture.events.into_inner()),
                case["events"],
                "{argument}"
            );
            assert!(fixture.responses.into_inner().is_empty(), "{argument}");
        }
        println!("{} remote command cases matched", cases.len());
    }
}
