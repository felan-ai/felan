use crate::{
    Error, Result,
    host_config::DAEMON_VERSION,
    ipc,
    lifecycle::DaemonService,
    native_ownership,
    ownership::DaemonOwnership,
    target::{DaemonTarget, resolve_daemon_target},
};
use felan_protocol::DaemonIdentity;
use nix::{
    spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags, posix_spawn},
    sys::{
        stat::{SFlag, fstat},
        wait::{WaitStatus, waitpid},
    },
};
use serde_json::{Value, json};
use std::{
    ffi::{CString, OsStr},
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{ffi::OsStrExt, net::UnixStream as StdStream},
    },
    path::Path,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::UnixStream,
    time::{Instant, timeout_at},
};

#[doc(hidden)]
pub fn is_socket(fd: &impl AsFd) -> bool {
    fstat(fd).is_ok_and(|s| {
        SFlag::from_bits_truncate(s.st_mode).intersection(SFlag::S_IFMT) == SFlag::S_IFSOCK
    })
}
#[doc(hidden)]
pub fn process_runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .event_interval(EVENT_INTERVAL)
        .build()?)
}
/// While tasks stay ready, the scheduler looks for I/O and timers once in this many polls, and a
/// connection's queued frames are written at that look. On macOS a look that finds nothing
/// pending takes about 12 µs, and tokio's own interval of 61 made a session thread take 1,700 of
/// them in one reply of 20,000 deltas.
const EVENT_INTERVAL: u32 = 509;
pub async fn run_process(service: DaemonService, channel: Option<StdStream>) -> Result<bool> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut term = signal(SignalKind::terminate())?;
    let mut failed = false;
    let mut stop = false;
    let readiness = async {
        if let Some(s) = channel {
            s.set_nonblocking(true)?;
            ipc::publish_readiness(
                &service.owner,
                DAEMON_VERSION,
                UnixStream::from_std(s)?,
                Duration::from_secs(10),
            )
            .await
        } else {
            println!(
                "Felan daemon {DAEMON_VERSION}: {}",
                service.lifecycle.state()
            );
            Ok(())
        }
    };
    tokio::pin!(readiness);
    let retire = service.retire_removed_runtime();
    tokio::pin!(retire);
    let mut published = false;
    loop {
        if stop {
            stop = false;
            if !service
                .request_stop()
                .await
                .is_ok_and(|v| v["outcome"] == "accepted")
            {
                failed = true;
                eprintln!(
                    "Daemon shutdown is blocked. Inspect status and use explicit force only when appropriate."
                );
            }
        }
        tokio::select! {
            result = &mut readiness, if !published => {
                published = true;
                if result.is_err() { failed = true; stop = true; }
            }
            _ = interrupt.recv() => stop = true,
            _ = term.recv() => stop = true,
            _ = service.lifecycle.stopped(), if published => return Ok(!failed),
            _ = &mut retire => {
                eprintln!("Daemon runtime directory was removed. Local work settled; the daemon is stopping.");
                return Ok(false);
            }
        }
    }
}
#[derive(Debug)]
pub struct LaunchReceipt {
    pub target: DaemonTarget,
    pub identity: DaemonIdentity,
    pub daemon_version: String,
}
pub async fn spawn_detached(
    target: &DaemonTarget,
    coordinator: &Path,
    executable: &Path,
    config: Option<&Path>,
    replacing: Option<&DaemonIdentity>,
    wait: Duration,
) -> Result<LaunchReceipt> {
    let resolved = resolve_daemon_target(target, coordinator)?;
    let exe = executable.canonicalize()?;
    if !(Duration::from_millis(100)..=Duration::from_secs(60)).contains(&wait) {
        return Err(Error::new(
            "invalid_launch",
            "Readiness deadline must be between 100 and 60000 milliseconds.",
        ));
    }
    if config.is_some_and(|p| {
        !p.is_absolute()
            || p.as_os_str().as_bytes().len() > 4096
            || p.as_os_str().as_bytes().contains(&0)
    }) {
        return Err(Error::new(
            "invalid_launch",
            "Explicit host configuration must be a bounded absolute path.",
        ));
    }
    let mut t =
        json!({"kind":"isolated","directory":target.directory,"namespaceId":target.namespace_id});
    if let Some(r) = &target.store_roots {
        t["storeRoots"] = json!(r);
    }
    fn c(s: &OsStr) -> Result<CString> {
        CString::new(s.as_bytes())
            .map_err(|_| Error::new("invalid_launch", "Invalid daemon launch arguments."))
    }
    let mut args = vec![c(exe.as_os_str())?, c(felan_json::to_string(&t).as_ref())?];
    if let Some(p) = config {
        args.extend([c("--host-config".as_ref())?, c(p.as_os_str())?]);
    }
    if let Some(id) = replacing {
        resolved.assert_identity(id, id)?;
        args.extend([
            c("--replace".as_ref())?,
            c(felan_json::to_string(&json!(id)).as_ref())?,
        ]);
    }
    let (parent, child) = StdStream::pair()?;
    let null = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")?;
    let mut actions = PosixSpawnFileActions::init()?;
    for fd in 0..=2 {
        actions.add_dup2(null.as_raw_fd(), fd)?;
    }
    actions.add_dup2(child.as_raw_fd(), 3)?;
    let env = std::env::vars_os()
        .map(|(mut k, v)| {
            k.push("=");
            k.push(v);
            c(&k)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut attr = PosixSpawnAttr::init()?;
    // nix does not name POSIX_SPAWN_SETSID yet. Darwin's sys/spawn.h and Linux's spawn.h use different bits.
    let setsid = if cfg!(target_vendor = "apple") {
        0x0400
    } else if cfg!(target_os = "linux") {
        0x80
    } else {
        return Err(Error::new(
            "invalid_launch",
            "Detached launch is unsupported on this platform.",
        ));
    };
    attr.set_flags(PosixSpawnFlags::from_bits_retain(setsid))?;
    let pid = posix_spawn(exe.as_path(), &actions, &attr, &args, &env).map_err(|_| {
        Error::new(
            "launch_failed",
            "Could not spawn the resolved daemon executable.",
        )
    })?;
    drop(child);
    drop(null);
    // A runtime's blocking pool must not wait for a detached daemon when the launcher exits.
    let (tx, mut exited) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let status = loop {
            match waitpid(pid, None) {
                Err(nix::errno::Errno::EINTR) => continue,
                r => break r,
            }
        };
        let code = match status {
            Ok(WaitStatus::Exited(_, n)) => n.to_string(),
            _ => "signal".into(),
        };
        let _=tx.send(Error::new("launch_failed",format!("Daemon child exited before authenticated readiness (exit {code}). Inspect its bounded runtime diagnostics.")));
    });
    parent.set_nonblocking(true)?;
    let mut stream = UnixStream::from_std(parent)?;
    let deadline = Instant::now() + wait;
    let r = tokio::select! {biased;r=&mut exited=>Err(r.unwrap_or_else(|_|Error::new("launch_failed","Daemon child exited."))),r=ipc::read_control_frame(&mut stream,wait)=>r};
    let ready = match r {
        Err(e) if e.code == "unavailable" => {
            return Err(timeout_at(
                deadline.min(Instant::now() + Duration::from_millis(100)),
                exited,
            )
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or(e));
        }
        r => r?,
    };
    let identity = serde_json::from_value(ready["identity"].clone())?;
    resolved.assert_identity(&identity, &identity)?;
    if ready["re"] != "launch" || ready["state"] != "ready" || ready["outcome"] != "accepted" {
        return Err(Error::new(
            "invalid_readiness",
            "Child did not report an available daemon.",
        ));
    }
    let timeout = || {
        Error::new(
            "readiness_timeout",
            "Daemon did not become ready before the deadline.",
        )
    };
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(timeout)?
        .min(Duration::from_secs(2));
    tokio::time::timeout(
        remaining,
        ipc::probe_daemon(&resolved, &identity, remaining),
    )
    .await
    .map_err(|_| timeout())??;
    stream.write_all(&[1]).await?;
    stream.shutdown().await?;
    Ok(LaunchReceipt {
        target: target.clone(),
        identity,
        daemon_version: ready["daemonVersion"].as_str().unwrap().into(),
    })
}
#[derive(Clone, Copy)]
pub enum LogStream {
    Stdout,
    Stderr,
}
struct Log {
    file: File,
    bytes: Vec<u8>,
}
pub struct BoundedDaemonLogs {
    owner: DaemonOwnership,
    streams: Option<[Log; 2]>,
    limit: usize,
}
impl BoundedDaemonLogs {
    pub fn open(owner: DaemonOwnership, limit: usize) -> Result<Self> {
        owner.assert_current()?;
        if !(128..=1048576).contains(&limit) {
            return Err(Error::new(
                "invalid_logs",
                "Diagnostic capacity must be between 128 and 1048576 bytes.",
            ));
        }
        let open = |name| -> Result<Log> {
            let mut file = native_ownership::open_file(
                &owner.target().runtime_directory().join(name),
                true,
                Some(owner.target().uid()),
            )?;
            let len = file.metadata()?.len();
            if len > 9_007_199_254_740_991 {
                return Err(Error::new("invalid_logs", "Diagnostic size is unsafe."));
            }
            let size = len.min(limit as u64) as usize;
            file.seek(SeekFrom::Start(len - size as u64))?;
            let mut bytes = vec![0; size];
            file.read_exact(&mut bytes)?;
            file.set_len(size as u64)?;
            file.rewind()?;
            file.write_all(&bytes)?;
            Ok(Log { file, bytes })
        };
        let streams = Some([open("stdout.log")?, open("stderr.log")?]);
        Ok(Self {
            owner,
            streams,
            limit,
        })
    }
    fn stream(&mut self, s: LogStream) -> Result<&mut Log> {
        let logs = self
            .streams
            .as_mut()
            .ok_or_else(|| Error::new("logs_closed", "Daemon diagnostic sink is closed."))?;
        self.owner.assert_current()?;
        Ok(&mut logs[s as usize])
    }
    pub fn read(&mut self, s: LogStream) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.stream(s)?.bytes).into_owned())
    }
    pub fn write(&mut self, s: LogStream, text: &str) -> Result<()> {
        let limit = self.limit;
        let units: Vec<_> = text.encode_utf16().collect();
        let mut tail = String::from_utf16_lossy(&units[units.len().saturating_sub(limit)..])
            .replace(
                |c: char| matches!(c,'\0'..='\x08'|'\x0b'..='\x1f'|'\x7f'),
                "?",
            );
        tail.push('\n');
        let log = self.stream(s)?;
        log.bytes.extend_from_slice(tail.as_bytes());
        log.bytes.drain(..log.bytes.len().saturating_sub(limit));
        log.file.set_len(0)?;
        log.file.rewind()?;
        log.file.write_all(&log.bytes)?;
        Ok(())
    }
    pub fn close(&mut self) {
        self.streams.take();
    }
}
pub(crate) async fn acquire_for_launch(
    target: &DaemonTarget,
    coordinator: &Path,
    replacing: Option<&DaemonIdentity>,
) -> Result<DaemonOwnership> {
    let t = resolve_daemon_target(target, coordinator)?;
    if let Some(id) = replacing {
        t.assert_identity(id, id)?;
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let owner_error = match DaemonOwnership::acquire(target, coordinator) {
            Err(e)
                if e.code == "owner_running"
                    && replacing.is_some()
                    && Instant::now() < deadline =>
            {
                e
            }
            r => return r,
        };
        let expected = replacing.unwrap();
        let r: Result<()> = async {
            let mut stream = ipc::connect_local_ipc(&t).await?;
            let id = uuid::Uuid::new_v4().to_string();
            let req =
                json!({"control":1,"id":id,"op":"host.status","params":{"expected":expected}});
            stream
                .write_all(&felan_protocol::encode_frame(&req)?)
                .await?;
            let r: Value = ipc::read_control_frame(
                &mut stream,
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(500)),
            )
            .await?;
            t.assert_identity(expected, &serde_json::from_value(r["identity"].clone())?)?;
            if r["re"] != id
                || r["outcome"] != "accepted"
                || !matches!(r["state"].as_str(), Some("draining" | "stopped"))
            {
                return Err(owner_error);
            }
            Ok(())
        }
        .await;
        if let Err(e) = r
            && !matches!(e.code, "ENOENT" | "stale_endpoint" | "unavailable")
        {
            return Err(e);
        }
        tokio::time::sleep(
            Duration::from_millis(25).min(deadline.saturating_duration_since(Instant::now())),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::poll_fn,
        sync::{
            Arc,
            atomic::{AtomicU32, Ordering},
        },
        task::Poll,
    };

    #[test]
    fn a_busy_runtime_wakes_a_yielded_task_after_the_event_interval() {
        let polls = Arc::new(AtomicU32::new(0));
        process_runtime().unwrap().block_on({
            let polls = polls.clone();
            async move {
                let busy = tokio::spawn(poll_fn(move |cx| {
                    polls.fetch_add(1, Ordering::Relaxed);
                    cx.waker().wake_by_ref();
                    Poll::<()>::Pending
                }));
                tokio::task::yield_now().await;
                busy.abort();
            }
        });
        let polls = polls.load(Ordering::Relaxed);
        assert!(
            (EVENT_INTERVAL - 1..=EVENT_INTERVAL + 1).contains(&polls),
            "{polls} polls"
        );
    }
}
