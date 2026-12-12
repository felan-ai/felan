use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use felan_runtime::{
    AgentRuntime, AgentRuntimeStdioProcess, CancellationToken, ExecOptions, ExecResult,
    ProcessReadOptions, ShellFlavor, ShellOptions, StdioProcessOptions, StorageScope,
};
use regex::Regex;
use serde_json::{Value, json};
use tokio::{
    runtime::Handle,
    sync::{Mutex as AsyncMutex, mpsc, oneshot, watch},
    task::AbortHandle,
    time::{Instant, sleep, timeout},
};

use crate::{
    auto_index_paths::js_whitespace,
    recovery::{RecoveryCoordinator, is_recovery_interruption, now_ms, run_stdio_command},
    runtime_path::{
        BIN_PATH, CACHE_PATH, cache_scope, ensure_runtime_path, join_runtime_path, shell_quote,
        truncate_utf16,
    },
};

pub const CODEBASE_MEMORY_VERSION: &str = "0.11.0";
pub(crate) const MAX_OUTPUT_BYTES: usize = 5 * 1024 * 1024;
const QUERY_TIMEOUT_MS: u64 = 60_000;
const INDEX_TIMEOUT_MS: u64 = 20 * 60_000;
const BINARY: &str = "codebase-memory-mcp";
const CLIENT_CLOSED: &str = "Codebase Memory client is closed";
const SESSION_CLOSED: &str = "Codebase Memory session closed";
const FRONTEND_EXITED: &str = "Codebase Memory frontend exited";
const FRONTEND_RUNTIME_STOPPED: &str = "Codebase Memory frontend runtime stopped";
const SESSION_UNAVAILABLE: &str = "Codebase Memory session is unavailable";

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Source {
    Managed,
    Path,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Invocation {
    pub command: String,
    pub version: String,
    pub source: Source,
}

pub async fn detect(runtime: &dyn AgentRuntime) -> Result<Invocation, String> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u:\b)([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)").expect("valid version regex")
    });
    let agent = runtime.storage(StorageScope::Agent);
    let managed = join_runtime_path(
        &agent.root().to_string_lossy(),
        &format!("{BIN_PATH}/{BINARY}"),
    );
    let options = ExecOptions {
        cwd: Some(runtime.cwd().to_path_buf()),
        max_output_bytes: Some(64 * 1024),
        timeout: Some(5_000),
        ..ExecOptions::default()
    };
    let args = ["--version".into()];
    let mut incompatible = Vec::new();
    for (command, source) in [(managed, Source::Managed), (BINARY.into(), Source::Path)] {
        let Ok(result) = runtime.exec(&command, &args, &options).await else {
            continue;
        };
        if result.code != 0 || result.killed {
            continue;
        }
        let output = format!("{}\n{}", result.stdout, result.stderr);
        let Some(version) = VERSION.find(&output).map(|capture| capture.as_str()) else {
            continue;
        };
        if version == CODEBASE_MEMORY_VERSION {
            return Ok(Invocation {
                command,
                version: version.into(),
                source,
            });
        }
        if !incompatible.iter().any(|other| other == version) {
            incompatible.push(version.to_owned());
        }
    }
    if incompatible.is_empty() {
        Err(format!(
            "Compatible {BINARY} {CODEBASE_MEMORY_VERSION} is not installed."
        ))
    } else {
        Err(format!(
            "Installed {BINARY} {} is incompatible; reviewed version {CODEBASE_MEMORY_VERSION} is required.",
            incompatible.join(", ")
        ))
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct ClientKey {
    session_root: PathBuf,
    agent_root: PathBuf,
    invocation: Invocation,
}

struct SharedClient {
    client: Arc<Client>,
    references: usize,
    closed: CancellationToken,
}

static CLIENTS: LazyLock<Mutex<HashMap<ClientKey, SharedClient>>> = LazyLock::new(Mutex::default);

pub(crate) struct Lease {
    pub client: Arc<Client>,
    key: Option<ClientKey>,
    executor: Handle,
    released: AtomicBool,
}

pub(crate) async fn acquire(runtime: Arc<dyn AgentRuntime>, invocation: Invocation) -> Lease {
    let key = runtime.processes().map(|_| ClientKey {
        session_root: runtime.storage(StorageScope::Session).root().to_path_buf(),
        agent_root: runtime.storage(StorageScope::Agent).root().to_path_buf(),
        invocation: invocation.clone(),
    });
    let client = if let Some(key) = &key {
        loop {
            let closing = {
                let mut clients = CLIENTS.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(entry) = clients.get_mut(key) {
                    if entry.references > 0 {
                        entry.references += 1;
                        break entry.client.clone();
                    }
                    entry.closed.clone()
                } else {
                    let client = Arc::new(Client::new(runtime, invocation));
                    client.start_recovery_monitor();
                    clients.insert(
                        key.clone(),
                        SharedClient {
                            client: client.clone(),
                            references: 1,
                            closed: CancellationToken::new(),
                        },
                    );
                    break client;
                }
            };
            closing.cancelled().await;
        }
    } else {
        Arc::new(Client::new(runtime, invocation))
    };
    Lease {
        client,
        key,
        executor: Handle::current(),
        released: AtomicBool::new(false),
    }
}

impl Lease {
    pub async fn release(&self) {
        if let Some(closed) = self.start_release() {
            closed.cancelled().await;
        }
    }

    fn start_release(&self) -> Option<CancellationToken> {
        if self.released.swap(true, Ordering::AcqRel) {
            return None;
        }
        let closed = if let Some(key) = &self.key {
            let mut clients = CLIENTS.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = clients.get_mut(key)?;
            entry.references -= 1;
            if entry.references > 0 {
                return None;
            }
            entry.closed.clone()
        } else {
            CancellationToken::new()
        };
        let client = self.client.clone();
        let closing = ClosingClient {
            key: self.key.clone(),
            closed: closed.clone(),
        };
        Handle::try_current()
            .unwrap_or_else(|_| self.executor.clone())
            .spawn(async move {
                let _closing = closing;
                client.close().await;
            });
        Some(closed)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.start_release();
    }
}

struct ClosingClient {
    key: Option<ClientKey>,
    closed: CancellationToken,
}

impl Drop for ClosingClient {
    fn drop(&mut self) {
        if let Some(key) = &self.key {
            CLIENTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(key);
        }
        self.closed.cancel();
    }
}

#[derive(Clone)]
struct Launch {
    runtime: Arc<dyn AgentRuntime>,
    invocation: Invocation,
    cache_root: String,
}

impl Launch {
    async fn options(&self) -> Result<StdioProcessOptions, String> {
        Ok(StdioProcessOptions {
            cwd: Some(self.runtime.cwd().to_path_buf()),
            env: [
                ("CBM_CACHE_DIR".into(), self.cache_root.clone()),
                (
                    "CBM_RUNTIME_DIR".into(),
                    ensure_runtime_path(self.runtime.as_ref()).await?,
                ),
            ]
            .into(),
            unlisted: false,
        })
    }

    async fn start(&self, closed: &CancellationToken) -> Result<Arc<Frontend>, String> {
        let options = self.options().await?;
        if closed.is_cancelled() {
            return Err(CLIENT_CLOSED.into());
        }
        let processes = self
            .runtime
            .processes()
            .ok_or("Codebase Memory stdio transport is unavailable")?;
        let process = processes
            .start_stdio(&self.invocation.command, &[], &options)
            .await
            .map_err(|error| error.to_string())?;
        let frontend = Frontend::new(process);
        let result = async {
            frontend
                .request(
                    "initialize",
                    json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": {},
                        "clientInfo": {"name": "felan", "version": "0.19.2"},
                    }),
                    30_000,
                    closed,
                )
                .await?;
            frontend.notify("notifications/initialized", json!({}))
        }
        .await;
        if let Err(error) = result {
            frontend.close().await;
            return Err(if closed.is_cancelled() {
                CLIENT_CLOSED.into()
            } else {
                error
            });
        }
        Ok(frontend)
    }
}

pub(crate) struct Client {
    launch: Launch,
    frontend: Arc<AsyncMutex<Option<Arc<Frontend>>>>,
    closed: CancellationToken,
    calls: watch::Sender<usize>,
    recovery: Option<Arc<RecoveryCoordinator>>,
    recovery_monitor: Mutex<Option<AbortHandle>>,
}

struct ActiveCall<'a>(&'a watch::Sender<usize>);

impl Drop for ActiveCall<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

impl Client {
    fn new(runtime: Arc<dyn AgentRuntime>, invocation: Invocation) -> Self {
        let cache_root = join_runtime_path(
            &runtime
                .storage(cache_scope(runtime.as_ref()))
                .root()
                .to_string_lossy(),
            CACHE_PATH,
        );
        let recovery = runtime.processes().map(|_| {
            Arc::new(RecoveryCoordinator::new(
                runtime.clone(),
                PathBuf::from(&cache_root),
            ))
        });
        Self {
            launch: Launch {
                runtime,
                invocation,
                cache_root,
            },
            frontend: Arc::default(),
            closed: CancellationToken::new(),
            calls: watch::channel(0).0,
            recovery,
            recovery_monitor: Mutex::new(None),
        }
    }

    fn start_recovery_monitor(&self) {
        let Some(recovery) = &self.recovery else {
            return;
        };
        let mut monitor = self
            .recovery_monitor
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if monitor.as_ref().is_some_and(|job| !job.is_finished()) {
            return;
        }
        let recovery = recovery.clone();
        let frontend = Arc::downgrade(&self.frontend);
        *monitor = Some(
            tokio::spawn(async move {
                recovery
                    .run_monitor(|| {
                        let frontend = frontend.clone();
                        async move {
                            if let Some(frontend) = frontend.upgrade() {
                                close_frontend(&frontend).await;
                            }
                        }
                    })
                    .await;
            })
            .abort_handle(),
        );
    }

    pub fn busy(&self) -> bool {
        *self.calls.borrow() != 0
    }

    pub async fn wait_idle(&self) {
        let _ = self.calls.subscribe().wait_for(|count| *count == 0).await;
    }

    pub async fn close(&self) {
        self.closed.cancel();
        if let Some(recovery) = &self.recovery {
            recovery.stop();
        }
        self.close_frontend().await;
        self.wait_idle().await;
    }

    async fn close_frontend(&self) {
        close_frontend(&self.frontend).await;
    }

    pub async fn call(
        &self,
        name: &str,
        args: Value,
        signal: CancellationToken,
    ) -> Result<Value, String> {
        let timeout_ms = if name == "index_repository" {
            INDEX_TIMEOUT_MS
        } else {
            QUERY_TIMEOUT_MS
        };
        self.call_with_timeout(name, args, signal, timeout_ms).await
    }

    pub async fn call_with_timeout(
        &self,
        name: &str,
        args: Value,
        signal: CancellationToken,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        self.calls.send_modify(|count| *count += 1);
        let _call = ActiveCall(&self.calls);
        if self.closed.is_cancelled() {
            return Err(CLIENT_CLOSED.into());
        }
        let Some(recovery) = &self.recovery else {
            return self.call_one_shot(name, &args, &signal, timeout_ms).await;
        };
        let started_at = now_ms();
        let frontend = self.prepare_frontend(&signal, recovery).await?;
        let result = frontend
            .request(
                "tools/call",
                json!({"name": name, "arguments": &args}),
                timeout_ms,
                &signal,
            )
            .await;
        let Err(error) = &result else { return result };
        if name != "index_repository" || self.closed.is_cancelled() || signal.is_cancelled() {
            return result;
        }
        let recovered = recovery.has_successful_recovery_since(started_at).await
            || if is_recovery_interruption(error) {
                recovery
                    .wait_for_successful_recovery_since(started_at, &signal)
                    .await
            } else {
                recovery
                    .recover(
                        error,
                        &signal,
                        || self.close_frontend(),
                        || self.stop_daemon(&signal),
                    )
                    .await?
            };
        if recovered {
            self.prepare_frontend(&signal, recovery)
                .await?
                .request(
                    "tools/call",
                    json!({"name": name, "arguments": args}),
                    timeout_ms,
                    &signal,
                )
                .await
        } else {
            result
        }
    }

    async fn prepare_frontend(
        &self,
        signal: &CancellationToken,
        recovery: &RecoveryCoordinator,
    ) -> Result<Arc<Frontend>, String> {
        recovery
            .wait_for_recovery(signal, || self.close_frontend())
            .await;
        let frontend = tokio::select! {
            biased;
            _ = self.closed.cancelled() => return Err(CLIENT_CLOSED.into()),
            _ = signal.cancelled() => return Err("tools/call timed out or was cancelled".into()),
            result = self.get_frontend() => result?,
        };
        recovery
            .wait_for_recovery(signal, || self.close_frontend())
            .await;
        Ok(frontend)
    }

    async fn get_frontend(&self) -> Result<Arc<Frontend>, String> {
        let mut current = self.frontend.clone().lock_owned().await;
        if self.closed.is_cancelled() {
            return Err(CLIENT_CLOSED.into());
        }
        self.start_recovery_monitor();
        if let Some(frontend) = current.as_ref() {
            if frontend.is_usable() {
                return Ok(frontend.clone());
            }
            frontend.close().await;
            *current = None;
        }
        let launch = self.launch.clone();
        let closed = self.closed.clone();
        // Startup must either publish the frontend or clean it up even if the caller drops its request.
        let started = tokio::spawn(async move {
            let frontend = launch.start(&closed).await?;
            if closed.is_cancelled() {
                frontend.close().await;
                return Err(CLIENT_CLOSED.into());
            }
            *current = Some(frontend.clone());
            Ok(frontend)
        });
        started.await.map_err(|error| error.to_string())?
    }

    async fn call_one_shot(
        &self,
        name: &str,
        args: &Value,
        signal: &CancellationToken,
        timeout_ms: u64,
    ) -> Result<Value, String> {
        let options = self.launch.options().await?;
        let command = format!(
            "{} cli --json {} {}",
            shell_quote(&self.launch.invocation.command),
            shell_quote(name),
            shell_quote(&felan_json::to_string(args))
        );
        let result = self
            .launch
            .runtime
            .shell(
                &command,
                &ShellOptions {
                    exec: ExecOptions {
                        cwd: options.cwd,
                        signal: Some(signal.clone()),
                        timeout: Some(timeout_ms),
                        max_output_bytes: Some(MAX_OUTPUT_BYTES),
                        ..ExecOptions::default()
                    },
                    env: options.env,
                    shell_flavor: ShellFlavor::Posix,
                },
            )
            .await
            .map_err(|error| error.to_string())?;
        parse_one_shot(name, result)
    }

    async fn stop_daemon(&self, signal: &CancellationToken) -> bool {
        let Ok(options) = self.launch.options().await else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let cancelled = self.closed.child_token();
        let args = ["daemon".into(), "stop".into()];
        while !signal.is_cancelled() && !cancelled.is_cancelled() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let attempt = run_stdio_command(
                self.launch.runtime.as_ref(),
                &self.launch.invocation.command,
                &args,
                &options,
                (remaining.as_millis() as u64).clamp(1, 15_000),
                &cancelled,
            );
            tokio::pin!(attempt);
            let result = tokio::select! {
                result = &mut attempt => result,
                _ = signal.cancelled() => {
                    cancelled.cancel();
                    attempt.await
                }
            };
            match result {
                Ok(0) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
            tokio::select! {
                _ = signal.cancelled() => return false,
                _ = cancelled.cancelled() => return false,
                _ = sleep(Duration::from_millis(250)) => {},
            }
        }
        false
    }
}

async fn close_frontend(frontend: &AsyncMutex<Option<Arc<Frontend>>>) {
    let mut current = frontend.lock().await;
    if let Some(frontend) = current.as_ref() {
        frontend.close().await;
        *current = None;
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(recovery) = &self.recovery {
            recovery.stop();
        }
    }
}

type Reply = Result<Value, String>;

struct Requests {
    next_id: u64,
    pending: HashMap<u64, oneshot::Sender<Reply>>,
    usable: bool,
}

struct Frontend {
    outgoing: mpsc::UnboundedSender<String>,
    state: Mutex<Requests>,
    shutdown: CancellationToken,
    stopped: CancellationToken,
}

struct RunningFrontend(Arc<Frontend>);

impl Drop for RunningFrontend {
    fn drop(&mut self) {
        if !self.0.stopped.is_cancelled() {
            self.0.fail(FRONTEND_RUNTIME_STOPPED);
            self.0.stopped.cancel();
        }
    }
}

struct Pending<'a> {
    frontend: &'a Frontend,
    id: u64,
}

impl Pending<'_> {
    fn cancel(&self, reason: &str) {
        let mut state = self
            .frontend
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.pending.remove(&self.id).is_some() {
            let _ = self.frontend.notify(
                "notifications/cancelled",
                json!({"requestId": self.id, "reason": reason}),
            );
        }
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.cancel("cancelled");
    }
}

impl Frontend {
    fn new(process: Arc<dyn AgentRuntimeStdioProcess>) -> Arc<Self> {
        let (outgoing, receiver) = mpsc::unbounded_channel();
        let frontend = Arc::new(Self {
            outgoing,
            state: Mutex::new(Requests {
                next_id: 1,
                pending: HashMap::new(),
                usable: true,
            }),
            shutdown: CancellationToken::new(),
            stopped: CancellationToken::new(),
        });
        let running = RunningFrontend(frontend.clone());
        tokio::spawn(async move {
            let running = running;
            running.0.run(process, receiver).await;
        });
        frontend
    }

    fn is_usable(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .usable
    }

    fn send(&self, message: Value) -> Result<(), String> {
        let mut line = felan_json::to_string(&message);
        line.push('\n');
        self.outgoing
            .send(line)
            .map_err(|_| SESSION_UNAVAILABLE.into())
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout_ms: u64,
        signal: &CancellationToken,
    ) -> Reply {
        let interrupted = || format!("{method} timed out or was cancelled");
        if signal.is_cancelled() {
            return Err(interrupted());
        }
        let (sender, receiver) = oneshot::channel();
        let id = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if !state.usable {
                return Err(SESSION_UNAVAILABLE.into());
            }
            let id = state.next_id;
            state.next_id += 1;
            self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
            state.pending.insert(id, sender);
            id
        };
        let pending = Pending { frontend: self, id };
        tokio::select! {
            biased;
            reply = receiver => reply.unwrap_or_else(|_| Err(SESSION_UNAVAILABLE.into())),
            _ = signal.cancelled() => {
                pending.cancel("cancelled");
                Err(interrupted())
            },
            _ = sleep(Duration::from_millis(timeout_ms)) => {
                pending.cancel("timeout");
                Err(interrupted())
            },
        }
    }

    fn fail(&self, reason: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.usable = false;
        for (_, pending) in state.pending.drain() {
            let _ = pending.send(Err(reason.to_owned()));
        }
    }

    async fn close(&self) {
        self.fail(SESSION_CLOSED);
        self.shutdown.cancel();
        self.stopped.cancelled().await;
    }

    async fn run(
        &self,
        process: Arc<dyn AgentRuntimeStdioProcess>,
        mut outgoing: mpsc::UnboundedReceiver<String>,
    ) {
        let failure = tokio::select! {
            biased;
            _ = self.shutdown.cancelled() => None,
            error = self.read_stdout(process.as_ref()) => Some(error),
            error = drain_stderr(process.as_ref()) => Some(error),
            error = write_frames(process.as_ref(), &mut outgoing) => Some(error),
        };
        if let Some(error) = failure {
            self.fail(&error);
        } else {
            let _ = timeout(Duration::from_millis(500), graceful_exit(process.as_ref())).await;
        }
        let _ = process.dispose().await;
        self.stopped.cancel();
    }

    async fn read_stdout(&self, process: &dyn AgentRuntimeStdioProcess) -> String {
        let mut offset = 0;
        let mut buffer = Vec::new();
        let mut first_line = true;
        let read = ProcessReadOptions {
            wait_ms: 1_000,
            max_bytes: Some(MAX_OUTPUT_BYTES),
            signal: None,
        };
        loop {
            let snapshot = match process.read_stdout(offset, &read).await {
                Ok(snapshot) => snapshot,
                Err(error) => return error.to_string(),
            };
            if buffer.len() + snapshot.output.len() > MAX_OUTPUT_BYTES
                || snapshot.next_offset.saturating_sub(offset) > snapshot.output.len() as u64
            {
                return "Codebase Memory stdout exceeded the output limit".into();
            }
            offset = snapshot.next_offset;
            buffer.extend_from_slice(&snapshot.output);
            let mut lines = buffer.split_inclusive(|byte| *byte == b'\n');
            let mut consumed = 0;
            for frame in &mut lines {
                if !frame.ends_with(b"\n") {
                    break;
                }
                let raw = String::from_utf8_lossy(&frame[..frame.len() - 1]);
                let line = if first_line {
                    first_line = false;
                    raw.strip_prefix('\u{feff}').unwrap_or(&raw)
                } else {
                    &raw
                };
                if let Err(error) = felan_json::parse(line)
                    .map_err(|error| error.to_string())
                    .and_then(|message| self.handle(message))
                {
                    return error;
                }
                consumed += frame.len();
            }
            buffer.drain(..consumed);
            if !snapshot.running {
                return FRONTEND_EXITED.into();
            }
        }
    }

    fn handle(&self, mut message: Value) -> Result<(), String> {
        if message.get("id").is_none() && message["method"].is_string() {
            return Ok(());
        }
        let id = message["id"]
            .as_f64()
            .filter(|id| id.fract() == 0.0 && id.abs() <= 9_007_199_254_740_991.0)
            .ok_or("Codebase Memory returned an invalid JSON-RPC response")?
            as i64;
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if id <= 0 || id as u64 >= state.next_id {
            return Err(format!(
                "Codebase Memory returned an unknown response id: {id}"
            ));
        }
        // A server can reply before it observes our cancellation notification.
        let Some(pending) = state.pending.remove(&(id as u64)) else {
            return Ok(());
        };
        drop(state);
        let reply = if message["error"].is_object() || message["error"].is_array() {
            Err(sanitize(&felan_json::to_string(&message["error"])))
        } else {
            let result = message["result"].take();
            let result = if result.is_object() {
                result
            } else {
                json!({})
            };
            extract_result(result, None)
        };
        let _ = pending.send(reply);
        Ok(())
    }
}

async fn write_frames(
    process: &dyn AgentRuntimeStdioProcess,
    outgoing: &mut mpsc::UnboundedReceiver<String>,
) -> String {
    while let Some(frame) = outgoing.recv().await {
        if let Err(error) = process.write(frame.as_bytes()).await {
            return error.to_string();
        }
    }
    SESSION_UNAVAILABLE.into()
}

async fn drain_stderr(process: &dyn AgentRuntimeStdioProcess) -> String {
    let mut offset = 0;
    let read = ProcessReadOptions {
        wait_ms: 1_000,
        max_bytes: Some(64 * 1024),
        signal: None,
    };
    loop {
        match process.read_stderr(offset, &read).await {
            Ok(snapshot) => {
                if !snapshot.running {
                    return std::future::pending().await;
                }
                offset = snapshot.next_offset;
            }
            Err(error) => return error.to_string(),
        }
    }
}

async fn graceful_exit(process: &dyn AgentRuntimeStdioProcess) -> felan_runtime::Result<()> {
    process.close_input().await?;
    let read = ProcessReadOptions {
        wait_ms: 500,
        max_bytes: Some(1),
        signal: None,
    };
    let mut offset = 0;
    loop {
        let snapshot = process.read_stdout(offset, &read).await?;
        if !snapshot.running {
            return Ok(());
        }
        offset = snapshot.next_offset;
    }
}

fn parse_one_shot(command: &str, result: ExecResult) -> Reply {
    if result.killed {
        return Err(format!("{command} timed out or was cancelled"));
    }
    if result.truncated == Some(true) {
        return Err(format!(
            "{command} exceeded the {MAX_OUTPUT_BYTES}-byte output limit"
        ));
    }
    if result.code != 0 {
        let why = if !result.stderr.is_empty() {
            result.stderr
        } else if !result.stdout.is_empty() {
            result.stdout
        } else {
            format!("{command} exited {}", result.code)
        };
        return Err(sanitize(&why));
    }
    let output = result.stdout.trim_matches(js_whitespace);
    if output.is_empty() {
        return Err(format!("{command} produced no JSON output"));
    }
    let result = match felan_json::parse(output) {
        Ok(result) => result,
        Err(_) => {
            let line = output
                .lines()
                .rev()
                .find(|line| line.trim_start_matches(js_whitespace).starts_with('{'))
                .ok_or_else(|| format!("{command} produced invalid JSON output"))?;
            felan_json::parse(line).map_err(|error| error.to_string())?
        }
    };
    extract_result(result, Some(command))
}

fn extract_result(result: Value, one_shot: Option<&str>) -> Reply {
    let text = result["content"].as_array().and_then(|content| {
        content
            .iter()
            .filter(|block| block["type"] == "text")
            .find_map(|block| block["text"].as_str())
    });
    let data = if let Some(text) = text {
        felan_json::parse(text).unwrap_or_else(|_| Value::String(text.into()))
    } else if let Some(command) = one_shot {
        return Err(format!(
            "{command} returned an envelope with no text content"
        ));
    } else if truthy(&result["isError"]) {
        return Err(sanitize(&felan_json::to_string(&result)));
    } else {
        return Ok(result);
    };
    if truthy(&result["isError"]) {
        Err(if let Some(text) = data.as_str() {
            sanitize(text)
        } else {
            sanitize(&felan_json::to_string(&data))
        })
    } else {
        Ok(data)
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number
            .as_f64()
            .is_some_and(|number| number != 0.0 && !number.is_nan()),
        Value::String(value) => !value.is_empty(),
        Value::Object(_) | Value::Array(_) => true,
    }
}

fn sanitize(value: &str) -> String {
    static ANSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").expect("valid ANSI regex"));
    let unescaped = ANSI.replace_all(value, "");
    let cleaned = unescaped
        .chars()
        .map(|ch| {
            if matches!(ch, '\0'..='\u{1f}' | '\u{7f}') {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>();
    truncate_utf16(cleaned.trim_matches(js_whitespace), 1_000).to_owned()
}

#[cfg(all(test, unix))]
#[path = "../tests/client/stdio.rs"]
mod tests;
