use crate::*;
use async_trait::async_trait;
use nix::{
    errno::Errno,
    sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, kill, sigaction},
    unistd::{Pid, setsid},
};
use std::{
    collections::VecDeque,
    future::pending,
    io,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, Command},
    sync::{Mutex, OnceCell, watch},
    time::{Instant, sleep_until, timeout},
};

fn invalid_arg(message: String) -> Error {
    Error::System {
        code: "ERR_INVALID_ARG_VALUE".into(),
        message,
    }
}
fn check_string(value: &str, field: &str) -> Result<()> {
    if !value.contains('\0') {
        return Ok(());
    }
    let quote = if !value.contains('\'') {
        '\''
    } else if !value.contains('"') {
        '"'
    } else if !value.contains('`') && !value.contains("${") {
        '`'
    } else {
        '\''
    };
    let mut repr = String::from(quote);
    for c in value.chars() {
        match c {
            '\n' => repr.push_str("\\n"),
            '\r' => repr.push_str("\\r"),
            '\t' => repr.push_str("\\t"),
            '\u{8}' => repr.push_str("\\b"),
            '\u{c}' => repr.push_str("\\f"),
            '\\' => repr.push_str("\\\\"),
            c if c == quote => {
                repr.push('\\');
                repr.push(c)
            }
            c if c.is_control() && (c as u32) < 256 => {
                repr.push_str(&format!("\\x{:02X}", c as u32))
            }
            c => repr.push(c),
        }
        if repr.encode_utf16().count() > 128 {
            break;
        }
    }
    repr.push(quote);
    let units: Vec<_> = repr.encode_utf16().collect();
    if units.len() > 128 {
        repr = format!("{}...", String::from_utf16_lossy(&units[..128]))
    }
    Err(invalid_arg(format!(
        "The {field} must be a string without null bytes. Received {repr}"
    )))
}
fn check_file(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(invalid_arg(
            "The argument 'file' cannot be empty. Received ''".into(),
        ));
    }
    check_string(name, "argument 'file'")
}
fn command(
    name: &str,
    args: &[String],
    cwd: &Path,
    env: &Environment,
    stdin: bool,
) -> Result<Child> {
    check_file(name)?;
    for (i, arg) in args.iter().enumerate() {
        if arg.contains('\0') {
            check_string(arg, &format!("argument 'args[{i}]'"))?
        }
    }
    for (key, value) in env {
        if key.contains('\0') || value.contains('\0') {
            let field = format!("property 'options.env['{key}']'");
            check_string(key, &field)?;
            check_string(value, &field)?
        }
    }
    let mut cmd = Command::new(name);
    if std::env::var_os("AGENT_BROWSER_IDLE_TIMEOUT_MS").is_none() {
        cmd.env("AGENT_BROWSER_IDLE_TIMEOUT_MS", "600000");
    }
    cmd.args(args)
        .current_dir(cwd)
        .envs(env)
        .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    start_in_new_session(&mut cmd);
    Ok(cmd.spawn()?)
}

/// Node starts a detached child in its own session with default signal dispositions.
/// A disposition the daemon inherited as ignored, such as SIGHUP under nohup, would
/// otherwise pass to the child.
#[expect(
    unsafe_code,
    reason = "setsid and sigaction must run in the child between fork and exec"
)]
fn start_in_new_session(cmd: &mut Command) {
    // SAFETY: the closure runs in the forked child before exec and calls only setsid and
    // sigaction, which are async-signal-safe. It allocates nothing and takes no locks.
    unsafe {
        cmd.pre_exec(|| {
            setsid()?;
            let default = SigAction::new(SigHandler::SigDfl, SaFlags::empty(), SigSet::empty());
            for signal in Signal::iterator() {
                if !matches!(signal, Signal::SIGKILL | Signal::SIGSTOP) {
                    sigaction(signal, &default)?;
                }
            }
            Ok(())
        });
    }
}
fn spawn_error(name: &str, e: &io::Error) -> String {
    if let Some(n) = e.raw_os_error() {
        format!("spawn {name} {:?}", Errno::from_raw(n))
    } else {
        e.to_string()
    }
}
fn send(pid: Option<u32>, sig: Signal, reaped: bool) -> Result<()> {
    send_with(pid, sig, reaped, kill)
}
fn send_with(
    pid: Option<u32>,
    sig: Signal,
    reaped: bool,
    mut deliver: impl FnMut(Pid, Signal) -> nix::Result<()>,
) -> Result<()> {
    let Some(pid) = pid.filter(|p| *p > 1) else {
        return Ok(());
    };
    match deliver(Pid::from_raw(-(pid as i32)), sig) {
        Ok(()) => Ok(()),
        Err(Errno::ESRCH | Errno::EPERM) if reaped => Ok(()),
        Err(Errno::ESRCH | Errno::EPERM) => match deliver(Pid::from_raw(pid as i32), sig) {
            Ok(()) | Err(Errno::ESRCH | Errno::EPERM) => Ok(()),
            Err(e) => Err(Error::Io(e.into())),
        },
        Err(e) => Err(Error::Io(e.into())),
    }
}
fn code(s: ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(15))
}
async fn cancelled(token: Option<&CancellationToken>) {
    match token {
        Some(s) => s.cancelled().await,
        None => pending().await,
    }
}
async fn deadline(when: Option<Instant>) {
    if let Some(t) = when {
        sleep_until(t).await
    } else {
        pending().await
    }
}
async fn read_pipe<R: AsyncRead + Unpin>(
    pipe: &mut Option<R>,
    buf: &mut [u8],
) -> io::Result<usize> {
    match pipe {
        Some(p) => p.read(buf).await,
        None => pending().await,
    }
}
pub(crate) fn decode(bytes: &[u8], partial: bool) -> (String, &[u8]) {
    let mut text = String::new();
    let mut rest = bytes;
    while let Err(e) = std::str::from_utf8(rest) {
        let (valid, bad) = rest.split_at(e.valid_up_to());
        text.push_str(std::str::from_utf8(valid).unwrap_or_default());
        if let Some(n) = e.error_len() {
            text.push('\u{fffd}');
            rest = &bad[n..]
        } else {
            if !partial {
                text.push('\u{fffd}');
                return (text, &[]);
            }
            return (text, bad);
        }
    }
    text.push_str(std::str::from_utf8(rest).unwrap_or_default());
    (text, &[])
}
pub(crate) async fn capture(
    name: &str,
    args: &[String],
    cwd: &Path,
    env: &Environment,
    o: &ExecOptions,
) -> Result<ExecResult> {
    capture_inner(name, args, cwd, env, o, None).await
}
pub(crate) async fn capture_default_shell(
    text: &str,
    cwd: &Path,
    o: &ShellOptions,
) -> Result<ExecResult> {
    capture_inner(
        "/bin/sh",
        &["-c".into(), text.into()],
        cwd,
        &o.env,
        &o.exec,
        Some(text),
    )
    .await
}
async fn capture_inner(
    name: &str,
    args: &[String],
    cwd: &Path,
    env: &Environment,
    o: &ExecOptions,
    original_file: Option<&str>,
) -> Result<ExecResult> {
    if o.signal
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        return Ok(ExecResult {
            stdout: String::new(),
            stderr: String::new(),
            code: 143,
            killed: true,
            truncated: None,
        });
    }
    const MAX: usize = 536_870_888;
    if o.max_buffer.is_some_and(|n| n > MAX) {
        return Err(Error::message(format!(
            "maxBuffer must be an integer between 0 and {MAX} bytes"
        )));
    }
    crate::files::bound("maxOutputBytes", o.max_output_bytes)?;
    if let Some(text) = original_file {
        check_file(text)?
    }
    let child = match command(name, args, cwd, env, false) {
        Ok(c) => c,
        Err(Error::Io(e)) if e.raw_os_error().is_some() => {
            return Ok(ExecResult {
                stdout: String::new(),
                stderr: spawn_error(name, &e),
                code: -e.raw_os_error().unwrap_or(1),
                killed: false,
                truncated: None,
            });
        }
        Err(e) => return Err(e),
    };
    tokio::spawn(collect(child, o.clone()))
        .await
        .map_err(|e| Error::message(e.to_string()))?
}
fn node_timer(ms: u64) -> Duration {
    Duration::from_millis(if ms > i32::MAX as u64 { 1 } else { ms })
}
async fn collect(mut child: Child, o: ExecOptions) -> Result<ExecResult> {
    let pid = child.id();
    let (mut stdout, mut stderr) = (child.stdout.take(), child.stderr.take());
    let mut output = [vec![], vec![]];
    let limit = o
        .max_buffer
        .unwrap_or(usize::MAX)
        .min(o.max_output_bytes.unwrap_or(usize::MAX));
    let (mut total, mut truncated, mut overflow, mut killed) = (0usize, false, false, false);
    let mut exit = None;
    let mut cutoff = o
        .timeout
        .filter(|t| *t > 0)
        .map(|t| Instant::now() + node_timer(t));
    let mut force = None;
    let (mut ob, mut eb) = ([0; 16384], [0; 16384]);
    while stdout.is_some() || stderr.is_some() || exit.is_none() {
        let data = tokio::select! {
            n = read_pipe(&mut stdout,&mut ob) => {let n=n?;if n==0{stdout=None;continue}Some((0,&ob[..n]))},
            n = read_pipe(&mut stderr,&mut eb) => {let n=n?;if n==0{stderr=None;continue}Some((1,&eb[..n]))},
            status=child.wait(),if exit.is_none()=>{exit=Some(status?);continue},
            ()=cancelled(o.signal.as_ref()),if !killed=>None,
            ()=deadline(cutoff)=>{cutoff=None;None},
            ()=deadline(force)=>{send(pid,Signal::SIGKILL,exit.is_some())?;force=None;continue}
        };
        if let Some((stream, data)) = data {
            let keep = limit.saturating_sub(total).min(data.len());
            output[stream].extend_from_slice(&data[..keep]);
            truncated |= keep < data.len();
            total = total.saturating_add(data.len());
            if o.max_buffer.is_none_or(|n| total <= n) {
                continue;
            }
            overflow = true;
            stdout = None;
            stderr = None;
        }
        if !killed {
            killed = true;
            cutoff = None;
            send(pid, Signal::SIGTERM, exit.is_some())?;
            force = Some(Instant::now() + Duration::from_secs(1))
        }
    }
    if killed {
        send(pid, Signal::SIGKILL, exit.is_some())?
    }
    let exit = exit.and_then(|s| s.code()).unwrap_or(0);
    Ok(ExecResult {
        stdout: decode(&output[0], truncated).0,
        stderr: decode(&output[1], truncated).0,
        code: if overflow {
            if exit == 0 { 1 } else { exit }
        } else if killed {
            143
        } else {
            exit
        },
        killed,
        truncated: truncated.then_some(true),
    })
}
const MAX_OUTPUT: usize = 8 * 1024 * 1024;
#[derive(Default)]
struct State {
    buf: VecDeque<u8>,
    end: u64,
    code: Option<i32>,
    disposed: bool,
}
pub(crate) struct Output(watch::Sender<State>);
impl Default for Output {
    fn default() -> Self {
        Self(watch::channel(State::default()).0)
    }
}
impl Output {
    pub(crate) fn append(&self, b: &[u8]) {
        self.0.send_modify(|s| {
            if s.disposed || s.code.is_some() {
                return;
            }
            s.end += b.len() as u64;
            let drop = s
                .buf
                .len()
                .saturating_add(b.len())
                .saturating_sub(MAX_OUTPUT)
                .min(s.buf.len());
            s.buf.drain(..drop);
            s.buf.extend(&b[b.len().saturating_sub(MAX_OUTPUT)..]);
        })
    }
    pub(crate) fn complete(&self, code: i32) {
        self.0.send_modify(|s| {
            s.code.get_or_insert(code);
        })
    }
    fn dispose(&self) {
        self.0.send_modify(|s| {
            s.disposed = true;
            s.buf = VecDeque::new()
        })
    }
    fn running(&self) -> bool {
        self.0.borrow().code.is_none()
    }
    async fn wait_exit(&self) -> bool {
        let mut r = self.0.subscribe();
        timeout(Duration::from_secs(1), r.wait_for(|s| s.code.is_some()))
            .await
            .is_ok()
    }
    async fn read(&self, offset: u64, o: &ProcessReadOptions) -> ProcessSnapshot {
        let mut rx = self.0.subscribe();
        let wait = {
            let s = rx.borrow_and_update();
            s.code.is_none() && offset >= s.end && o.wait_ms > 0
        };
        if wait {
            tokio::select! {_=timeout(node_timer(o.wait_ms),rx.changed())=>(),()=cancelled(o.signal.as_ref())=>()}
        }
        let s = rx.borrow();
        let n = s
            .end
            .saturating_sub(offset)
            .min(s.buf.len() as u64)
            .min(o.max_bytes.unwrap_or(usize::MAX) as u64) as usize;
        ProcessSnapshot {
            output: s.buf.range(s.buf.len() - n..).copied().collect(),
            next_offset: s.end,
            running: s.code.is_none(),
            exit_code: s.code,
            signal: None,
        }
    }
}
pub(crate) enum Input {
    Pipe(ChildStdin),
    Terminal(Arc<crate::terminal::TerminalIo>),
}
pub(crate) struct Handle {
    pid: Option<u32>,
    pub(crate) output: Arc<Output>,
    stderr: Option<Arc<Output>>,
    pub(crate) input: Mutex<Option<Input>>,
    pub(crate) reaped: AtomicBool,
    terminating: AtomicBool,
    disposed: AtomicBool,
    #[cfg(target_os = "linux")]
    pub(crate) slave_close_error: std::sync::OnceLock<Errno>,
    termination: OnceCell<std::result::Result<(), String>>,
}
impl Handle {
    pub(crate) fn new(pid: Option<u32>, input: Option<Input>, stdio: bool) -> Self {
        Self {
            pid,
            input: Mutex::new(input),
            stderr: stdio.then(|| Arc::new(Output::default())),
            output: Arc::default(),
            reaped: AtomicBool::new(false),
            terminating: AtomicBool::new(false),
            disposed: AtomicBool::new(false),
            #[cfg(target_os = "linux")]
            slave_close_error: Default::default(),
            termination: OnceCell::new(),
        }
    }
    fn complete(&self, code: i32) {
        self.output.complete(code);
        if let Some(s) = &self.stderr {
            s.complete(code)
        }
    }
    async fn stop(&self, signal: TerminationSignal) -> Result<()> {
        if !self.output.running() {
            return Ok(());
        }
        self.terminating.store(true, Ordering::SeqCst);
        if signal != TerminationSignal::Kill {
            send(
                self.pid,
                Signal::SIGTERM,
                self.reaped.load(Ordering::SeqCst),
            )?;
            if self.output.wait_exit().await {
                return Ok(());
            }
        }
        send(
            self.pid,
            Signal::SIGKILL,
            self.reaped.load(Ordering::SeqCst),
        )?;
        if !self.output.wait_exit().await {
            return Err(Error::message("Process remained running after SIGKILL"));
        }
        Ok(())
    }
}
#[async_trait]
impl AgentRuntimeProcess for Handle {
    fn pid(&self) -> Option<u32> {
        self.pid
    }
    async fn read(&self, offset: u64, o: &ProcessReadOptions) -> Result<ProcessSnapshot> {
        Ok(self.output.read(offset, o).await)
    }
    async fn write(&self, data: &[u8]) -> Result<()> {
        if !self.output.running() {
            return Err(Error::message(if self.stderr.is_some() {
                "Process stdin is closed"
            } else {
                "Process has exited"
            }));
        }
        match self.input.lock().await.as_mut() {
            Some(Input::Pipe(w)) => Ok(w.write_all(data).await?),
            Some(Input::Terminal(w)) => w.write(data).await,
            None => Err(Error::message("Process stdin is closed")),
        }
    }
    async fn interrupt(&self) -> Result<()> {
        if self.output.running() {
            send(self.pid, Signal::SIGINT, self.reaped.load(Ordering::SeqCst))?
        }
        Ok(())
    }
    async fn terminate(&self, signal: TerminationSignal) -> Result<()> {
        self.termination
            .get_or_init(|| async { self.stop(signal).await.map_err(|e| e.to_string()) })
            .await
            .clone()
            .map_err(Error::message)
    }
    async fn dispose(&self) -> Result<()> {
        if self.disposed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let r = self.terminate(TerminationSignal::Term).await;
        self.output.dispose();
        if let Some(s) = &self.stderr {
            s.dispose()
        }
        self.input.lock().await.take();
        #[cfg(target_os = "linux")]
        if let Some(e) = self.slave_close_error.get() {
            return Err(Error::Io((*e).into()));
        }
        r
    }
}
#[async_trait]
impl AgentRuntimeStdioProcess for Handle {
    async fn read_stdout(&self, offset: u64, o: &ProcessReadOptions) -> Result<ProcessSnapshot> {
        self.read(offset, o).await
    }
    async fn read_stderr(&self, offset: u64, o: &ProcessReadOptions) -> Result<ProcessSnapshot> {
        Ok(self
            .stderr
            .as_deref()
            .ok_or_else(|| Error::message("Process stderr is unavailable"))?
            .read(offset, o)
            .await)
    }
    async fn close_input(&self) -> Result<()> {
        if let Some(Input::Pipe(mut w)) = self.input.lock().await.take() {
            w.shutdown().await?
        }
        Ok(())
    }
}
pub(crate) fn start(
    name: &str,
    args: &[String],
    cwd: &Path,
    env: &Environment,
    stdin: bool,
    stdio: bool,
) -> Result<Arc<Handle>> {
    let mut child = match command(name, args, cwd, env, stdin) {
        Ok(c) => c,
        Err(Error::Io(e)) if e.raw_os_error().is_some() => {
            let h = Handle::new(None, None, stdio);
            h.stderr
                .as_ref()
                .unwrap_or(&h.output)
                .append(format!("{}\n", spawn_error(name, &e)).as_bytes());
            h.complete(-e.raw_os_error().unwrap_or(1));
            return Ok(Arc::new(h));
        }
        Err(e) => return Err(e),
    };
    let handle = Arc::new(Handle::new(
        child.id(),
        child.stdin.take().map(Input::Pipe),
        stdio,
    ));
    let h = Arc::clone(&handle);
    let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
    tokio::spawn(async move {
        let (mut ob, mut eb) = ([0; 16384], [0; 16384]);
        let mut exit = None;
        let mut drain = None;
        loop {
            if out.is_none()
                && err.is_none()
                && let Some(code) = exit
            {
                h.complete(code);
                break;
            }
            tokio::select! {
                n=read_pipe(&mut out,&mut ob)=>match n { Ok(n) if n>0=>h.output.append(&ob[..n]), _=>out=None },
                n=read_pipe(&mut err,&mut eb)=>match n { Ok(n) if n>0=>h.stderr.as_deref().unwrap_or(&h.output).append(&eb[..n]), _=>err=None },
                status=child.wait(),if exit.is_none()=>{
                    h.reaped.store(true,Ordering::SeqCst);
                    exit=Some(status.map(code).unwrap_or(1));
                    if !stdio {drain=Some(Instant::now()+Duration::from_millis(500))}
                },
                ()=deadline(drain)=>{
                    drain=None;
                    if !h.terminating.load(Ordering::SeqCst)&&let Some(code)=exit {h.complete(code)}
                }
            }
        }
    });
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn falls_back_to_the_child_when_group_termination_is_not_permitted() {
        let mut destinations = Vec::new();
        send_with(Some(100), Signal::SIGTERM, false, |p, _| {
            destinations.push(p.as_raw().signum());
            if p.as_raw() < 0 {
                Err(Errno::EPERM)
            } else {
                Ok(())
            }
        })
        .unwrap();
        let reference = felan_json::parse(include_str!("../tests/signal-fallback.json")).unwrap();
        assert_eq!(serde_json::json!([destinations]), reference);
    }

    async fn idle_timeout_of_a_child(env: &Environment) -> Option<String> {
        let child = command("/usr/bin/env", &[], Path::new("/"), env, false).unwrap();
        let output = child.wait_with_output().await.unwrap();
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("AGENT_BROWSER_IDLE_TIMEOUT_MS="))
            .map(str::to_owned)
    }

    #[tokio::test]
    async fn a_child_gets_the_browser_idle_timeout_unless_one_is_set() {
        let inherited = std::env::var("AGENT_BROWSER_IDLE_TIMEOUT_MS").ok();
        assert_eq!(
            idle_timeout_of_a_child(&Environment::new()).await,
            Some(inherited.unwrap_or_else(|| "600000".into()))
        );
        let explicit = Environment::from([("AGENT_BROWSER_IDLE_TIMEOUT_MS".into(), "0".into())]);
        assert_eq!(idle_timeout_of_a_child(&explicit).await, Some("0".into()));
    }
}
