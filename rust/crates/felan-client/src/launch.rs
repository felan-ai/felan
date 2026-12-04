use std::{collections::BTreeMap, ffi::OsString, path::PathBuf, time::Duration};

use felan_protocol::DaemonIdentity;
use tokio::sync::watch;

use crate::{Error, ResolvedDaemonTarget, Result};

#[derive(Clone, Debug)]
pub struct LaunchCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub inherit_env: bool,
    pub env: BTreeMap<OsString, OsString>,
    pub host_config_path: Option<PathBuf>,
    pub replacing: Option<DaemonIdentity>,
    pub timeout: Duration,
}

impl LaunchCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            inherit_env: true,
            env: BTreeMap::new(),
            host_config_path: None,
            replacing: None,
            timeout: Duration::from_secs(10),
        }
    }
}

#[derive(Clone, Debug)]
pub struct LaunchReceipt {
    pub identity: DaemonIdentity,
    pub daemon_version: String,
    exit: watch::Receiver<Option<ProcessExit>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessExit {
    Code(i32),
    Signal,
}

impl LaunchReceipt {
    pub async fn wait_for_exit(&mut self) -> Result<ProcessExit> {
        self.exit
            .wait_for(Option::is_some)
            .await
            .map_err(|_| Error::new("launch_failed", "Daemon child exited."))?
            .ok_or_else(|| Error::new("launch_failed", "Daemon child exited."))
    }
}

pub async fn launch_daemon(
    target: &ResolvedDaemonTarget,
    command: &LaunchCommand,
) -> Result<LaunchReceipt> {
    #[cfg(unix)]
    {
        unix::launch(target, command).await
    }
    #[cfg(not(unix))]
    {
        let _ = (target, command);
        Err(crate::error::platform_blocked())
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use crate::transport::local_connector;
    use felan_protocol::{
        CONTROL_VERSION, ControlResponse, ControlResponseOutcome, ControlResponseState,
        JsonLineDecoder, PROTOCOL_VERSION, wire,
    };
    use nix::{
        errno::Errno,
        spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags, posix_spawn},
        sys::wait::{WaitStatus, waitpid},
    };
    use serde_json::json;
    use std::{
        ffi::{CString, OsStr},
        fs::OpenOptions,
        os::{
            fd::AsRawFd,
            unix::{ffi::OsStrExt, net::UnixStream as StdStream},
        },
    };
    use tokio::{
        io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
        net::UnixStream,
        time::{Instant, timeout, timeout_at},
    };
    use uuid::Uuid;

    fn timeout_error() -> Error {
        Error::new(
            "readiness_timeout",
            "Daemon did not become ready before the deadline.",
        )
    }

    async fn read_control(
        socket: &mut (impl AsyncRead + Unpin + ?Sized),
    ) -> Result<ControlResponse> {
        let invalid = || {
            Error::new(
                "invalid_readiness",
                "Malformed or oversized daemon readiness response.",
            )
        };
        let mut decoder = JsonLineDecoder::new();
        let mut total = 0;
        let mut buffer = [0; 8192];
        loop {
            let len = socket
                .read(&mut buffer)
                .await
                .map_err(|_| Error::new("unavailable", "Daemon readiness connection failed."))?;
            if len == 0 {
                return Err(Error::new("unavailable", "Daemon closed before readiness."));
            }
            total += len;
            if total > 16384 {
                return Err(invalid());
            }
            let mut frames = decoder.push(&buffer[..len]).map_err(|_| invalid())?;
            if frames.len() > 1 {
                return Err(invalid());
            }
            if let Some(frame) = frames.pop() {
                return felan_protocol::parse_control_response(&frame).map_err(|_| invalid());
            }
        }
    }

    fn c_str(value: &OsStr) -> Result<CString> {
        CString::new(value.as_bytes())
            .map_err(|_| Error::new("invalid_launch", "Invalid daemon launch arguments."))
    }

    async fn probe(target: &ResolvedDaemonTarget, expected: &DaemonIdentity) -> Result<()> {
        let mut connection = local_connector()(target).await?;
        let id = Uuid::new_v4().to_string();
        let frame = wire::encode_frame(
            &json!({"control": CONTROL_VERSION, "id": id, "op": "host.status", "params": {"expected": expected}}),
        )?;
        connection.write_all(&frame).await?;
        let ready = read_control(&mut *connection).await?;
        target.assert_identity(expected, &ready.identity)?;
        if ready.re != id
            || ready.outcome != ControlResponseOutcome::Accepted
            || ready.state != ControlResponseState::Ready
            || ready.supported_protocol != PROTOCOL_VERSION as u64
        {
            return Err(Error::new(
                "invalid_readiness",
                "Daemon is not ready for this protocol.",
            ));
        }
        Ok(())
    }

    fn exit_error(status: Option<ProcessExit>) -> Error {
        let code = match status {
            Some(ProcessExit::Code(code)) => code.to_string(),
            _ => "signal".into(),
        };
        Error::new(
            "launch_failed",
            format!(
                "Daemon child exited before authenticated readiness (exit {code}). Inspect its bounded runtime diagnostics."
            ),
        )
    }

    pub(super) async fn launch(
        target: &ResolvedDaemonTarget,
        command: &LaunchCommand,
    ) -> Result<LaunchReceipt> {
        let executable = command.program.canonicalize()?;
        if !(Duration::from_millis(100)..=Duration::from_secs(60)).contains(&command.timeout) {
            return Err(Error::new(
                "invalid_launch",
                "Readiness deadline must be between 100 and 60000 milliseconds.",
            ));
        }
        if command.host_config_path.as_ref().is_some_and(|p| {
            !p.is_absolute() || p.as_os_str().len() > 4096 || p.as_os_str().as_bytes().contains(&0)
        }) {
            return Err(Error::new(
                "invalid_launch",
                "Explicit host configuration must be a bounded absolute path.",
            ));
        }
        for pin in &target.pins {
            pin.check()?;
        }
        let mut args = vec![c_str(executable.as_os_str())?];
        for arg in &command.args {
            args.push(c_str(arg)?);
        }
        args.push(c_str(target.target.launch_arg()?.as_ref())?);
        if let Some(path) = &command.host_config_path {
            args.extend([c_str("--host-config".as_ref())?, c_str(path.as_os_str())?]);
        }
        if let Some(identity) = &command.replacing {
            target.assert_identity(identity, identity)?;
            let identity = felan_json::to_string(&serde_json::to_value(identity)?);
            args.extend([c_str("--replace".as_ref())?, c_str(identity.as_ref())?]);
        }
        let (parent, child) = StdStream::pair()?;
        parent.set_nonblocking(true)?;
        let mut stream = UnixStream::from_std(parent)?;
        let pid = {
            let null = OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/null")?;
            let mut actions = PosixSpawnFileActions::init()?;
            for fd in 0..=2 {
                actions.add_dup2(null.as_raw_fd(), fd)?;
            }
            actions.add_dup2(child.as_raw_fd(), 3)?;
            let mut env = if command.inherit_env {
                std::env::vars_os().collect::<BTreeMap<_, _>>()
            } else {
                BTreeMap::new()
            };
            env.extend(command.env.clone());
            let env = env
                .into_iter()
                .map(|(mut key, value)| {
                    key.push("=");
                    key.push(value);
                    c_str(&key)
                })
                .collect::<Result<Vec<_>>>()?;
            // Darwin and Linux use different bits for POSIX_SPAWN_SETSID, which nix does not name.
            let setsid = if cfg!(target_os = "macos") {
                0x0400
            } else if cfg!(target_os = "linux") {
                0x80
            } else {
                return Err(crate::error::platform_blocked());
            };
            let mut attr = PosixSpawnAttr::init()?;
            attr.set_flags(PosixSpawnFlags::from_bits_retain(setsid))?;
            posix_spawn(&executable, &actions, &attr, &args, &env).map_err(|_| {
                Error::new(
                    "launch_failed",
                    "Could not spawn the resolved daemon executable.",
                )
            })?
        };
        drop(child);
        let (tx, mut exit) = watch::channel(None);
        // Tokio's blocking pool must not wait for a detached daemon when the client exits.
        std::thread::spawn(move || {
            let status = loop {
                match waitpid(pid, None) {
                    Err(Errno::EINTR) => continue,
                    status => break status,
                }
            };
            tx.send_replace(Some(match status {
                Ok(WaitStatus::Exited(_, code)) => ProcessExit::Code(code),
                _ => ProcessExit::Signal,
            }));
        });
        let deadline = Instant::now() + command.timeout;
        let ready = tokio::select! {
            result = timeout_at(deadline, read_control(&mut stream)) => result.map_err(|_| timeout_error())?,
            _ = exit.changed() => Err(exit_error(*exit.borrow())),
        };
        let ready = match ready {
            Err(e) if e.code == "unavailable" => {
                return Err(
                    match timeout_at(
                        deadline.min(Instant::now() + Duration::from_millis(100)),
                        exit.changed(),
                    )
                    .await
                    {
                        Ok(Ok(())) => exit_error(*exit.borrow()),
                        _ => e,
                    },
                );
            }
            result => result?,
        };
        target.assert_identity(&ready.identity, &ready.identity)?;
        if ready.re != "launch"
            || ready.state != ControlResponseState::Ready
            || ready.outcome != ControlResponseOutcome::Accepted
        {
            return Err(Error::new(
                "invalid_readiness",
                "Child did not report an available daemon.",
            ));
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(timeout_error)?;
        timeout(
            remaining.min(Duration::from_secs(2)),
            probe(target, &ready.identity),
        )
        .await
        .map_err(|_| timeout_error())??;
        timeout_at(deadline, stream.write_all(&[1]))
            .await
            .map_err(|_| timeout_error())??;
        stream.shutdown().await?;
        Ok(LaunchReceipt {
            identity: ready.identity,
            daemon_version: ready.daemon_version,
            exit,
        })
    }
}
