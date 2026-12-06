use std::collections::{HashSet, VecDeque};

use felan_protocol::{Execution, Message, Operation};
use serde_json::{Value, json};

use crate::{
    ConnectionStatus, Error, RequestOptions, Result, SessionClient,
    reducer::{items, string},
};

#[path = "history_join.rs"]
pub mod history_join;
use history_join::{join_older_history, retain_live_history};

pub struct ClientAgentHost<'a> {
    client: &'a SessionClient,
    parent: &'a str,
}

impl<'a> ClientAgentHost<'a> {
    pub fn new(client: &'a SessionClient, parent: &'a str) -> Self {
        Self { client, parent }
    }

    pub async fn list(&self) -> Result<Vec<Execution>> {
        if self.client.status() != ConnectionStatus::Ready {
            return Err(unavailable("Agent connection unavailable."));
        }
        if !self
            .client
            .capabilities()
            .is_some_and(|hello| hello.operations.iter().any(|op| op == "executions.list"))
        {
            return Err(unavailable("This daemon does not support agent views."));
        }
        for _ in 0..3 {
            let generation = self.generation();
            let mut rows = Vec::new();
            let mut ids = HashSet::new();
            let mut cursors = HashSet::new();
            let mut params = json!({"limit": 100});
            loop {
                let response = self
                    .client
                    .request(Operation::ExecutionsList, params, self.options())
                    .await?;
                if response["error"]["code"] == "resync_required" {
                    break;
                }
                let page = accepted(&response, None)?;
                for row in items(&page["items"]) {
                    if rows.len() == 4096 || !ids.insert(string(&row["id"]).to_owned()) {
                        return Err(unavailable(
                            "Execution catalog exceeds its bound or repeats an identity.",
                        ));
                    }
                    rows.push(serde_json::from_value(row.clone())?);
                }
                let cursor = string(&page["nextCursor"]);
                if cursor.is_empty() {
                    if generation == self.generation() {
                        return Ok(rows);
                    }
                    break;
                }
                if !cursors.insert(cursor.to_owned()) {
                    return Err(unavailable("Execution catalog cursor did not advance."));
                }
                params = json!({"limit": 100, "cursor": cursor});
            }
        }
        Err(unavailable(
            "Agent catalog changed while loading. Open the view again to retry.",
        ))
    }

    pub async fn read(&self, id: &str) -> Result<Execution> {
        self.execution(Operation::ExecutionsRead, json!({"executionId": id}), None)
            .await
    }

    pub async fn cancel(&self, id: &str, reason: Option<&str>) -> Result<Execution> {
        let mut params = json!({"executionId": id});
        if let Some(reason) = reason {
            params["reason"] = json!(reason);
        }
        self.execution(
            Operation::ExecutionsCancel,
            params,
            Some("Stop outcome is uncertain. Reload agent state before retrying."),
        )
        .await
    }

    pub async fn steer(&self, id: &str, message: &str) -> Result<Execution> {
        self.execution(
            Operation::ExecutionsSteer,
            json!({"executionId": id, "message": message}),
            Some("Message outcome is uncertain. Reload agent state before retrying."),
        )
        .await
    }

    pub async fn load_history(&self, session: &str) -> Result<Option<Vec<Message>>> {
        let mut updates = self.client.subscribe();
        for _ in 0..3 {
            let Some((attachment, branch, revision, mut cursor, mut retained)) =
                self.client.with_attachment(session, |a| {
                    let a = a?;
                    let snapshot = a.state.snapshot.as_ref()?;
                    Some((
                        a.id.clone(),
                        snapshot["branch"].clone(),
                        snapshot["revision"].clone(),
                        snapshot["history"]["cursor"].clone(),
                        items(&snapshot["history"]["entries"]).to_vec(),
                    ))
                })
            else {
                return Ok(None);
            };
            let seam = retained
                .first()
                .and_then(|row| row["entryId"].as_str())
                .map(str::to_owned);
            let mut retained_branch = branch.clone();
            let mut retained_revision = revision.as_u64();
            let mut retain = || {
                self.client.with_attachment(session, |a| {
                    let Some(snapshot) = a
                        .filter(|a| a.id == attachment)
                        .and_then(|a| a.state.snapshot.as_ref())
                    else {
                        return false;
                    };
                    let revision = snapshot["revision"].as_u64();
                    if revision != retained_revision || snapshot["branch"] != retained_branch {
                        retain_live_history(
                            &mut retained,
                            items(&snapshot["history"]["entries"]),
                            snapshot["branch"] != retained_branch,
                        );
                        retained_revision = revision;
                        retained_branch = snapshot["branch"].clone();
                    }
                    true
                })
            };
            let mut pages = VecDeque::new();
            let mut seen = HashSet::new();
            let mut retry = false;
            while let Some(previous) = cursor.as_str().filter(|s| !s.is_empty()) {
                if !seen.insert(previous.to_owned()) {
                    return Err(unavailable("Transcript cursor did not advance."));
                }
                let request = self.client.request(
                    Operation::SessionHistory,
                    json!({"cursor": previous, "revision": revision, "branch": branch}),
                    RequestOptions {
                        session: Some(session.to_owned()),
                        id: None,
                    },
                );
                tokio::pin!(request);
                let response = loop {
                    tokio::select! {
                        response = &mut request => break response?,
                        update = updates.changed() => {
                            if update.is_err() || !retain() {
                                return Ok(None);
                            }
                        }
                    }
                };
                if response["error"]["code"] == "resync_required" {
                    retry = true;
                    break;
                }
                cursor = accepted(&response, None)?["cursor"].clone();
                pages.push_front(response);
            }
            if !retain() {
                return Ok(None);
            }
            if retry {
                continue;
            }
            let older = pages
                .iter()
                .flat_map(|response| items(&response["result"]["entries"]))
                .cloned()
                .collect();
            if join_older_history(older, &mut retained, seam.as_deref()) {
                let entries = retained
                    .into_iter()
                    .map(serde_json::from_value)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                return Ok(Some(entries));
            }
        }
        Err(unavailable(
            "Transcript changed while loading older entries. Reopen to retry.",
        ))
    }

    async fn execution(
        &self,
        operation: Operation,
        params: Value,
        on_indeterminate: Option<&str>,
    ) -> Result<Execution> {
        let response = self
            .client
            .request(operation, params, self.options())
            .await?;
        Ok(serde_json::from_value(
            accepted(&response, on_indeterminate)?.clone(),
        )?)
    }

    fn options(&self) -> RequestOptions {
        RequestOptions {
            session: Some(self.parent.into()),
            id: None,
        }
    }
    fn generation(&self) -> Option<u64> {
        self.client.with_attachment(self.parent, |a| {
            a?.state.snapshot.as_ref()?["executionsGeneration"].as_u64()
        })
    }
}

fn accepted<'a>(response: &'a Value, on_indeterminate: Option<&str>) -> Result<&'a Value> {
    if response["outcome"] == "accepted" {
        return Ok(&response["result"]);
    }
    let message = string(&response["error"]["message"]);
    Err(unavailable(if response["outcome"] == "indeterminate" {
        on_indeterminate.unwrap_or(message)
    } else {
        message
    }))
}

fn unavailable(message: &str) -> Error {
    Error::new("host_unavailable", message)
}
