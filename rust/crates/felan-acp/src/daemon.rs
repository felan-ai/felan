use std::{collections::HashSet, sync::Arc, time::Duration};

use felan_client::{ConnectionStatus, RequestOptions, SessionClient, reducer::SessionStatus};
use felan_protocol::{Operation, limits::PAGE_ENTRIES, wire};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;

use crate::{
    rpc::{RpcError, items, text},
    updates::sanitize_error,
};

pub(crate) async fn request(
    client: &SessionClient,
    op: Operation,
    params: Value,
    session: Option<&str>,
) -> Result<Arc<Value>, RpcError> {
    client
        .request(
            op,
            params,
            RequestOptions {
                session: session.map(str::to_owned),
                id: None,
            },
        )
        .await
        .map_err(client_error)
}

pub(crate) fn accepted(value: &Value) -> Result<&Value, RpcError> {
    if value["outcome"] == "accepted" {
        return Ok(&value["result"]);
    }
    let error = &value["error"];
    let data = json!({"code": error["code"], "outcome": value["outcome"], "retryable": error["retryable"]});
    let message = sanitize_error(text(&error["message"]));
    Err(match text(&error["code"]) {
        "auth_required" | "authentication_required" => RpcError::auth(&message, data),
        "not_found" => RpcError::resource("session"),
        "busy" | "invalid_request" | "legacy_session" => {
            RpcError::invalid_request(&message, Some(data))
        }
        _ => RpcError::internal(&message, Some(data)),
    })
}

pub(crate) fn client_error(error: felan_client::Error) -> RpcError {
    internal(&error.message)
}
pub(crate) fn internal(message: &str) -> RpcError {
    RpcError::internal(&sanitize_error(message), None)
}

pub(crate) async fn older_history(
    client: &SessionClient,
    session: &str,
    history: &Value,
) -> Result<Vec<Arc<Value>>, RpcError> {
    let mut pages = Vec::new();
    let mut cursor = history["cursor"].as_str().map(str::to_owned);
    let mut seen = HashSet::new();
    while let Some(next) = cursor.take().filter(|s| !s.is_empty()) {
        if !seen.insert(next.clone()) {
            return Err(internal("Session history cursor repeated"));
        }
        let response = request(client, Operation::SessionHistory, json!({"revision": history["revision"], "branch": history["branch"], "cursor": next, "limit": PAGE_ENTRIES}), Some(session)).await?;
        let page = accepted(&response)?;
        if page["revision"] != history["revision"] || page["branch"] != history["branch"] {
            return Err(internal(
                "Session changed while loading history; retry the attachment",
            ));
        }
        cursor = page["cursor"].as_str().map(str::to_owned);
        pages.push(response);
    }
    Ok(pages)
}

pub(crate) async fn completed_history(
    client: &SessionClient,
    session: &str,
    lifetime: &CancellationToken,
) -> Result<Arc<Value>, RpcError> {
    for _ in 0..4 {
        let params = wait_snapshot(client, session, lifetime, None, |snapshot| Some(json!({"revision": snapshot["revision"], "branch": snapshot["branch"], "limit": PAGE_ENTRIES}))).await?;
        let response = request(client, Operation::SessionHistory, params, Some(session)).await?;
        if response["outcome"] != "accepted" && response["error"]["code"] == "resync_required" {
            continue;
        }
        accepted(&response)?;
        older_history(client, session, &response["result"]).await?;
        return Ok(response);
    }
    Err(internal(
        "Session changed repeatedly while reading completed history",
    ))
}

pub(crate) async fn wait_snapshot<T>(
    client: &SessionClient,
    session: &str,
    lifetime: &CancellationToken,
    run: Option<&str>,
    when: impl Fn(&Value) -> Option<T>,
) -> Result<T, RpcError> {
    let mut watch = client.subscribe();
    let mut deadline = None;
    loop {
        let unavailable = || {
            client
                .connection_error()
                .map(client_error)
                .unwrap_or_else(|| {
                    internal(if run.is_some() {
                        "Session connection is unavailable; daemon execution may still be running"
                    } else {
                        "Session recovery failed"
                    })
                })
        };
        let detached = || {
            internal(if run.is_some() {
                "Client detached; daemon execution may still be running"
            } else {
                "Client detached while waiting for session recovery"
            })
        };
        if lifetime.is_cancelled() {
            return Err(detached());
        }
        let status = client.status();
        if matches!(
            status,
            ConnectionStatus::Closed | ConnectionStatus::Blocked | ConnectionStatus::Incompatible
        ) {
            return Err(unavailable());
        }
        let (attached, result) = client.with_attachment(session, |attachment| match attachment {
            None => (false, None),
            Some(attachment) => (
                attachment.state.status != SessionStatus::Blocked,
                if status == ConnectionStatus::Ready
                    && attachment.state.status == SessionStatus::Live
                {
                    attachment.state.snapshot.as_ref().and_then(&when)
                } else {
                    None
                },
            ),
        });
        if !attached {
            return Err(unavailable());
        }
        if let Some(result) = result {
            return Ok(result);
        }
        if status != ConnectionStatus::Ready {
            deadline.get_or_insert_with(|| Instant::now() + Duration::from_secs(30));
        } else {
            deadline = None;
        }
        tokio::select! {
            () = lifetime.cancelled() => return Err(detached()),
            result = watch.changed() => if result.is_err() { return Err(unavailable()); },
            () = async { if let Some(deadline) = deadline { sleep_until(deadline).await; } else { std::future::pending::<()>().await; } } => return Err(internal("Session reconnect timed out")),
        }
    }
}

pub(crate) fn run_finished(snapshot: &Value, id: &str) -> bool {
    let run = &snapshot["run"];
    matches!(text(&run["state"]), "idle" | "interrupted")
        || run["id"].as_str().is_some_and(|run| run != id)
}

pub(crate) fn stop_reason(history: &Value) -> Result<&'static str, RpcError> {
    let Some(message) = items(&history["entries"])
        .iter()
        .rev()
        .find(|message| message["role"] == "assistant")
    else {
        return Ok("end_turn");
    };
    let Some(display) = wire::read_message_display(&message["details"])
        .map_err(|error| internal(&error.message))?
    else {
        return Ok("end_turn");
    };
    if display["kind"] != "assistant" {
        return Ok("end_turn");
    }
    match text(&display["stopReason"]) {
        "aborted" => Ok("cancelled"),
        "length" => Ok("max_tokens"),
        "error" => Err(internal(
            display["errorMessage"]
                .as_str()
                .unwrap_or("Model request failed"),
        )),
        _ => Ok("end_turn"),
    }
}
