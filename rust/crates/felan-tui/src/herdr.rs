#[cfg(unix)]
mod unix {
    use std::{io::IsTerminal, path::PathBuf, time::Duration};

    use serde_json::{Value, json};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixStream,
        sync::watch,
        time::timeout,
    };

    use crate::controller::{SessionEntry, now_ms, string};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Status {
        session: String,
        entry: &'static str,
        state: &'static str,
        message: Option<String>,
    }

    pub struct HerdrPane {
        changes: watch::Sender<Option<Status>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl HerdrPane {
        pub fn from_env() -> Option<Self> {
            if !std::io::stdin().is_terminal()
                || !std::io::stdout().is_terminal()
                || std::env::var("HERDR_ENV").ok().as_deref() != Some("1")
            {
                return None;
            }
            let pane = std::env::var("HERDR_PANE_ID")
                .ok()
                .filter(|id| !id.is_empty())?;
            let endpoint = PathBuf::from(std::env::var_os("HERDR_SOCKET_PATH")?);
            let (changes, mut incoming) = watch::channel::<Option<Status>>(None);
            let task = tokio::spawn(async move {
                let mut last_session = None;
                let mut sequence = (now_ms() as u64) * 1000;
                while incoming.changed().await.is_ok() {
                    let Some(status) = incoming.borrow_and_update().clone() else {
                        continue;
                    };
                    if last_session.as_ref() != Some(&status.session) {
                        let entry = if last_session.is_none() {
                            "startup"
                        } else {
                            status.entry
                        };
                        sequence += 1;
                        deliver(
                            &endpoint,
                            sequence,
                            &pane,
                            &status,
                            "pane.report_agent_session",
                            json!({"session_start_source":entry}),
                        )
                        .await;
                        last_session = Some(status.session.clone());
                    }
                    sequence += 1;
                    let mut extra = json!({"state":status.state});
                    if let Some(message) = &status.message {
                        extra["message"] = json!(message);
                    }
                    deliver(
                        &endpoint,
                        sequence,
                        &pane,
                        &status,
                        "pane.report_agent",
                        extra,
                    )
                    .await;
                }
            });
            Some(Self { changes, task })
        }

        pub fn update(
            &self,
            snapshot: &Value,
            entry: SessionEntry,
            prompts: &[Value],
            executions: &[Value],
        ) {
            let session = string(&snapshot["session"]);
            if session.is_empty() {
                return;
            }
            let waiting = prompts.iter().find(|item| {
                matches!(item["state"].as_str(), Some("waiting" | "deferred"))
                    && (item["scope"]["kind"] == "session"
                        || item["scope"]["recipient"].is_string())
            });
            let message = waiting.and_then(|item| {
                let request = &item["request"];
                match request["kind"].as_str() {
                    Some("form") => request["form"]["title"].as_str().map(str::to_owned),
                    Some("tool_approval") => {
                        Some(format!("Approve {}", string(&request["toolName"])))
                    }
                    Some("dependency") => request["message"].as_str().map(str::to_owned),
                    _ => request["title"].as_str().map(str::to_owned),
                }
            });
            let working = matches!(
                snapshot["run"]["state"].as_str(),
                Some("running" | "waiting" | "cancelling")
            ) || executions.iter().any(|row| {
                matches!(row["state"].as_str(), Some("queued" | "running"))
                    || row["parent"] == session && row["completionPending"] == true
            });
            let state = if waiting.is_some() {
                "blocked"
            } else if working {
                "working"
            } else {
                "idle"
            };
            let entry = match entry {
                SessionEntry::New => "new",
                SessionEntry::Resume => "resume",
                SessionEntry::Fork => "fork",
            };
            let status = Some(Status {
                session: session.into(),
                state,
                entry,
                message,
            });
            self.changes.send_if_modified(|previous| {
                if previous == &status {
                    return false;
                }
                *previous = status;
                true
            });
        }
    }

    impl Drop for HerdrPane {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn deliver(
        endpoint: &PathBuf,
        seq: u64,
        pane: &str,
        status: &Status,
        method: &str,
        extra: Value,
    ) {
        let mut params = json!({"pane_id":pane,"source":"herdr:felan","agent":"felan"});
        if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            params.extend(extra.clone());
        }
        params["seq"] = json!(seq);
        params["agent_session_id"] = json!(status.session);
        let request = json!({"id":format!("herdr:felan:{seq}"),"method":method,"params":params});
        let line = felan_json::to_string(&request);
        for ms in [500, 1500] {
            let attempt = timeout(Duration::from_millis(ms), async {
                let mut socket = UnixStream::connect(endpoint).await?;
                socket.write_all(line.as_bytes()).await?;
                socket.write_all(b"\n").await?;
                socket.read(&mut [0]).await
            })
            .await;
            if matches!(attempt, Ok(Ok(1))) {
                break;
            }
        }
    }
}

#[cfg(unix)]
pub use unix::HerdrPane;
