#[cfg(unix)]
mod unix {
    use std::{collections::HashSet, io::IsTerminal, path::PathBuf, time::Duration};

    use felan_client::{Error, reducer::SessionStatus};
    use felan_protocol::Operation;
    use serde_json::{Value, json};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixStream,
        sync::watch,
        time::timeout,
    };

    use crate::controller::{Result, SessionEntry, TuiSessionController, now_ms, rows, string};

    #[derive(Default)]
    pub(crate) struct ExecutionReports {
        requested: Option<(String, String)>,
        loading: bool,
        records: Option<(String, Vec<Value>)>,
    }

    impl ExecutionReports {
        pub(crate) fn update(
            &mut self,
            controller: &TuiSessionController,
            pane: &HerdrPane,
            prompts: &[Value],
        ) -> Option<String> {
            let supports_list = controller.supports(Operation::ExecutionsList);
            controller.with_attachment(|attachment| {
                let Some(snapshot) = attachment.and_then(|a| a.state.snapshot.as_ref()) else {
                    pane.detach();
                    return None;
                };
                let session = string(&snapshot["session"]);
                let generation = string(&snapshot["executionsGeneration"]);
                let can_list = attachment.is_some_and(|a| a.state.status == SessionStatus::Live)
                    && supports_list;
                let records = self.records.as_ref().filter(|(id, _)| id == session);
                if records.is_some() || !can_list {
                    pane.update(
                        snapshot,
                        controller.session_entry(),
                        prompts,
                        records.map_or(&[], |(_, records)| records.as_slice()),
                    );
                }
                if !can_list
                    || self.loading
                    || self
                        .requested
                        .as_ref()
                        .is_some_and(|(id, value)| id == session && value == generation)
                {
                    return None;
                }
                self.requested = Some((session.into(), generation.into()));
                self.loading = true;
                Some(session.into())
            })
        }

        pub(crate) fn complete(&mut self, session: String, result: Result<Vec<Value>>) {
            self.loading = false;
            match result {
                Ok(records) => self.records = Some((session, records)),
                Err(_) if self.records.as_ref().is_none_or(|(id, _)| *id != session) => {
                    self.records = Some((session, Vec::new()));
                }
                Err(_) => (),
            }
        }
    }

    pub(crate) async fn list_executions(
        controller: &TuiSessionController,
        session: &str,
    ) -> Result<Vec<Value>> {
        let mut records = Vec::new();
        let mut cursors = HashSet::new();
        let mut params = json!({"includeDescendants":true,"limit":100});
        loop {
            let reply = controller
                .request(Operation::ExecutionsList, params, Some(session.into()))
                .await?;
            records.extend_from_slice(rows(&reply["result"]["items"]));
            let Some(cursor) = reply["result"]["nextCursor"].as_str() else {
                return Ok(records);
            };
            if records.len() > 4096 || !cursors.insert(cursor.to_owned()) {
                return Err(Error::new(
                    "unavailable",
                    "Execution catalog did not advance.",
                ));
            }
            params = json!({"includeDescendants":true,"limit":100,"cursor":cursor});
        }
    }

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
            let state = pane_state(snapshot, waiting.is_some(), executions);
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

        fn detach(&self) {
            self.changes.send_if_modified(|previous| {
                let Some(status) = previous.as_mut().filter(|status| status.state != "idle") else {
                    return false;
                };
                status.state = "idle";
                status.message = None;
                true
            });
        }
    }

    fn pane_state(snapshot: &Value, waiting: bool, executions: &[Value]) -> &'static str {
        if waiting {
            return "blocked";
        }
        let working = matches!(
            snapshot["run"]["state"].as_str(),
            Some("running" | "waiting" | "cancelling")
        ) || executions.iter().any(|row| {
            matches!(row["state"].as_str(), Some("queued" | "running"))
                || row["parent"] == snapshot["session"] && row["completionPending"] == true
        });
        if working { "working" } else { "idle" }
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

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn pane_stays_working_until_descendants_finish_and_direct_completions_are_consumed() {
            let root = json!({"session":"root","run":{"state":"idle"}});
            for (parent, state, pending, expected) in [
                ("child", "queued", false, "working"),
                ("child", "running", false, "working"),
                ("child", "completed", true, "idle"),
                ("root", "completed", true, "working"),
                ("root", "completed", false, "idle"),
            ] {
                let row = json!({"parent":parent,"state":state,"completionPending":pending});
                assert_eq!(
                    pane_state(&root, false, &[row]),
                    expected,
                    "apps/felan/src/tui/herdr.ts:106-116, parent {parent}, state {state}, pending {pending}"
                );
            }
        }
    }
}

#[cfg(unix)]
pub use unix::HerdrPane;
#[cfg(unix)]
pub(crate) use unix::{ExecutionReports, list_executions};
