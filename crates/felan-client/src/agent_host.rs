use std::collections::{HashSet, VecDeque};

use felan_protocol::{Execution, Message, Operation};
use serde_json::{Value, json};

use crate::{
    ConnectionStatus, Error, RequestOptions, Result, SessionClient,
    reducer::{items, string},
};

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
        for _ in 0..3 {
            let Some((branch, revision, mut cursor, history)) =
                self.client.with_attachment(session, |a| {
                    let snapshot = a?.state.snapshot.as_ref()?;
                    Some((
                        snapshot["branch"].clone(),
                        snapshot["revision"].clone(),
                        snapshot["history"]["cursor"].clone(),
                        snapshot["history"]["entries"].clone(),
                    ))
                })
            else {
                return Ok(None);
            };
            let mut chunks = VecDeque::from([history]);
            let mut seen = HashSet::new();
            let mut retry = false;
            while let Some(previous) = cursor.as_str().filter(|s| !s.is_empty()) {
                if !seen.insert(previous.to_owned()) {
                    return Err(unavailable("Transcript cursor did not advance."));
                }
                let response = self
                    .client
                    .request(
                        Operation::SessionHistory,
                        json!({"cursor": previous, "revision": revision, "branch": branch}),
                        RequestOptions {
                            session: Some(session.to_owned()),
                            id: None,
                        },
                    )
                    .await?;
                if response["error"]["code"] == "resync_required" {
                    retry = true;
                    break;
                }
                let page = accepted(&response, None)?;
                chunks.push_front(page["entries"].clone());
                cursor = page["cursor"].clone();
            }
            if !retry
                && self.client.with_attachment(session, |a| {
                    a.and_then(|a| a.state.snapshot.as_ref())
                        .is_some_and(|s| s["branch"] == branch)
                })
            {
                let entries = chunks
                    .into_iter()
                    .filter_map(|v| match v {
                        Value::Array(values) => Some(values),
                        _ => None,
                    })
                    .flatten()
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
