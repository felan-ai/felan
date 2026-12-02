use std::{
    collections::HashSet,
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, CancellationToken, FileReadOptions, ListFilesOptions,
    ProcessReadOptions, RuntimeKind, StdioProcessOptions, StorageScope, TerminationSignal,
};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep, timeout};
use uuid::Uuid;

use crate::auto_index_paths::js_whitespace;

const DIRECTORY: &str = "codebase-memory/recovery";
const WORKER_LOG_LIMIT: usize = 64 * 1024;
const RECORD_LIMIT: usize = 64 * 1024;
const ACTIVE_TTL_MS: u64 = 45_000;
const COMPLETION_TTL_MS: u64 = 5 * 60_000;
const FATAL_SIGNATURES: &[&str] = &[
    "CBM index worker could not start: active daemon coordination could not be verified safely",
    "CBM index worker could not start: a pre-coordination or unverified CBM generation is active",
];

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(crate) fn is_recovery_interruption(error: &str) -> bool {
    matches!(
        error,
        "Codebase Memory session closed"
            | "Codebase Memory frontend exited"
            | "Codebase Memory session is unavailable"
    )
}

fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut normalized = String::new();
    let mut slash = false;
    for ch in path.chars() {
        if ch != '/' || !slash {
            normalized.push(ch);
        }
        slash = ch == '/';
    }
    let normalized = normalized.trim_end_matches('/');
    if let Some(tail) = normalized.strip_prefix("/private")
        && tail.starts_with('/')
    {
        return tail.to_owned();
    }
    normalized.to_owned()
}

fn diagnostic_path(error: &str, cache_root: &Path) -> Option<String> {
    let (_, tail) = error.split_once("inspect log:")?;
    let path = tail.split(js_whitespace).find(|word| !word.is_empty())?;
    let absolute = normalize(path);
    let root = normalize(cache_root.to_str()?);
    let relative = absolute.strip_prefix(&root)?.strip_prefix('/')?;
    let suffix = relative.strip_prefix("logs/.worker-log-")?;
    (!suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| relative.to_owned())
}

fn is_fatal_log(content: &[u8]) -> bool {
    if content.len() > WORKER_LOG_LIMIT {
        return false;
    }
    let text = String::from_utf8_lossy(content);
    FATAL_SIGNATURES
        .iter()
        .any(|signature| text.contains(signature))
}

fn active_path(id: &str) -> PathBuf {
    PathBuf::from(format!("{DIRECTORY}/active-{id}.json"))
}

fn completion_path(id: &str) -> PathBuf {
    PathBuf::from(format!("{DIRECTORY}/done-{id}.json"))
}

struct Records<'a> {
    storage: &'a dyn AgentRuntimeStorage,
}

impl Records<'_> {
    async fn begin(&self, now: u64) -> Result<String, String> {
        let id = Uuid::new_v4().to_string();
        let record = json!({"id": id, "createdAt": now, "expiresAt": now + ACTIVE_TTL_MS});
        self.storage
            .mkdir(Path::new(DIRECTORY), true)
            .await
            .map_err(|error| error.to_string())?;
        self.write(&active_path(&id), record).await?;
        Ok(id)
    }

    async fn complete(&self, id: &str, success: bool, now: u64) -> Result<(), String> {
        let record = json!({
            "id": id,
            "completedAt": now,
            "expiresAt": now + COMPLETION_TTL_MS,
            "success": success,
        });
        self.write(&completion_path(id), record).await?;
        let _ = self.storage.remove(&active_path(id), false).await;
        Ok(())
    }

    async fn write(&self, path: &Path, record: Value) -> Result<(), String> {
        self.storage
            .write_file(path, felan_json::to_string(&record).as_bytes())
            .await
            .map_err(|error| error.to_string())
    }

    async fn paths(&self, pattern: &str) -> Vec<PathBuf> {
        self.storage
            .list_files(
                Path::new(DIRECTORY),
                &ListFilesOptions {
                    max_depth: Some(1),
                    pattern: Some(pattern.into()),
                    limit: Some(32),
                    ..ListFilesOptions::default()
                },
            )
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| path.as_path() == Path::new(name))
            })
            .map(|path| Path::new(DIRECTORY).join(path))
            .collect()
    }

    async fn read(&self, path: &Path) -> Option<Value> {
        let content = self
            .storage
            .read_file(
                path,
                &FileReadOptions {
                    max_bytes: Some(RECORD_LIMIT),
                },
            )
            .await
            .ok()?;
        let text = String::from_utf8_lossy(&content);
        felan_json::parse(text.strip_prefix('\u{feff}').unwrap_or(&text)).ok()
    }

    async fn active(&self, now: u64) -> Vec<String> {
        let mut active = Vec::new();
        for path in self.paths("active-*.json").await {
            let Some(record) = self.read(&path).await else {
                continue;
            };
            let (Some(id), Some(_), Some(expires_at)) = (
                record["id"].as_str(),
                record["createdAt"].as_f64(),
                record["expiresAt"].as_f64(),
            ) else {
                continue;
            };
            if expires_at <= now as f64 {
                let _ = self.storage.remove(&path, false).await;
            } else {
                active.push(id.to_owned());
            }
        }
        active
    }

    async fn successful_since(&self, since: u64, now: u64) -> bool {
        for path in self.paths("done-*.json").await {
            let Some(record) = self.read(&path).await else {
                continue;
            };
            let (Some(completed_at), Some(expires_at)) =
                (record["completedAt"].as_f64(), record["expiresAt"].as_f64())
            else {
                continue;
            };
            if expires_at <= now as f64 {
                let _ = self.storage.remove(&path, false).await;
            } else if record["success"] == true && completed_at >= since as f64 {
                return true;
            }
        }
        false
    }
}

pub(crate) struct RecoveryCoordinator {
    runtime: Arc<dyn AgentRuntime>,
    cache_root: PathBuf,
    stopped: CancellationToken,
}

impl RecoveryCoordinator {
    pub(crate) fn new(runtime: Arc<dyn AgentRuntime>, cache_root: PathBuf) -> Self {
        Self {
            runtime,
            cache_root,
            stopped: CancellationToken::new(),
        }
    }

    fn records(&self) -> Records<'_> {
        Records {
            storage: self.runtime.storage(StorageScope::Agent),
        }
    }

    pub(crate) fn stop(&self) {
        self.stopped.cancel();
    }

    pub(crate) async fn recover<C, S>(
        &self,
        error: &str,
        signal: &CancellationToken,
        close_frontend: impl FnOnce() -> C,
        stop_daemon: impl FnOnce() -> S,
    ) -> Result<bool, String>
    where
        C: Future<Output = ()>,
        S: Future<Output = bool>,
    {
        if self.stopped.is_cancelled() || signal.is_cancelled() {
            return Ok(false);
        }
        let Some(path) = diagnostic_path(error, &self.cache_root) else {
            return Ok(false);
        };
        let scope = if self.runtime.kind() == RuntimeKind::Host {
            StorageScope::Agent
        } else {
            StorageScope::Session
        };
        let content = self
            .runtime
            .storage(scope)
            .read_file(
                &Path::new("codebase-memory/cache").join(path),
                &FileReadOptions {
                    max_bytes: Some(WORKER_LOG_LIMIT),
                },
            )
            .await;
        if !content.is_ok_and(|content| is_fatal_log(&content))
            || self.stopped.is_cancelled()
            || signal.is_cancelled()
        {
            return Ok(false);
        }
        let records = self.records();
        let id = records.begin(now_ms()).await?;
        close_frontend().await;
        let success = !self.stopped.is_cancelled() && !signal.is_cancelled() && stop_daemon().await;
        if records.complete(&id, success, now_ms()).await.is_err() {
            let _ = records.complete(&id, false, now_ms()).await;
            return Ok(false);
        }
        Ok(success)
    }

    pub(crate) async fn wait_for_recovery<F>(
        &self,
        signal: &CancellationToken,
        close_frontend: impl Fn() -> F,
    ) where
        F: Future<Output = ()>,
    {
        let records = self.records();
        let wait = async {
            while !records.active(now_ms()).await.is_empty() {
                close_frontend().await;
                sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            biased;
            _ = self.stopped.cancelled() => {},
            _ = signal.cancelled() => {},
            _ = timeout(Duration::from_millis(ACTIVE_TTL_MS), wait) => {},
        }
    }

    pub(crate) async fn has_successful_recovery_since(&self, since: u64) -> bool {
        self.records().successful_since(since, now_ms()).await
    }

    pub(crate) async fn wait_for_successful_recovery_since(
        &self,
        since: u64,
        signal: &CancellationToken,
    ) -> bool {
        let wait = async {
            loop {
                if self.has_successful_recovery_since(since).await {
                    return true;
                }
                sleep(Duration::from_millis(200)).await;
            }
        };
        tokio::select! {
            biased;
            _ = self.stopped.cancelled() => false,
            _ = signal.cancelled() => false,
            result = timeout(Duration::from_millis(ACTIVE_TTL_MS), wait) => result.unwrap_or(false),
        }
    }

    pub(crate) async fn run_monitor<F>(&self, close_frontend: impl Fn() -> F)
    where
        F: Future<Output = ()>,
    {
        let mut handled = HashSet::new();
        let records = self.records();
        while !self.stopped.is_cancelled() {
            for id in records.active(now_ms()).await {
                if handled.insert(id) {
                    close_frontend().await;
                }
            }
            tokio::select! {
                _ = self.stopped.cancelled() => break,
                _ = sleep(Duration::from_millis(200)) => {},
            }
        }
    }
}

pub(crate) async fn run_stdio_command(
    runtime: &dyn AgentRuntime,
    command: &str,
    args: &[String],
    options: &StdioProcessOptions,
    timeout_ms: u64,
    signal: &CancellationToken,
) -> Result<i32, String> {
    let Some(processes) = runtime.processes() else {
        return Ok(1);
    };
    if signal.is_cancelled() {
        return Ok(1);
    }
    let process = processes
        .start_stdio(command, args, options)
        .await
        .map_err(|error| error.to_string())?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let drain = async {
        process.close_input().await?;
        let mut stdout_offset = 0;
        let mut stderr_offset = 0;
        let read = ProcessReadOptions {
            wait_ms: 100,
            max_bytes: Some(64 * 1024),
            signal: None,
        };
        loop {
            if signal.is_cancelled() || Instant::now() >= deadline {
                return Ok(None);
            }
            let (stdout, stderr) = tokio::try_join!(
                process.read_stdout(stdout_offset, &read),
                process.read_stderr(stderr_offset, &read),
            )?;
            stdout_offset = stdout.next_offset;
            stderr_offset = stderr.next_offset;
            if !stdout.running && !stderr.running {
                return Ok::<_, felan_runtime::Error>(Some(
                    stdout.exit_code.or(stderr.exit_code).unwrap_or(1),
                ));
            }
        }
    };
    let result = tokio::select! {
        biased;
        _ = signal.cancelled() => None,
        result = tokio::time::timeout_at(deadline, drain) => result.ok(),
    };
    if matches!(result, None | Some(Ok(None))) {
        let _ = process.terminate(TerminationSignal::Term).await;
    }
    let _ = process.dispose().await;
    result
        .unwrap_or(Ok(None))
        .map(|code| code.unwrap_or(1))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_bounded_fatal_worker_logs() {
        let root = Path::new("/agent-storage/codebase-memory/cache");
        let fatal = format!(
            "index worker ended; inspect log: /private{}/logs/.worker-log-Ab12",
            root.display()
        );
        assert_eq!(
            diagnostic_path(&fatal, root).as_deref(),
            Some("logs/.worker-log-Ab12")
        );
        for path in [
            "/tmp/other/.worker-log-x",
            "/agent-storage/codebase-memory/cache-other/logs/.worker-log-x",
            "/agent-storage/codebase-memory/cache/logs/../logs/.worker-log-Ab12",
        ] {
            assert_eq!(diagnostic_path(&format!("inspect log: {path}"), root), None);
        }
        for signature in FATAL_SIGNATURES {
            let mut text = signature.as_bytes().to_vec();
            text.resize(WORKER_LOG_LIMIT, b'x');
            assert!(is_fatal_log(&text));
            text.push(b'x');
            assert!(!is_fatal_log(&text));
        }
        assert!(!is_fatal_log(
            b"index failed because the repository is unreadable\n"
        ));
    }

    #[test]
    fn recovery_files_use_the_reference_names() {
        assert_ne!(active_path("first"), active_path("second"));
        assert_eq!(
            active_path("first"),
            Path::new("codebase-memory/recovery/active-first.json")
        );
        assert_eq!(
            completion_path("first"),
            Path::new("codebase-memory/recovery/done-first.json")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn completion_removes_active_record_and_expires() -> Result<(), String> {
        use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};

        let tmp = tempfile::tempdir_in("/tmp").map_err(|error| error.to_string())?;
        for dir in ["agent", "session"] {
            std::fs::create_dir(tmp.path().join(dir)).map_err(|error| error.to_string())?;
        }
        let runtime = HostAgentRuntime::new(
            tmp.path(),
            HostAgentRuntimeOptions::new(tmp.path().join("session"), tmp.path().join("agent")),
        )
        .map_err(|error| error.to_string())?;
        let records = Records {
            storage: runtime.storage(StorageScope::Agent),
        };
        let id = records.begin(100).await?;
        assert_eq!(
            records.active(100).await.as_slice(),
            std::slice::from_ref(&id)
        );
        records.complete(&id, true, 110).await?;
        assert!(records.active(110).await.is_empty());
        assert!(records.successful_since(100, 110).await);
        assert!(!records.successful_since(111, 110).await);
        assert!(!records.successful_since(100, 110 + COMPLETION_TTL_MS).await);
        assert!(records.paths("done-*.json").await.is_empty());
        let _ = records.begin(200).await?;
        assert!(records.active(200 + ACTIVE_TTL_MS).await.is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn recovery_closes_frontend_before_stopping_and_reports_completion() -> Result<(), String>
    {
        use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
        use std::{
            future::ready,
            sync::atomic::{AtomicU8, Ordering},
        };

        let tmp = tempfile::tempdir_in("/tmp").map_err(|error| error.to_string())?;
        for dir in ["agent", "session"] {
            std::fs::create_dir(tmp.path().join(dir)).map_err(|error| error.to_string())?;
        }
        let runtime = Arc::new(
            HostAgentRuntime::new(
                tmp.path(),
                HostAgentRuntimeOptions::new(tmp.path().join("session"), tmp.path().join("agent")),
            )
            .map_err(|error| error.to_string())?,
        );
        let scope = runtime.storage(StorageScope::Agent);
        let relative = Path::new("codebase-memory/cache/logs");
        scope
            .mkdir(relative, true)
            .await
            .map_err(|error| error.to_string())?;
        let worker_log = relative.join(".worker-log-Ab12");
        let write = |text: &'static str| scope.write_file(&worker_log, text.as_bytes());
        let recovery =
            RecoveryCoordinator::new(runtime.clone(), scope.root().join("codebase-memory/cache"));
        let diagnostic = format!("inspect log: {}", scope.root().join(&worker_log).display());
        let signal = CancellationToken::new();
        let steps = AtomicU8::new(0);
        let close = || {
            assert_eq!(steps.swap(1, Ordering::SeqCst), 0);
            ready(())
        };
        let stop = || {
            assert_eq!(steps.swap(2, Ordering::SeqCst), 1);
            ready(true)
        };
        write("index failed because the repository is unreadable\n")
            .await
            .map_err(|error| error.to_string())?;
        assert!(!recovery.recover(&diagnostic, &signal, close, stop).await?);
        assert_eq!(steps.load(Ordering::SeqCst), 0);
        write(FATAL_SIGNATURES[0])
            .await
            .map_err(|error| error.to_string())?;
        let since = now_ms();
        assert!(recovery.recover(&diagnostic, &signal, close, stop).await?);
        assert_eq!(steps.load(Ordering::SeqCst), 2);
        assert!(recovery.has_successful_recovery_since(since).await);
        assert!(recovery.records().active(now_ms()).await.is_empty());
        recovery.stop();
        assert!(!recovery.recover(&diagnostic, &signal, close, stop).await?);
        Ok(())
    }
}
