use std::path::{Path, PathBuf};

use felan_client::{
    ConnectionStatus, ControlOperation, DaemonRecovery, DaemonTarget, SessionClient,
    format_daemon_build_mismatch, format_host_blocked, host_blocked_rejection,
    wait_for_daemon_stop,
};
use felan_protocol::{
    ClientKind, ControlResponseOutcome, ControlResponseState, DaemonIdentity, HostMode, Operation,
};
use serde_json::{Value, json};

use crate::suggestions::{DAEMON_COMMANDS, suggest_command};
use crate::{
    application::{accepted, client_options, daemon_target, launch_command, shell_quote},
    cli::{Invocation, absolute},
    config,
};

const USAGE: &str = "Usage: felan daemon [status|start|foreground|stop|restart|logs] [--daemon-runtime <dir>] [--host-config <path>] [--force] [--json]";
const FOREGROUND_ERROR: &str =
    "Felan daemon could not start. Inspect its private runtime diagnostics.";

pub(crate) struct Options {
    action: String,
    force: bool,
    json: bool,
    runtime: Option<PathBuf>,
    host_config: Option<PathBuf>,
}

pub(crate) fn parse(args: &[String]) -> Result<Invocation, String> {
    let explicit = args
        .first()
        .filter(|s| !s.is_empty() && !s.starts_with('-'));
    let action = explicit.map_or("status", String::as_str);
    if !DAEMON_COMMANDS.contains(&action) {
        let hint = suggest_command(action, DAEMON_COMMANDS)
            .map(|s| format!(" Did you mean: felan daemon {s}?"))
            .unwrap_or_default();
        return Err(format!("Unknown daemon command: {action}.{hint}\n{USAGE}"));
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        return Ok(Invocation::Print(USAGE.into()));
    }
    let mut iter = args[usize::from(explicit.is_some())..].iter();
    let mut result = Options {
        action: action.to_owned(),
        force: false,
        json: false,
        runtime: None,
        host_config: None,
    };
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--force" => result.force = true,
            "--json" => result.json = true,
            "--daemon-runtime" | "--host-config" => {
                let value = iter
                    .next()
                    .filter(|v| !v.is_empty() && !v.starts_with('-'))
                    .ok_or(USAGE)?;
                let path = absolute(Path::new(value))?;
                if arg == "--daemon-runtime" {
                    result.runtime = Some(path);
                } else {
                    result.host_config = Some(path);
                }
            }
            _ => return Err(USAGE.into()),
        }
    }
    if result.force && !matches!(action, "stop" | "restart") {
        return Err("--force applies only to stop/restart.".into());
    }
    if result.json && action != "status" {
        return Err("--json applies only to status.".into());
    }
    Ok(Invocation::Daemon(result))
}

pub(crate) async fn run(options: Options) -> Result<u8, String> {
    if options.action == "foreground" {
        return foreground(&options).await;
    }
    let result = execute(&options).await;
    if options.json
        && let Err(error) = &result
    {
        println!("{}", felan_json::to_string(&json!({"error": error})));
        return Ok(1);
    }
    result
}

async fn execute(options: &Options) -> Result<u8, String> {
    let target = daemon_target(options.runtime.as_deref())?;
    let action = options.action.as_str();
    let (active, connected) = connect(&target, options, action == "start", None).await?;
    let result = async {
        if let Err(error) = connected && (active.status() != ConnectionStatus::Incompatible || active.identity().is_none()) {
            if !matches!(error.code.as_str(), "ENOENT" | "stale_endpoint" | "unavailable") { return Err(error.message); }
            if action == "restart" { announce_start(&target, options, None).await?; }
            else if options.json { report(&active, false, json!({})); }
            else { println!("Daemon is not running."); return Ok(u8::from(!matches!(action, "status" | "stop"))); }
            return Ok(0);
        }
        let recovery = DaemonRecovery { stop: action == "stop", tui: false, daemon_runtime: options.runtime.as_deref().and_then(Path::to_str) };
        if matches!(action, "stop" | "restart") {
            let identity = active.identity().ok_or("Control requires a verified daemon identity")?;
            let status = active.control(ControlOperation::Status).await.map_err(|e| e.message)?;
            if !options.force && status.state == ControlResponseState::Blocked { return Err(format_host_blocked(status.blocked.as_ref(), recovery)); }
            let mode = if options.force { HostMode::Force } else { HostMode::Drain };
            let response = if action == "stop" {
                active.control(ControlOperation::Stop(mode)).await
            } else {
                active.request_daemon_restart(options.force, Some(&status), || {
                    println!("Waiting for running steps to finish before restarting…");
                }).await
            }.map_err(|e| e.message)?;
            if response.outcome != ControlResponseOutcome::Accepted {
                if let Some(error) = response.error.as_ref().filter(|error| error.code == "host_blocked") {
                    return Err(host_blocked_rejection(&error.message, response.blocked.as_ref().or(status.blocked.as_ref()), recovery));
                }
                if action == "restart" && let Some(message) = recovery.hold_refusal(&response) { return Err(message); }
                return Err("Daemon control was not accepted; inspect status before retrying.".into());
            }
            wait_for_daemon_stop(&active, recovery).await.map_err(|e| e.message)?;
            if action == "restart" { active.close().await; announce_start(&target, options, Some(identity)).await?; }
            else { println!("Daemon stopped."); }
            return Ok(0);
        }
        if active.status() == ConnectionStatus::Incompatible {
            let status = active.control(ControlOperation::Status).await.map_err(|e| e.message)?;
            if options.json { report(&active, true, json!({"compatible": false, "daemonVersion": status.daemon_version, "state": status.state})); return Ok(0); }
            println!("Daemon {}: {}. Its protocol or provider configuration is incompatible with this installation; run {}.", status.daemon_version, status.state.as_str(), restart_command(options));
            if status.state == ControlResponseState::Blocked { println!("{}", format_host_blocked(status.blocked.as_ref(), recovery)); }
            return Ok(u8::from(action != "status"));
        }
        if action == "logs" { return logs(&active).await; }
        status(&active, options, recovery).await
    }.await;
    active.close().await;
    result
}

async fn connect(
    target: &DaemonTarget,
    options: &Options,
    launch: bool,
    replacing: Option<DaemonIdentity>,
) -> Result<(SessionClient, felan_client::Result<()>), String> {
    let mut settings = client_options(target.clone(), ClientKind::Tui);
    settings.reconnect_attempts = Some(0);
    if launch {
        let mut command = launch_command(target)?;
        command.host_config_path = options.host_config.clone();
        settings.launch = Some(command);
    }
    let client = SessionClient::new(settings).map_err(|e| e.message)?;
    let connected = client.connect_replacing(replacing).await.map(|_| ());
    Ok((client, connected))
}

async fn announce_start(
    target: &DaemonTarget,
    options: &Options,
    replacing: Option<DaemonIdentity>,
) -> Result<(), String> {
    let verb = if replacing.is_some() {
        "restarted"
    } else {
        "started"
    };
    let (client, connected) = connect(target, options, true, replacing).await?;
    let identity = client.identity();
    let incompatible = client.status() == ConnectionStatus::Incompatible;
    client.close().await;
    if !incompatible || identity.is_none() {
        connected.map_err(|e| e.message)?;
    }
    println!(
        "Daemon {verb} ({}).",
        identity
            .ok_or("Daemon identity is unavailable.")?
            .instance_id
    );
    Ok(())
}

async fn status(
    active: &SessionClient,
    options: &Options,
    recovery: DaemonRecovery<'_>,
) -> Result<u8, String> {
    let response = active
        .request(Operation::HostStatus, json!({}), Default::default())
        .await
        .map_err(|e| e.message)?;
    let status = accepted(&response).map_err(|_| "Daemon status is unavailable.")?;
    let fields = &status["active"];
    let needs = status["setupNeeds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["message"].as_str());
    if options.json {
        report(
            active,
            true,
            json!({"compatible": true, "daemonVersion": status["daemonVersion"], "state": status["state"], "sessions": fields["sessions"], "runs": fields["runs"],
            "activeTasks": fields["work"], "attachments": fields["attachments"], "restartRequired": active.build_mismatch().is_some(), "setupNeeds": needs.collect::<Vec<_>>()}),
        );
        return Ok(0);
    }
    println!(
        "Daemon {}: {}\nSessions: {}; runs: {}; active tasks: {}; attachments: {}",
        status["daemonVersion"].as_str().unwrap_or_default(),
        status["state"].as_str().unwrap_or_default(),
        fields["sessions"],
        fields["runs"],
        fields["work"],
        fields["attachments"]
    );
    if let Some(mismatch) = active.build_mismatch() {
        println!(
            "{}",
            format_daemon_build_mismatch(
                &mismatch,
                &format!("Run {} to apply the new build.", restart_command(options))
            )
        );
    }
    if status["state"] == "blocked" {
        let blocked = serde_json::from_value(status["blocked"].clone()).ok();
        println!("{}", format_host_blocked(blocked.as_ref(), recovery));
    }
    for need in needs {
        println!("{need}");
    }
    Ok(0)
}

fn report(client: &SessionClient, running: bool, fields: Value) {
    let mut message = json!({"running": running, "endpoint": client.target().endpoint(), "clientVersion": config::version()});
    if let (Value::Object(target), Value::Object(fields)) = (&mut message, fields) {
        target.extend(fields);
    }
    println!("{}", felan_json::to_string(&message));
}

fn restart_command(options: &Options) -> String {
    let mut command = if options.runtime.is_none() {
        String::from("felan-rs daemon restart")
    } else {
        String::from("felan daemon restart")
    };
    for (flag, path) in [
        ("--daemon-runtime", &options.runtime),
        ("--host-config", &options.host_config),
    ] {
        if let Some(path) = path {
            command.push_str(&format!(" {flag} {}", shell_quote(&path.to_string_lossy())));
        }
    }
    command
}

async fn logs(client: &SessionClient) -> Result<u8, String> {
    let mut params = json!({"limit": 100});
    for _ in 0..64 {
        let reply = client
            .request(Operation::HostLogs, params, Default::default())
            .await
            .map_err(|e| e.message)?;
        let result = accepted(&reply)
            .map_err(|_| "Daemon logs are unavailable or changed; request them again.")?;
        for entry in result["entries"].as_array().into_iter().flatten() {
            let ms = entry["timestamp"].as_i64().ok_or("Invalid time value")?;
            let timestamp =
                time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
                    .map_err(|_| "Invalid time value")?;
            let timestamp = timestamp
                .format(time::macros::format_description!(
                    "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
                ))
                .map_err(|_| "Invalid time value")?;
            println!(
                "{timestamp} {}: {}",
                entry["level"].as_str().unwrap_or_default(),
                entry["message"].as_str().unwrap_or_default()
            );
        }
        let Some(cursor) = result["cursor"].as_str().filter(|s| !s.is_empty()) else {
            return Ok(0);
        };
        params = json!({"limit": 100, "cursor": cursor});
    }
    Err("Daemon log page limit exceeded.".into())
}

async fn foreground(options: &Options) -> Result<u8, String> {
    let target = daemon_target(options.runtime.as_deref())?;
    if !target.is_trial()
        && options
            .host_config
            .as_ref()
            .is_some_and(|path| !path.is_file())
    {
        return Err(FOREGROUND_ERROR.into());
    }
    let launch = launch_command(&target)?;
    let target = if target.is_trial() {
        json!({"kind": "trial", "directory": target.directory})
    } else {
        json!({"kind": "isolated", "directory": target.directory, "namespaceId": target.namespace_id, "storeRoots": target.store_roots})
    };
    let mut cmd = tokio::process::Command::new(launch.program);
    cmd.args(launch.args).arg(felan_json::to_string(&target));
    if let Some(path) = &options.host_config {
        cmd.arg("--host-config").arg(path);
    }
    cmd.arg("--foreground").kill_on_drop(true);
    #[cfg(unix)]
    let (mut sigint, mut sigterm) = {
        use tokio::signal::unix::{SignalKind, signal};
        (
            signal(SignalKind::interrupt()).map_err(|_| FOREGROUND_ERROR)?,
            signal(SignalKind::terminate()).map_err(|_| FOREGROUND_ERROR)?,
        )
    };
    let mut child = cmd.spawn().map_err(|_| FOREGROUND_ERROR)?;
    #[cfg(unix)]
    {
        use nix::{
            sys::signal::{Signal, kill},
            unistd::Pid,
        };
        let pid = child.id().and_then(|id| i32::try_from(id).ok());
        tokio::select! {
            status = child.wait() => return Ok(status.map_err(|_| FOREGROUND_ERROR)?.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1)),
            _ = sigint.recv() => {},
            _ = sigterm.recv() => {},
        }
        if let Some(pid) = pid {
            let _ = kill(Pid::from_raw(pid), Signal::SIGINT);
        }
    }
    Ok(child
        .wait()
        .await
        .map_err(|_| FOREGROUND_ERROR)?
        .code()
        .and_then(|c| u8::try_from(c).ok())
        .unwrap_or(1))
}
