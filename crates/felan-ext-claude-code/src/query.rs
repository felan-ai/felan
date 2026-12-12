use crate::{
    detect::{DetectedClaudeCodeCli, js_space},
    lines::Lines,
    logging::CliLog,
    mcp::Bridge,
};
use felan_runtime::CancellationToken;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ffi::OsString,
    io,
    path::Path,
    process::{ExitStatus, Stdio},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStderr, ChildStdin, Command},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(15);
const EXIT_GRACE: Duration = Duration::from_millis(250);
const KILL_GRACE: Duration = Duration::from_secs(2);
const MAX_LINE_BYTES: usize = 32 * 1024 * 1024;
const MAX_BUFFERED_BYTES: usize = MAX_LINE_BYTES * 2;
const MAX_STDERR_CHARS: usize = 8_192;
const MAX_STDERR_BYTES: usize = MAX_STDERR_CHARS * 4;
pub(crate) type Observer = Box<dyn Fn(&Value) -> bool + Send + Sync>;
pub(crate) type Environment = HashMap<OsString, OsString>;

fn args(options: &Value, mcp: Option<&Value>) -> Vec<String> {
    let mut args = [
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
    ]
    .map(str::to_owned)
    .to_vec();
    if options["thinking"]["type"] == "disabled" {
        args.push("--thinking=disabled".into());
    }
    for (name, flag) in [
        ("effort", "effort"),
        ("maxTurns", "max-turns"),
        ("model", "model"),
        ("debugFile", "debug-file"),
    ] {
        match &options[name] {
            Value::String(s) if !s.is_empty() => args.push(format!("--{flag}={s}")),
            Value::Number(n) if n.as_i64() != Some(0) => args.push(format!("--{flag}={n}")),
            _ => {}
        }
    }
    if options["debugFile"].as_str().is_none_or(str::is_empty) && options["debug"] == true {
        args.push("--debug".into());
    }
    if let Some(resume) = options["resume"].as_str().filter(|s| !s.is_empty()) {
        args.push(format!("--resume={resume}"));
    }
    if let Some(skills) = options["skills"].as_array().filter(|v| !v.is_empty()) {
        let skills: Vec<_> = skills
            .iter()
            .filter_map(Value::as_str)
            .map(|name| format!("Skill({name})"))
            .collect();
        args.push(format!("--allowedTools={}", skills.join(",")));
    }
    let list = |key: &str| {
        options[key].as_array().map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",")
        })
    };
    if let Some(tools) = list("tools") {
        args.push(format!("--tools={tools}"));
    }
    if let Some(config) = mcp {
        args.extend(["--mcp-config".into(), felan_json::to_string(config)]);
    }
    if let Some(sources) = list("settingSources") {
        args.push(format!("--setting-sources={sources}"));
    }
    if options["strictMcpConfig"] == true {
        args.push("--strict-mcp-config".into());
    }
    if let Some(mode) = options["permissionMode"].as_str().filter(|s| !s.is_empty()) {
        args.push(format!("--permission-mode={mode}"));
    }
    if options["includePartialMessages"] == true {
        args.push("--include-partial-messages".into());
    }
    if options["persistSession"] == false {
        args.push("--no-session-persistence".into());
    }
    if options["settings"].is_object() {
        args.extend([
            "--settings".into(),
            felan_json::to_string(&options["settings"]),
        ]);
    }
    if let Some(extra) = options["extraArgs"].as_object() {
        for (name, value) in extra {
            if value.is_null() {
                args.push(format!("--{name}"));
            } else if let Some(s) = value.as_str() {
                args.push(format!("--{name}={s}"));
            }
        }
    }
    args
}

fn initialize(options: &Value) -> Value {
    let mut request = json!({"subtype":"initialize"});
    if let Some(text) = options["systemPrompt"].as_str() {
        request["systemPrompt"] = json!([text]);
    } else if let Some(append) = options["systemPrompt"]["append"].as_str() {
        request["appendSystemPrompt"] = json!(append);
    }
    if let Some(skills) = options.get("skills") {
        request["skills"] = skills.clone();
    }
    request
}

fn describe_options(version: &str, detail: &str) -> String {
    let stop = if detail.ends_with('.') { "" } else { "." };
    format!(
        "Claude Code {version} did not accept Felan's options: {detail}{stop}\nClaude models are unavailable in Felan until this is fixed. Other providers still work.\nPlease report it: https://github.com/felan-ai/felan/issues/new"
    )
}

fn diagnostic(stderr: &[u8], fallback: &str) -> String {
    static VT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").unwrap()
    });
    static CREDENTIAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i-u:\b(?:sk-ant-|Bearer\s+))\S+").unwrap());
    static CONTROL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").unwrap());
    let stderr = String::from_utf8_lossy(stderr);
    let mut chars = 0;
    let end = stderr
        .char_indices()
        .find_map(|(i, c)| {
            chars += c.len_utf16();
            (chars > MAX_STDERR_CHARS).then_some(i)
        })
        .unwrap_or(stderr.len());
    for line in stderr[..end].lines().chain([fallback]) {
        let vt = VT.replace_all(line, "");
        let control = CONTROL.replace_all(&vt, "");
        let redacted = CREDENTIAL.replace_all(&control, "[redacted]");
        let text = redacted.trim_matches(js_space);
        if !text.is_empty() {
            return text
                .chars()
                .scan(0, |len, c| {
                    *len += c.len_utf16();
                    (*len <= 240).then_some(c)
                })
                .collect();
        }
    }
    "unknown response".into()
}

type ControlResult = Result<Value, String>;
struct Shared {
    version: String,
    input: tokio::sync::Mutex<Option<ChildStdin>>,
    pending: Mutex<HashMap<String, oneshot::Sender<ControlResult>>>,
    terminal: Mutex<Option<String>>,
    failed_protocol: AtomicBool,
    abort: CancellationToken,
    stderr: Mutex<Vec<u8>>,
    stop: CancellationToken,
    sent: AtomicUsize,
    results: AtomicUsize,
    unread: AtomicUsize,
    input_done: AtomicBool,
}

impl Shared {
    fn error(&self, detail: &str) -> String {
        describe_options(
            &self.version,
            &diagnostic(&self.stderr.lock().unwrap(), detail),
        )
    }

    async fn send(&self, data: &Value) -> io::Result<()> {
        let mut data = felan_json::to_string(data);
        data.push('\n');
        tokio::select! {
            _ = self.stop.cancelled() => Err(io::Error::new(io::ErrorKind::BrokenPipe, "Claude Code input is closed")),
            write = timeout(CONTROL_TIMEOUT, async {
                let mut input = self.input.lock().await;
                let input = input.as_mut().ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Claude Code input is closed"))?;
                input.write_all(data.as_bytes()).await
            }) => write.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Claude Code input stalled"))?,
        }
    }

    async fn maybe_end_input(&self) {
        if self.input_done.load(Ordering::Acquire)
            && self.results.load(Ordering::Acquire) >= self.sent.load(Ordering::Acquire)
        {
            self.input.lock().await.take();
        }
    }
}

struct Pending<'a>(&'a Shared, String);
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.pending.lock().unwrap().remove(&self.1);
    }
}

pub(crate) struct Query {
    state: Arc<Shared>,
    output: mpsc::Receiver<(Value, OwnedSemaphorePermit)>,
    task: Option<JoinHandle<()>>,
}

impl Query {
    pub(crate) fn spawn(
        cli: &DetectedClaudeCodeCli,
        cwd: &Path,
        env: &Environment,
        options: &Value,
        bridge: Option<Bridge>,
        observer: Option<Observer>,
        cli_log: Option<CliLog>,
    ) -> Result<Self, String> {
        let mcp = bridge.as_ref().map(|b| &b.config);
        let mut child = Command::new(&cli.path)
            .args(args(options, mcp))
            .current_dir(cwd)
            .env_clear()
            .envs(env)
            .env_remove("NODE_OPTIONS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                describe_options(
                    &cli.version,
                    &diagnostic(&[], &format!("spawn {} {e}", cli.path.display())),
                )
            })?;
        let state = Arc::new(Shared {
            version: cli.version.clone(),
            input: tokio::sync::Mutex::new(child.stdin.take()),
            pending: Mutex::new(HashMap::new()),
            terminal: Mutex::new(None),
            failed_protocol: AtomicBool::new(false),
            abort: CancellationToken::new(),
            stderr: Mutex::new(Vec::new()),
            stop: CancellationToken::new(),
            sent: AtomicUsize::new(0),
            results: AtomicUsize::new(0),
            unread: AtomicUsize::new(0),
            input_done: AtomicBool::new(false),
        });
        let (sender, output) = mpsc::channel(4096);
        let task = tokio::spawn(supervise(
            child,
            state.clone(),
            sender,
            bridge,
            observer,
            cli_log,
        ));
        Ok(Self {
            state,
            output,
            task: Some(task),
        })
    }

    pub(crate) async fn control(&self, request: Value) -> ControlResult {
        let (send, receive) = oneshot::channel();
        let id = uuid::Uuid::new_v4().to_string();
        {
            let mut pending = self.state.pending.lock().unwrap();
            if self.state.stop.is_cancelled() {
                return Err(self
                    .state
                    .terminal
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| "Claude Code session closed".into()));
            }
            pending.insert(id.clone(), send);
        }
        let guard = Pending(&self.state, id);
        let subtype = request["subtype"].as_str().unwrap_or_default().to_owned();
        let row = json!({"type":"control_request","request_id":guard.1,"request":request});
        timeout(CONTROL_TIMEOUT, async {
            if let Err(e) = self.state.send(&row).await
                && e.kind() != io::ErrorKind::BrokenPipe
            {
                return Err(e.to_string());
            }
            receive
                .await
                .unwrap_or_else(|_| Err("Claude Code session closed".into()))
        })
        .await
        .unwrap_or_else(|_| Err(format!("no response to {subtype}")))
    }

    pub(crate) async fn models(&self, options: &Value) -> Result<Vec<Value>, String> {
        let models = self.control(initialize(options)).await.map_err(|e| {
            if self.state.terminal.lock().unwrap().as_ref() == Some(&e) {
                e
            } else {
                self.state.error(&e)
            }
        })?;
        models["models"]
            .as_array()
            .filter(|a| a.iter().all(|r| r["value"].is_string()))
            .cloned()
            .ok_or_else(|| {
                self.state
                    .error("initialize returned an invalid model list")
            })
    }

    pub(crate) async fn prompt(&self, content: Value, priority: bool) -> Result<(), String> {
        let content = match content {
            Value::String(text) => json!([{"type":"text","text":text}]),
            other => other,
        };
        let mut row = json!({"session_id":"","type":"user","message":{"role":"user","content":content},"parent_tool_use_id":null});
        if priority {
            row["priority"] = "next".into();
        } else {
            self.state.sent.fetch_add(1, Ordering::AcqRel);
        }
        self.state.send(&row).await.map_err(|e| e.to_string())?;
        if priority {
            self.control(json!({"subtype":"get_settings"})).await?;
        }
        Ok(())
    }

    pub(crate) async fn end_input(&self) {
        self.state.input_done.store(true, Ordering::Release);
        self.state.maybe_end_input().await;
    }

    pub(crate) fn has_unread_turn(&self) -> bool {
        self.state.unread.load(Ordering::Acquire) > 0
    }

    pub(crate) async fn next(&mut self) -> Result<Option<Value>, String> {
        if let Some((row, _)) = self.output.recv().await {
            if row["type"] != "system" {
                self.state.unread.fetch_sub(1, Ordering::AcqRel);
            }
            if !self.state.failed_protocol.load(Ordering::Acquire)
                && !self.state.abort.is_cancelled()
            {
                return Ok(Some(row));
            }
            self.output.close();
            while self.output.try_recv().is_ok() {}
            if self.state.abort.is_cancelled() {
                return Err("Claude Code query aborted".into());
            }
        }
        match self.state.terminal.lock().unwrap().clone() {
            Some(err) => Err(err),
            None => Ok(None),
        }
    }

    pub(crate) async fn close(mut self) {
        self.state.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        if self.task.is_some() {
            self.state.abort.cancel();
        }
    }
}

async fn capture_stderr(mut pipe: ChildStderr, shared: Arc<Shared>, log: Option<CliLog>) {
    let mut chunk = [0; 4096];
    while let Ok(n @ 1..) = pipe.read(&mut chunk).await {
        if let Some(log) = &log {
            log.stderr(&String::from_utf8_lossy(&chunk[..n]));
        }
        let mut stderr = shared.stderr.lock().unwrap();
        let count = n.min(MAX_STDERR_BYTES - stderr.len());
        stderr.extend_from_slice(&chunk[..count]);
    }
}

async fn supervise(
    mut child: Child,
    shared: Arc<Shared>,
    sender: mpsc::Sender<(Value, OwnedSemaphorePermit)>,
    _bridge: Option<Bridge>,
    observer: Option<Observer>,
    cli_log: Option<CliLog>,
) {
    let stderr = child.stderr.take().expect("piped stderr");
    let mut stderr = tokio::spawn(capture_stderr(stderr, shared.clone(), cli_log));
    let mut stdout = Lines::new(child.stdout.take().expect("piped stdout"), MAX_LINE_BYTES);
    let bytes = Arc::new(Semaphore::new(MAX_BUFFERED_BYTES));
    let mut saw_message = false;
    let mut status = None;
    let mut eof = false;
    let mut deadline = None;
    let mut protocol_failure = None;
    while !(eof && status.is_some()) {
        tokio::select! {
            biased;
            _ = shared.abort.cancelled() => break,
            _ = shared.stop.cancelled() => break,
            _ = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => break,
            line = stdout.next(), if !eof => match line {
                Ok(Some(line)) => {
                    match process_line(&line, &shared, &sender, &bytes, &mut saw_message, observer.as_ref()).await {
                        Ok(true) => break,
                        Ok(false) => {},
                        Err(error) => { protocol_failure = Some(error); break; }
                    }
                }
                Ok(None) => eof = true,
                Err(error) => { protocol_failure = Some(error.to_string()); break; }
            },
            exit = child.wait(), if status.is_none() => {
                status = Some(exit);
                deadline = Some(Instant::now() + EXIT_GRACE);
            }
        }
    }
    if status.is_some() {
        let remaining = deadline
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(Instant::now());
        if timeout(remaining, &mut stderr).await.is_err() {
            stderr.abort();
        }
    } else {
        let _ = tokio::task::yield_now().await;
        stderr.abort();
    }
    {
        let mut pending = shared.pending.lock().unwrap();
        let invalid_frame = protocol_failure.is_some();
        let error = if shared.abort.is_cancelled() {
            Some("Claude Code query aborted".into())
        } else if let Some(detail) = protocol_failure {
            Some(shared.error(&detail))
        } else if let Some(status) = status.as_ref() {
            let exit = match status {
                Ok(status) => describe_exit(*status),
                Err(err) => err.to_string(),
            };
            if shared.stop.is_cancelled() {
                None
            } else if !saw_message || !pending.is_empty() {
                Some(shared.error(&exit))
            } else if !status.as_ref().is_ok_and(ExitStatus::success)
                || shared.results.load(Ordering::Acquire) == 0
                || !shared.input_done.load(Ordering::Acquire)
            {
                Some(diagnostic(&shared.stderr.lock().unwrap(), &exit))
            } else {
                None
            }
        } else {
            None
        };
        *shared.terminal.lock().unwrap() = error.clone();
        shared
            .failed_protocol
            .store(invalid_frame, Ordering::Release);
        shared.stop.cancel();
        for (_, wait) in pending.drain() {
            let _ = wait.send(Err(error
                .clone()
                .unwrap_or_else(|| "Claude Code session closed".into())));
        }
    }
    drop(sender);
    shared.input.lock().await.take();
    if status.is_none() {
        terminate(&mut child).await;
    }
}

async fn process_line(
    line: &[u8],
    shared: &Shared,
    sender: &mpsc::Sender<(Value, OwnedSemaphorePermit)>,
    bytes: &Arc<Semaphore>,
    saw_message: &mut bool,
    observer: Option<&Observer>,
) -> Result<bool, String> {
    let text = String::from_utf8_lossy(line);
    if text.trim_matches(js_space).is_empty() {
        return Ok(false);
    }
    let row = felan_json::parse(&text).map_err(|_| "expected a stream-JSON message")?;
    let ty = row["type"]
        .as_str()
        .ok_or("unrecognized stream-JSON message")?;
    let valid = match ty {
        "control_response" => {
            let r = &row["response"];
            let id = r["request_id"].as_str().ok_or("invalid control response")?;
            let result = match r["subtype"].as_str() {
                Some("success") => Ok(r["response"].clone()),
                Some("error") => Err(r["error"]
                    .as_str()
                    .unwrap_or("control request failed")
                    .into()),
                _ => return Err("invalid control response".into()),
            };
            if let Some(wait) = shared.pending.lock().unwrap().remove(id) {
                let _ = wait.send(result);
            }
            return Ok(false);
        }
        "control_request" => {
            let id = row["request_id"]
                .as_str()
                .filter(|_| row["request"]["subtype"].is_string())
                .ok_or("invalid control request")?;
            let _ = shared.send(&json!({"type":"control_response","response":{"subtype":"error","request_id":id,"error":"Unsupported Claude Code control request"}})).await;
            return Ok(false);
        }
        "system" => row["subtype"].is_string(),
        "assistant" => row["message"]["content"]
            .as_array()
            .is_some_and(|a| a.iter().all(|b| b["type"].is_string())),
        "user" => row["message"].is_object(),
        "stream_event" => row["event"]["type"].is_string(),
        "rate_limit_event" => row["rate_limit_info"].is_object(),
        "result" => row["subtype"].is_string() && row.get("result").is_none_or(Value::is_string),
        _ => return Ok(false),
    };
    if !valid {
        return Err("unrecognized stream-JSON message".into());
    }
    *saw_message = true;
    if observer.is_some_and(|observe| observe(&row)) {
        return Ok(true);
    }
    let result = ty == "result";
    if ty != "system" {
        shared.unread.fetch_add(1, Ordering::AcqRel);
    }
    let limit = "stream-JSON output exceeded the buffer limit";
    let capacity = bytes
        .clone()
        .try_acquire_many_owned((text.len() + 1) as u32)
        .map_err(|_| limit)?;
    sender.try_send((row, capacity)).map_err(|_| limit)?;
    if result {
        shared.results.fetch_add(1, Ordering::AcqRel);
        shared.maybe_end_input().await;
    }
    Ok(false)
}

fn describe_exit(status: ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return match sig {
                2 => "process exited on SIGINT".into(),
                9 => "process exited on SIGKILL".into(),
                15 => "process exited on SIGTERM".into(),
                other => format!("process exited on signal {other}"),
            };
        }
    }
    format!("process exited with code {}", status.code().unwrap_or(1))
}

async fn terminate(child: &mut Child) {
    if timeout(EXIT_GRACE, child.wait()).await.is_ok() {
        return;
    }
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        let _ = timeout(
            EXIT_GRACE,
            Command::new("/bin/kill")
                .args(["-TERM", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await;
        if timeout(KILL_GRACE, child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.kill().await;
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn original_stream_json_matrix() {
        let rows = felan_json::parse(include_str!("../tests/cli-query.json")).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cli = DetectedClaudeCodeCli {
            path: tmp.path().join("claude"),
            version: "2.1.332".into(),
        };
        let node = std::env::split_paths(&std::env::var_os("PATH").expect("Node on PATH"))
            .map(|dir| dir.join("node"))
            .find(|path| path.is_absolute() && path.is_file())
            .expect("Node on PATH");
        let fixture = include_str!("../tests/fake-claude.mjs")
            .replace("#!/usr/bin/env node", &format!("#!{}", node.display()));
        for path in [&cli.path, &tmp.path().join("agy")] {
            fs::write(path, &fixture).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut jobs = tokio::task::JoinSet::new();
        for case in rows.as_array().unwrap().iter().cloned() {
            let cli = cli.clone();
            let cwd = tmp.path().to_owned();
            jobs.spawn(async move {
                let name = case["name"].as_str().unwrap();
                let log = cwd.join(format!("{name}.jsonl"));
                let mut env: Environment = [
                    ("HOME", cwd.as_os_str()), ("TMPDIR", cwd.as_os_str()), ("PATH", cwd.as_os_str()),
                    ("FELAN_DEPENDENCY_INSTALLS", "deny".as_ref()), ("FAKE_CLAUDE_RECORD", log.as_os_str()),
                    ("NODE_OPTIONS", "--this-option-must-not-be-inherited".as_ref()),
                ].map(|(k, v)| (k.into(), v.into())).into_iter().collect();
                if let Some(mode) = case["mode"].as_str() { env.insert("FAKE_CLAUDE_MODE".into(), mode.into()); }
                let opts = &case["options"];
                let mut query = Query::spawn(&cli, &cwd, &env, opts, None, None, None).unwrap();
                let models = query.models(opts).await;
                let mut rows = Vec::new();
                let outcome = async {
                    models.as_ref().map_err(Clone::clone)?;
                    if case["prompt"].is_null() { return Ok::<(), String>(()); }
                    query.prompt(case["prompt"].clone(), false).await?;
                    query.end_input().await;
                    while let Some(row) = query.next().await? {
                        if row["type"] == "system" {
                            if name == "interrupt" {
                                query.control(json!({"subtype":"apply_flag_settings","settings":{"effortLevel":"high"}})).await?;
                                query.control(json!({"subtype":"interrupt"})).await?;
                            } else if name == "abort" { query.state.abort.cancel(); }
                        }
                        rows.push(row);
                    }
                    Ok(())
                }.await;
                query.close().await;
                let calls: Vec<_> = fs::read_to_string(log).unwrap().lines().map(|line| {
                    let mut row = felan_json::parse(line).unwrap();
                    if let Some(v) = row.as_object_mut().filter(|v| v.contains_key("cwd")) {
                        v.shift_remove("pid"); v.insert("cwd".into(), "$cwd".into());
                    }
                    if row["input"]["request_id"].is_string() { row["input"]["request_id"] = "$request".into(); }
                    row
                }).collect();
                assert_eq!(json!(outcome.err()), case["error"], "{name}: error");
                assert_eq!(json!(models.ok()), case["models"], "{name}: models");
                assert_eq!(json!(rows), case["rows"], "{name}: output");
                assert_eq!(json!(calls), case["calls"], "{name}: input");
            });
        }
        while let Some(job) = jobs.join_next().await {
            job.unwrap();
        }
    }
}
