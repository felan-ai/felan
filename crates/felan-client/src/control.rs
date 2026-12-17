use std::time::Duration;

use felan_protocol::{
    CONTROL_VERSION, ControlResponse, ControlResponseOutcome, ControlResponseState, DaemonIdentity,
    HostBlocked, HostMode, ProtocolError, wire,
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

const HOLD_RESPONSE_TIMEOUT: Duration = Duration::from_secs(190);

pub(crate) async fn request_daemon_restart(
    client: &SessionClient,
    force: bool,
    status: Option<&ControlResponse>,
    on_hold: impl FnOnce(),
) -> Result<ControlResponse> {
    if force {
        return client
            .control(ControlOperation::Restart(HostMode::Force))
            .await;
    }
    let read_status;
    let status = match status {
        Some(status) => status,
        None => {
            read_status = client.control(ControlOperation::Status).await?;
            &read_status
        }
    };
    if status.holds_runs.is_some()
        && status
            .stop_modes
            .as_ref()
            .is_some_and(|modes| modes.contains(&HostMode::Hold))
    {
        on_hold();
        let held = match client
            .control_with_timeout(
                ControlOperation::Restart(HostMode::Hold),
                HOLD_RESPONSE_TIMEOUT,
            )
            .await
        {
            Ok(response) => response,
            Err(_) => {
                hold_outcome(
                    || client.control(ControlOperation::Status),
                    Instant::now() + HOLD_RESPONSE_TIMEOUT,
                )
                .await?
            }
        };
        if held.outcome != ControlResponseOutcome::Accepted {
            return Ok(held);
        }
    }
    client
        .control(ControlOperation::Restart(HostMode::Drain))
        .await
}

async fn hold_outcome(
    mut read_status: impl AsyncFnMut() -> Result<ControlResponse>,
    deadline: Instant,
) -> Result<ControlResponse> {
    loop {
        let mut status = read_status().await?;
        if status.held.is_some() {
            return Ok(status);
        }
        if status.state != ControlResponseState::Draining || Instant::now() >= deadline {
            status.outcome = ControlResponseOutcome::Rejected;
            status.error = Some(ProtocolError {
                code: "hold_cancelled".into(),
                message: "The daemon stopped waiting before every run reached the end of its step."
                    .into(),
                retryable: true,
            });
            return Ok(status);
        }
        sleep(Duration::from_millis(250)).await;
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DaemonRecovery<'a> {
    pub tui: bool,
    pub stop: bool,
    pub daemon_runtime: Option<&'a str>,
}

impl DaemonRecovery<'_> {
    pub fn hold_refusal(self, response: &ControlResponse) -> Option<String> {
        let error = response.error.as_ref()?;
        if !matches!(error.code.as_str(), "busy" | "hold_cancelled") {
            return None;
        }
        let force = if self.tui {
            "/restart force"
        } else {
            "felan daemon restart --force"
        };
        Some(format!(
            "The daemon could not pause its runs for a restart: {} Nothing was interrupted. Retry later, or use {force} to interrupt running work.",
            error.message,
        ))
    }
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
        let probe = match exchange(target, connector, identity, wait, ControlOperation::Status)
            .await
        {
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
                ControlResponseState::Stopped => true,
                _ => false,
            },
            Err(_) => true,
        };
        if probe && endpoint_closed(target, local_connector()(target).await.map(drop))? {
            return Ok(());
        }
        sleep(Duration::from_millis(25)).await;
    }
    Err(Error::new(
        "shutdown_timeout",
        "Daemon shutdown did not finish before the deadline; inspect status.",
    ))
}

fn endpoint_closed(target: &ResolvedDaemonTarget, probe: Result<()>) -> Result<bool> {
    match probe {
        Ok(()) => Ok(false),
        Err(error)
            if matches!(
                error.code.as_str(),
                "ENOENT" | "stale_endpoint" | "transport_lost"
            ) =>
        {
            Ok(true)
        }
        Err(error) if matches!(error.code.as_str(), "ownership_lost" | "unavailable") => {
            // The listener can unlink its socket between connect and the final path check.
            if endpoint_missing(target)? {
                Ok(true)
            } else if error.code == "unavailable" {
                Ok(false)
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

fn endpoint_missing(target: &ResolvedDaemonTarget) -> Result<bool> {
    match target.endpoint().symlink_metadata() {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(unix)]
            {
                for pin in &target.pins {
                    pin.check()?;
                }
                crate::target::unix::private_directory(
                    &target.runtime_dir().symlink_metadata()?,
                    target.uid,
                )?;
            }
            Ok(true)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: &str, held: bool) -> ControlResponse {
        let mut frame = json!({
            "control": 1,
            "re": "03c71df4-5c7d-44ac-92f6-ecfcb437b16b",
            "daemonVersion": "0.8.15",
            "supportedProtocol": 1,
            "identity": {
                "namespaceId": "test-namespace",
                "instanceId": "a47dbe58-8592-4165-a54b-9a7bba17ea44",
                "agentDir": "/test/agent",
                "rootSet": ["/test"]
            },
            "state": state,
            "outcome": "accepted"
        });
        if held {
            frame["held"] = json!({"action":"restart","since":1,"until":2,"runs":1});
        }
        felan_protocol::parse_control_response(&frame).unwrap()
    }

    #[cfg(unix)]
    mod stop {
        use std::{fs, os::unix::fs::PermissionsExt};

        use tokio::net::UnixListener;

        use super::*;
        use crate::DaemonTarget;

        fn fixture() -> (tempfile::TempDir, ResolvedDaemonTarget) {
            let root = tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in("/tmp")
                .unwrap();
            let runtime = root.path().join("runtime");
            fs::create_dir(&runtime).unwrap();
            fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
            let target = ResolvedDaemonTarget::resolve(DaemonTarget::isolated(
                root.path(),
                "test-namespace",
            ))
            .unwrap();
            (root, target)
        }

        #[tokio::test]
        async fn a_stopped_reply_waits_until_the_listener_closes() {
            let (_root, target) = fixture();
            let listener = UnixListener::bind(target.endpoint()).unwrap();
            fs::set_permissions(target.endpoint(), fs::Permissions::from_mode(0o600)).unwrap();
            let mut reply = status("stopped", false);
            reply.identity.agent_dir = target.agent_dir().to_str().unwrap().into();
            reply.identity.root_set = vec![target.agent_dir().to_str().unwrap().into()];
            let identity = reply.identity.clone();
            let connector = local_connector();
            let stopping = wait_until_stopped(
                &target,
                &connector,
                &identity,
                Duration::from_secs(5),
                DaemonRecovery::default(),
            );
            tokio::pin!(stopping);
            let service = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = FrameReader::new(&mut socket).next().await.unwrap();
                reply.re = request["id"].as_str().unwrap().into();
                socket
                    .write_all(&wire::encode_frame(&json!(reply)).unwrap())
                    .await
                    .unwrap();
                drop(socket);
                listener.accept().await.unwrap();
            };
            tokio::select! {
                biased;
                result = &mut stopping => panic!("Stop wait finished with a live endpoint: {result:?}"),
                result = timeout(Duration::from_secs(10), service) => result.unwrap(),
            }
            drop(listener);
            timeout(Duration::from_secs(10), &mut stopping)
                .await
                .unwrap()
                .unwrap();
        }

        #[test]
        fn a_socket_removed_during_the_probe_counts_as_closed() {
            let (_root, target) = fixture();
            let lost = || Err(Error::new("ownership_lost", "Path identity changed"));
            let listener = std::os::unix::net::UnixListener::bind(target.endpoint()).unwrap();
            assert_eq!(
                endpoint_closed(&target, lost()).unwrap_err().code,
                "ownership_lost"
            );
            assert!(
                !endpoint_closed(
                    &target,
                    Err(Error::new("unavailable", "Connection timed out"))
                )
                .unwrap()
            );
            drop(listener);
            fs::remove_file(target.endpoint()).unwrap();
            assert!(endpoint_closed(&target, lost()).unwrap());
        }

        #[test]
        fn a_disconnected_probe_counts_as_closed() {
            let (_root, target) = fixture();
            let listener = std::os::unix::net::UnixListener::bind(target.endpoint()).unwrap();
            assert!(
                endpoint_closed(
                    &target,
                    Err(Error::new("transport_lost", "Transport is closed"))
                )
                .unwrap()
            );
            assert_eq!(
                endpoint_closed(
                    &target,
                    Err(Error::new("io_error", "Credential query failed"))
                )
                .unwrap_err()
                .code,
                "io_error"
            );
            drop(listener);
        }

        #[test]
        fn a_replaced_runtime_is_not_a_stopped_daemon() {
            let (root, target) = fixture();
            fs::rename(target.runtime_dir(), root.path().join("renamed")).unwrap();
            fs::create_dir(target.runtime_dir()).unwrap();
            let lost = Error::new("ownership_lost", "Path identity changed");
            assert_eq!(
                endpoint_closed(&target, Err(lost)).unwrap_err().code,
                "ownership_lost"
            );
        }
    }

    #[tokio::test]
    async fn a_lost_hold_reply_waits_for_held_status() {
        let mut statuses = [status("draining", false), status("draining", true)].into_iter();
        let response = hold_outcome(
            async || Ok(statuses.next().unwrap()),
            Instant::now() + HOLD_RESPONSE_TIMEOUT,
        )
        .await
        .unwrap();
        assert_eq!(response.outcome, ControlResponseOutcome::Accepted);
        assert!(response.held.is_some());
        assert_eq!(statuses.len(), 0);
    }

    #[tokio::test]
    async fn a_lost_hold_reply_rejects_a_cleared_hold() {
        let response = hold_outcome(
            async || Ok(status("ready", false)),
            Instant::now() + HOLD_RESPONSE_TIMEOUT,
        )
        .await
        .unwrap();
        assert_eq!(response.outcome, ControlResponseOutcome::Rejected);
        assert_eq!(response.error.unwrap().code, "hold_cancelled");
    }

    #[tokio::test]
    async fn a_lost_hold_reply_rejects_an_expired_pending_hold() {
        let response = hold_outcome(async || Ok(status("draining", false)), Instant::now())
            .await
            .unwrap();
        assert_eq!(response.outcome, ControlResponseOutcome::Rejected);
        assert_eq!(response.error.unwrap().code, "hold_cancelled");
    }

    #[tokio::test]
    async fn a_lost_hold_reply_propagates_a_failed_status_read() {
        let error = hold_outcome(
            async || {
                Err(Error::new(
                    "indeterminate",
                    "Control outcome is indeterminate",
                ))
            },
            Instant::now(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "indeterminate");
    }
}
