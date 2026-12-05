use std::time::Duration;

use felan_protocol::{
    CONTROL_VERSION, ControlResponse, ControlResponseState, DaemonIdentity, HostBlocked, HostMode,
    wire,
};
use serde_json::json;
use tokio::{
    io::AsyncWriteExt,
    time::{Instant, sleep, timeout},
};
use uuid::Uuid;

use crate::{
    Error, ResolvedDaemonTarget, Result, SessionClient, new_request_id,
    transport::{Connector, FrameReader, local_connector},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlOperation {
    Status,
    Stop(HostMode),
    Restart(HostMode),
}

pub(crate) async fn exchange(
    target: &ResolvedDaemonTarget,
    connector: &Connector,
    identity: &DaemonIdentity,
    wait: Duration,
    operation: ControlOperation,
) -> Result<ControlResponse> {
    let (op, mode) = match operation {
        ControlOperation::Status => ("host.status", None),
        ControlOperation::Stop(mode) => ("host.stop", Some(mode)),
        ControlOperation::Restart(mode) => ("host.restart", Some(mode)),
    };
    let id = if mode.is_some() {
        new_request_id(None)?
    } else {
        Uuid::new_v4().to_string()
    };
    let mut params = json!({"expected": identity});
    if let Some(mode) = mode {
        params["mode"] = json!(mode);
    }
    let request = wire::parse_control_request(
        &json!({"control": CONTROL_VERSION, "id": id, "op": op, "params": params}),
    )?;
    let unknown = || Error::new("indeterminate", "Control outcome is indeterminate");
    let result = timeout(wait, async {
        let mut connection = connector(target).await?;
        connection.write_all(&wire::encode_frame(&request)?).await?;
        let raw = FrameReader::new(connection).next().await?;
        let response = felan_protocol::parse_control_response(&raw)?;
        target.assert_identity(identity, &response.identity)?;
        if response.re != id {
            return Err(unknown());
        }
        Ok(response)
    })
    .await
    .map_err(|_| unknown())?;
    result.map_err(|e| {
        if e.code == "elevation_mismatch" {
            e
        } else {
            unknown()
        }
    })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DaemonRecovery<'a> {
    pub tui: bool,
    pub stop: bool,
    pub daemon_runtime: Option<&'a str>,
}

pub fn describe_host_blocked(blocked: Option<&HostBlocked>) -> String {
    let Some(blocked) = blocked else {
        return "Daemon is blocked after an incomplete shutdown.".into();
    };
    let step = blocked
        .step
        .as_ref()
        .filter(|s| !s.is_empty())
        .map(|s| format!(" at {s}"))
        .unwrap_or_default();
    let session = blocked
        .session
        .as_ref()
        .filter(|s| !s.is_empty())
        .map(|s| {
            format!(
                " (session {})",
                String::from_utf16_lossy(&s.encode_utf16().take(8).collect::<Vec<_>>())
            )
        })
        .unwrap_or_default();
    let period = if blocked.message.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!(
        "Daemon shutdown failed{step}{session}: {}{period}",
        blocked.message
    )
}

pub fn format_host_blocked(blocked: Option<&HostBlocked>, recovery: DaemonRecovery<'_>) -> String {
    let hint = if let Some(blocked) = blocked.filter(|b| !b.recoverable) {
        let termination = blocked
            .pid
            .map(|pid| {
                let command = if cfg!(windows) {
                    format!("taskkill /F /PID {pid}")
                } else {
                    format!("kill -9 {pid}")
                };
                format!("force-terminate the daemon process (pid {pid}) with `{command}`")
            })
            .unwrap_or_else(|| "force-terminate the daemon process".into());
        format!("Cleanup cannot be retried safely; {termination}, then start Felan again.")
    } else {
        let action = if recovery.stop { "stop" } else { "restart" };
        let runtime = recovery
            .daemon_runtime
            .filter(|s| !s.is_empty())
            .map(|p| format!(" --daemon-runtime {}", shell_quote(p)))
            .unwrap_or_default();
        let command = if recovery.tui {
            format!("/daemon {action} force")
        } else {
            let program = if cfg!(feature = "trial")
                && recovery.daemon_runtime.is_none()
                && std::env::var_os(crate::application::TRIAL_HOME_ENV).is_some()
            {
                "felan-rs"
            } else {
                "felan"
            };
            format!("{program} daemon {action} --force{runtime}")
        };
        format!("Use {command} to retry cleanup.")
    };
    format!("{} {hint}", describe_host_blocked(blocked))
}

pub fn host_blocked_rejection(
    message: &str,
    blocked: Option<&HostBlocked>,
    recovery: DaemonRecovery<'_>,
) -> String {
    if blocked.is_some() {
        format_host_blocked(blocked, recovery)
    } else {
        message.into()
    }
}

pub(crate) fn shell_quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./~:@".contains(&b))
    {
        text.into()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

pub async fn wait_for_daemon_stop(
    client: &SessionClient,
    recovery: DaemonRecovery<'_>,
) -> Result<()> {
    let identity = client.identity().ok_or_else(|| {
        Error::new(
            "target_mismatch",
            "Control requires a verified daemon identity",
        )
    })?;
    tokio::select! {
        result = wait_until_stopped(client.target(), client.connector(), &identity, client.request_timeout(), recovery) => result,
        () = client.closed() => Err(Error::new("closed", "Client is closed")),
    }
}

pub(crate) async fn wait_until_stopped(
    target: &ResolvedDaemonTarget,
    connector: &Connector,
    identity: &DaemonIdentity,
    wait: Duration,
    recovery: DaemonRecovery<'_>,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(65);
    while Instant::now() < deadline {
        match exchange(target, connector, identity, wait, ControlOperation::Status).await {
            Ok(status) => match status.state {
                ControlResponseState::Blocked => {
                    return Err(Error::new(
                        "host_blocked",
                        format_host_blocked(status.blocked.as_ref(), recovery),
                    ));
                }
                ControlResponseState::Ready => {
                    return Err(Error::new(
                        "shutdown_failed",
                        "Daemon shutdown failed: the daemon kept running because work is still active. Use force to interrupt it.",
                    ));
                }
                ControlResponseState::Stopped => return Ok(()),
                _ => {}
            },
            Err(_) => {
                if let Err(e) = local_connector()(target).await {
                    if e.absent() {
                        return Ok(());
                    }
                    return Err(e);
                }
            }
        }
        sleep(Duration::from_millis(25)).await;
    }
    Err(Error::new(
        "shutdown_timeout",
        "Daemon shutdown did not finish before the deadline; inspect status.",
    ))
}
