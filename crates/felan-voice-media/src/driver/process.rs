use super::*;
use std::{io, process::Stdio};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, Command},
};

pub(super) fn spawn(options: HelperCommand, keys: bool) -> VoiceResult<Arc<Core>> {
    let override_path = options
        .env
        .get(std::ffi::OsStr::new("FELAN_VOICE_HELPER"))
        .cloned()
        .or_else(|| std::env::var_os("FELAN_VOICE_HELPER"))
        .filter(|v| !v.is_empty());
    let from_environment = options.binary_override.is_none() && override_path.is_some();
    let executable = options
        .binary_override
        .as_ref()
        .cloned()
        .or_else(|| override_path.map(PathBuf::from))
        .unwrap_or(options.executable);
    let mut command = Command::new(executable);
    let external_args = if keys {
        vec![OsString::from("keys")]
    } else {
        Vec::new()
    };
    command
        .args(if from_environment {
            &external_args
        } else if keys {
            &options.key_args
        } else {
            &options.audio_args
        })
        .envs(&options.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            error("Felan voice helper executable was not found")
        } else {
            error(e.to_string())
        }
    })?;
    let Some(stdin) = child.stdin.take() else {
        return Err(error("Felan voice helper input closed"));
    };
    let Some(stdout) = child.stdout.take() else {
        return Err(error("Felan voice helper output closed"));
    };
    let Some(stderr) = child.stderr.take() else {
        return Err(error("Felan voice helper output closed"));
    };
    let (input, receiver) = mpsc::unbounded_channel();
    let (shutdown, shutdown_receiver) = watch::channel(None);
    let (completion_sender, completion) = watch::channel(None);
    let core = Arc::new(Core {
        keys,
        state: Mutex::new(State {
            ready: false,
            closing: false,
            failure: None,
            audio_state: None,
            key_status: None,
            pending: BTreeMap::new(),
            listeners: Vec::new(),
            next_id: 0,
            queued_bytes: 0,
        }),
        input,
        shutdown,
        completion,
    });
    let weak = Arc::downgrade(&core);
    let output_core = weak.clone();
    let output = tokio::spawn(async move {
        let result = read_lines(
            stdout,
            MAX_LINE_BYTES,
            |line| {
                if let Some(core) = output_core.upgrade() {
                    match protocol::parse(line, keys) {
                        Some(event) => core.receive(event),
                        None => core.abort(error("Invalid Felan voice helper event")),
                    }
                }
            },
            || {
                if let Some(core) = output_core.upgrade() {
                    core.abort(error("Felan voice helper emitted an oversized event"));
                }
            },
        )
        .await;
        if result.is_err()
            && let Some(core) = output_core.upgrade()
        {
            core.abort(error("Felan voice helper output closed"));
        }
    });
    let log = options.on_log;
    let logs = tokio::spawn(async move {
        let _ = read_lines(
            stderr,
            8 * 1024,
            |line| {
                if let Some(log) = &log {
                    let line = String::from_utf8_lossy(line);
                    log(line.strip_suffix('\r').unwrap_or(&line).to_owned());
                }
            },
            || {},
        )
        .await;
    });
    tokio::spawn(async move {
        let mut result = run_child(&mut child, stdin, receiver, shutdown_receiver, &weak).await;
        if result.is_err() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
        }
        let output_done = finish_reader(output).await;
        let logs_done = finish_reader(logs).await;
        if (!output_done || !logs_done) && result.is_ok() {
            result = Err(error("Felan voice helper did not exit after being killed"));
        }
        completion_sender.send_replace(Some(result));
    });
    Ok(core)
}

async fn finish_reader(mut task: tokio::task::JoinHandle<()>) -> bool {
    if tokio::time::timeout(Duration::from_secs(1), &mut task)
        .await
        .is_ok()
    {
        return true;
    }
    task.abort();
    let _ = task.await;
    false
}

pub(super) fn platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}
pub(super) fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    }
}

async fn run_child(
    child: &mut Child,
    mut stdin: ChildStdin,
    mut input: mpsc::UnboundedReceiver<Vec<u8>>,
    mut shutdown: watch::Receiver<Option<bool>>,
    core: &Weak<Core>,
) -> VoiceResult<()> {
    let graceful = loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                break if changed.is_ok() { shutdown.borrow().unwrap_or(false) } else { false };
            }
            status = child.wait() => {
                if let Some(core) = core.upgrade() {
                    let description = match status {
                        Ok(status) => exit_description(status).await,
                        Err(e) => e.to_string(),
                    };
                    core.abort(error(format!("Felan voice helper exited ({description})")));
                }
                return Ok(());
            }
            bytes = input.recv() => {
                let Some(bytes) = bytes else { break false; };
                let length = bytes.len();
                let written = tokio::select! {
                    result = stdin.write_all(&bytes) => result,
                    changed = shutdown.changed() => {
                        break if changed.is_ok() { shutdown.borrow().unwrap_or(false) } else { false };
                    }
                };
                if let Some(core) = core.upgrade() {
                    let mut state = lock(&core.state);
                    state.queued_bytes = state.queued_bytes.saturating_sub(length);
                }
                if written.is_err() {
                    if let Some(core) = core.upgrade() { core.abort(error("Felan voice helper input closed")); }
                    break false;
                }
            }
        }
    };
    if graceful {
        let shutdown_write = async {
            while let Ok(bytes) = input.try_recv() {
                stdin.write_all(&bytes).await?;
            }
            stdin.write_all(b"{\"type\":\"shutdown\"}\n").await?;
            stdin.shutdown().await
        };
        let until = tokio::time::Instant::now() + Duration::from_secs(2);
        let _ = tokio::time::timeout_at(until, shutdown_write).await;
        if let Ok(result) = tokio::time::timeout_at(until, child.wait()).await {
            result.map_err(|e| error(e.to_string()))?;
            return Ok(());
        }
    }
    drop(stdin);
    terminate(child).await?;
    if let Ok(result) = tokio::time::timeout(Duration::from_secs(1), child.wait()).await {
        result.map_err(|e| error(e.to_string()))?;
        return Ok(());
    }
    child.start_kill().map_err(|e| error(e.to_string()))?;
    match tokio::time::timeout(Duration::from_secs(1), child.wait()).await {
        Ok(result) => result.map(|_| ()).map_err(|e| error(e.to_string())),
        Err(_) => Err(error("Felan voice helper did not exit after being killed")),
    }
}

#[cfg(unix)]
async fn terminate(child: &mut Child) -> VoiceResult<()> {
    if let Some(id) = child.id() {
        let mut command = Command::new("/bin/kill");
        command
            .args(["-TERM", &id.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut signaler = command.spawn().map_err(|e| error(e.to_string()))?;
        if tokio::time::timeout(Duration::from_secs(1), signaler.wait())
            .await
            .is_err()
        {
            let _ = signaler.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(1), signaler.wait()).await;
        }
    }
    Ok(())
}
#[cfg(not(unix))]
async fn terminate(child: &mut Child) -> VoiceResult<()> {
    child.start_kill().map_err(|e| error(e.to_string()))
}
async fn exit_description(status: std::process::ExitStatus) -> String {
    if let Some(code) = status.code() {
        return code.to_string();
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            let mut command = Command::new("/bin/kill");
            command
                .args(["-l", &signal.to_string()])
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            if let Ok(Ok(output)) =
                tokio::time::timeout(Duration::from_secs(1), command.output()).await
                && output.status.success()
            {
                let name = String::from_utf8_lossy(&output.stdout);
                let name = name.trim();
                if !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                {
                    return if name.starts_with("SIG") {
                        name.into()
                    } else {
                        format!("SIG{name}")
                    };
                }
            }
            return signal.to_string();
        }
    }
    "unknown".into()
}

pub(super) async fn read_lines<R: AsyncRead + Unpin>(
    mut reader: R,
    limit: usize,
    mut line: impl FnMut(&[u8]),
    mut oversized: impl FnMut(),
) -> io::Result<()> {
    let mut buffer = Vec::with_capacity(limit);
    let mut chunk = [0; 8192];
    let mut dropping = false;
    loop {
        let length = reader.read(&mut chunk).await?;
        if length == 0 {
            if !buffer.is_empty() {
                line(&buffer);
            }
            return Ok(());
        }
        let mut offset = 0;
        while offset < length {
            let end = chunk[offset..length]
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|i| offset + i);
            let boundary = end.unwrap_or(length);
            if !dropping {
                if buffer.len() + boundary - offset > limit {
                    buffer.clear();
                    dropping = true;
                    oversized();
                } else {
                    buffer.extend_from_slice(&chunk[offset..boundary]);
                }
            }
            if end.is_some() {
                if !dropping {
                    line(&buffer);
                }
                buffer.clear();
                dropping = false;
                offset = boundary + 1;
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::VecDeque,
        pin::Pin,
        task::{Context, Poll},
    };
    use tokio::io::ReadBuf;
    struct Chunks(VecDeque<Vec<u8>>);
    impl AsyncRead for Chunks {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            output: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if let Some(chunk) = self.0.pop_front() {
                output.put_slice(&chunk);
            }
            Poll::Ready(Ok(()))
        }
    }
    #[tokio::test]
    async fn original_line_recording_matches() {
        let recording = felan_json::parse(include_str!("../../tests/recording.json")).unwrap();
        for (index, case) in recording["lineCases"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let chunks = case["chunks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap().as_bytes().to_vec())
                .collect();
            let events = Mutex::new(Vec::new());
            read_lines(
                Chunks(chunks),
                case["limit"].as_u64().unwrap() as usize,
                |line| lock(&events).push(json!({"line":line})),
                || lock(&events).push(json!({"oversized":true})),
            )
            .await
            .unwrap();
            assert_eq!(json!(*lock(&events)), case["events"], "line case {index}");
        }
    }
}
