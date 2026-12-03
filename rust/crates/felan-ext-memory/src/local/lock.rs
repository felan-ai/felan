use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};

use felan_runtime::{
    AgentRuntime, CancellationToken, Error, Result, RuntimeFileInfo, RuntimeFiles,
};
use tokio::{sync::Mutex as AsyncMutex, task::JoinHandle};
use uuid::Uuid;

pub const DEFAULT_STALE_MS: u64 = 10_000;

/// Steps on one lock directory that tasks of this process must not interleave.
///
/// The directory protocol takes a stale directory over by renaming it aside, checking it and
/// renaming it back when the check fails. A task that saw the stale directory can therefore move
/// away the directory another task has just created, and put it back after that task gave up. That
/// leaves a fresh directory without an owner, and every acquirer fails until it goes stale. A
/// retirement that checks the owner and then sets the time has the same gap. The original has
/// both. Processes still race as they do there. Tasks of one process take turns.
static TURNS: LazyLock<Mutex<HashMap<PathBuf, Weak<AsyncMutex<()>>>>> =
    LazyLock::new(Default::default);

fn turn(path: &Path) -> Arc<AsyncMutex<()>> {
    let mut turns = TURNS.lock().unwrap();
    turns.retain(|_, turn| turn.strong_count() > 0);
    if let Some(turn) = turns.get(path).and_then(Weak::upgrade) {
        return turn;
    }
    let turn = Arc::new(AsyncMutex::new(()));
    turns.insert(path.to_owned(), Arc::downgrade(&turn));
    turn
}

#[derive(Clone, Debug)]
pub struct LocalFileLockOptions {
    pub stale_ms: u64,
    pub update_ms: Option<u64>,
    pub retry_delays: Vec<Duration>,
    pub realpath: bool,
    pub lockfile_path: Option<PathBuf>,
    pub preserve_path_on_release: bool,
}

impl Default for LocalFileLockOptions {
    fn default() -> Self {
        Self {
            stale_ms: DEFAULT_STALE_MS,
            update_ms: None,
            retry_delays: Vec::new(),
            realpath: true,
            lockfile_path: None,
            preserve_path_on_release: false,
        }
    }
}

pub struct LocalFileLock {
    runtime: Arc<dyn AgentRuntime>,
    path: PathBuf,
    id: String,
    preserve: bool,
    stop: CancellationToken,
    compromised: CancellationToken,
    heartbeat: Option<JoinHandle<()>>,
    turn: Arc<AsyncMutex<()>>,
}

impl LocalFileLock {
    pub fn compromised(&self) -> CancellationToken {
        self.compromised.clone()
    }
    pub fn is_compromised(&self) -> bool {
        self.compromised.is_cancelled()
    }
    pub fn throw_if_compromised(&self, message: Option<&str>) -> Result<()> {
        if self.is_compromised() {
            return Err(system(
                "ECOMPROMISED",
                message.unwrap_or("Unable to update lock within the stale threshold"),
            ));
        }
        Ok(())
    }
    pub async fn is_current(&self) -> Result<bool> {
        if self.is_compromised() {
            return Ok(false);
        }
        Ok(inspect(files(self.runtime.as_ref())?, &self.path)
            .await?
            .is_some_and(|stat| stat.identity == self.id))
    }
    pub async fn release(&mut self) -> Result<()> {
        if let Some(task) = self.heartbeat.take() {
            self.stop.cancel();
            task.await
                .map_err(|error| Error::message(error.to_string()))?;
            if !self.preserve && !self.is_compromised() {
                let _turn = self.turn.lock().await;
                claim_directory(files(self.runtime.as_ref())?, &self.path, &self.id, None).await?;
            }
        }
        Ok(())
    }
    pub async fn retire(&self, stale_ms: u64) -> Result<()> {
        let _turn = self.turn.lock().await;
        if self.preserve && self.is_current().await? {
            let _ = files(self.runtime.as_ref())?
                .touch(&self.path, now_ms() - stale_ms.max(2_000) as f64 - 1000.0)
                .await;
        }
        Ok(())
    }
}

impl Drop for LocalFileLock {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

pub async fn with_local_file_lock<T>(
    runtime: Arc<dyn AgentRuntime>,
    target: &Path,
    mut options: LocalFileLockOptions,
    operation: impl Future<Output = Result<T>>,
) -> Result<T> {
    options.preserve_path_on_release = true;
    let stale = options.stale_ms;
    let mut lock = acquire_local_file_lock(runtime, target, options).await?;
    let mut result = operation.await;
    if result.is_ok() {
        result = result.and_then(|value| lock.throw_if_compromised(None).map(|()| value));
    }
    lock.release().await?;
    lock.retire(stale).await?;
    result
}

pub async fn acquire_local_file_lock(
    runtime: Arc<dyn AgentRuntime>,
    target: &Path,
    options: LocalFileLockOptions,
) -> Result<LocalFileLock> {
    let fs = files(runtime.as_ref())?;
    let canonical = if options.realpath {
        fs.canonical_path(target).await?
    } else {
        resolve(runtime.cwd(), target)
    };
    let path = options
        .lockfile_path
        .unwrap_or_else(|| suffix(&canonical, ".lock"));
    let stale = options.stale_ms.max(2_000);
    let update = options
        .update_ms
        .unwrap_or(stale / 2)
        .clamp(1_000, stale / 2);
    let mut retries = options.retry_delays.into_iter();
    let turn = turn(&path);
    let initial = loop {
        let attempt = {
            let _turn = turn.lock().await;
            acquire_directory(fs, &path, stale).await
        };
        match attempt {
            Ok(stat) => break stat,
            Err(error) => match retries.next() {
                Some(delay) => tokio::time::sleep(delay).await,
                None => return Err(error),
            },
        }
    };
    let stop = CancellationToken::new();
    let compromised = CancellationToken::new();
    let id = initial.identity.clone();
    let task = tokio::spawn(heartbeat(Heartbeat {
        runtime: runtime.clone(),
        path: path.clone(),
        initial,
        stale,
        update,
        stop: stop.clone(),
        compromised: compromised.clone(),
    }));
    Ok(LocalFileLock {
        runtime,
        path,
        id,
        preserve: options.preserve_path_on_release,
        stop,
        compromised,
        heartbeat: Some(task),
        turn,
    })
}

async fn acquire_directory(
    fs: &dyn RuntimeFiles,
    path: &Path,
    stale_ms: u64,
) -> Result<RuntimeFileInfo> {
    match fs.ensure_private_directory(path, false).await {
        Ok(()) => {}
        Err(error) if has_code(&error, "EEXIST") => {
            if let Some(observed) = inspect(fs, path).await?
                && (observed.modified_at.round() >= now_ms() - stale_ms as f64
                    || !claim_directory(
                        fs,
                        path,
                        &observed.identity,
                        Some(observed.modified_at.round()),
                    )
                    .await?)
            {
                return Err(locked());
            }
            fs.ensure_private_directory(path, false)
                .await
                .map_err(|error| {
                    if has_code(&error, "EEXIST") {
                        locked()
                    } else {
                        error
                    }
                })?;
        }
        Err(error) => return Err(error),
    }
    let initial = inspect(fs, path).await?.ok_or_else(locked)?;
    let probe = (now_ms() / 1000.0).ceil() * 1000.0 + 5.0;
    let result = async {
        fs.touch(path, probe).await?;
        let stat = inspect(fs, path).await?.ok_or_else(locked)?;
        if stat.identity != initial.identity {
            return Err(locked());
        }
        Ok(stat)
    }
    .await;
    if result.is_err() {
        let _ = claim_directory(fs, path, &initial.identity, None).await;
    }
    result
}

async fn claim_directory(
    fs: &dyn RuntimeFiles,
    path: &Path,
    id: &str,
    mtime: Option<f64>,
) -> Result<bool> {
    if mtime.is_none()
        && inspect(fs, path)
            .await?
            .is_none_or(|stat| stat.identity != id)
    {
        return Ok(false);
    }
    let reason = if mtime.is_some() {
        "reclaim"
    } else {
        "release"
    };
    let claim = suffix(path, &format!(".{reason}-{}", Uuid::new_v4()));
    if let Err(error) = fs.move_file(path, &claim).await {
        return if has_code(&error, "ENOENT") {
            Ok(true)
        } else {
            Err(error)
        };
    }
    let claimed = inspect(fs, &claim).await;
    let eligible = match claimed {
        Ok(Some(stat)) => {
            stat.identity == id && mtime.is_none_or(|expected| stat.modified_at.round() == expected)
        }
        Ok(None) => return Ok(mtime.is_some()),
        Err(error) => {
            restore(fs, &claim, path).await?;
            return Err(error);
        }
    };
    if !eligible {
        restore(fs, &claim, path).await?;
        return Ok(false);
    }
    match fs.remove_empty_directory(&claim).await {
        Ok(()) => Ok(true),
        Err(error) => {
            restore(fs, &claim, path).await?;
            if has_code(&error, "ENOENT") {
                return Ok(true);
            }
            if mtime.is_some() && (has_code(&error, "ENOTEMPTY") || has_code(&error, "EEXIST")) {
                return Ok(false);
            }
            Err(error)
        }
    }
}

async fn restore(fs: &dyn RuntimeFiles, claim: &Path, path: &Path) -> Result<()> {
    if inspect(fs, path).await?.is_none() {
        fs.move_file(claim, path).await.or_else(|error| {
            if ["ENOENT", "EEXIST", "ENOTEMPTY"]
                .iter()
                .any(|code| has_code(&error, code))
            {
                Ok(())
            } else {
                Err(error)
            }
        })?;
    }
    Ok(())
}

struct Heartbeat {
    runtime: Arc<dyn AgentRuntime>,
    path: PathBuf,
    initial: RuntimeFileInfo,
    stale: u64,
    update: u64,
    stop: CancellationToken,
    compromised: CancellationToken,
}

async fn heartbeat(state: Heartbeat) {
    let Ok(fs) = files(state.runtime.as_ref()) else {
        state.compromised.cancel();
        return;
    };
    let seconds = state.initial.modified_at.round() % 1000.0 == 0.0;
    let mut mtime = state.initial.modified_at.round();
    let mut delay = state.update;
    let mut last_update = now_ms();
    loop {
        tokio::select! { biased; _ = state.stop.cancelled() => return, _ = tokio::time::sleep(Duration::from_millis(delay)) => {} }
        let result = async {
            let observed = fs.inspect(&state.path).await?;
            if observed.identity != state.initial.identity || observed.modified_at.round() != mtime
            {
                return Err(system(
                    "ECOMPROMISED",
                    "Unable to update lock within the stale threshold",
                ));
            }
            // Use the next whole millisecond. macOS moves a directory's birth time back when its
            // modification time is set before it, and the birth time is part of the identity
            // checked below. The clock here counts whole milliseconds, so the current one can lie
            // before the birth time of a directory created within it, and a beat in that
            // millisecond would compromise its own lock.
            let now = now_ms() + 1.0;
            let desired = if seconds {
                (now / 1000.0).ceil() * 1000.0
            } else {
                now
            };
            fs.touch(&state.path, desired).await?;
            mtime = desired;
            let stat = fs.inspect(&state.path).await?;
            if stat.identity != state.initial.identity || stat.modified_at.round() != mtime {
                return Err(system(
                    "ECOMPROMISED",
                    "Unable to update lock within the stale threshold",
                ));
            }
            Ok(())
        }
        .await;
        if state.stop.is_cancelled() {
            return;
        }
        match result {
            Ok(()) => {
                delay = state.update;
                last_update = now_ms();
            }
            Err(error)
                if has_code(&error, "ENOENT")
                    || has_code(&error, "ECOMPROMISED")
                    || now_ms() > last_update + state.stale as f64 =>
            {
                state.compromised.cancel();
                return;
            }
            Err(_) => delay = 1_000,
        }
    }
}

pub(crate) fn resolve(cwd: &Path, path: &Path) -> PathBuf {
    let path = cwd.join(path);
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if resolved.ends_with("..") || resolved.as_os_str().is_empty() => {
                resolved.push("..");
            }
            Component::ParentDir => {
                resolved.pop();
            }
            other => resolved.push(other.as_os_str()),
        }
    }
    resolved
}
pub(crate) fn suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}
pub(crate) fn files(runtime: &dyn AgentRuntime) -> Result<&dyn RuntimeFiles> {
    runtime.files().ok_or_else(|| {
        Error::message("Memory is unavailable because this host does not provide runtime files.")
    })
}
pub(crate) async fn inspect(fs: &dyn RuntimeFiles, path: &Path) -> Result<Option<RuntimeFileInfo>> {
    match fs.inspect(path).await {
        Ok(stat) => Ok(Some(stat)),
        Err(error) if has_code(&error, "ENOENT") => Ok(None),
        Err(error) => Err(error),
    }
}
pub(crate) fn now_ms() -> f64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as f64
}
pub(crate) fn has_code(error: &Error, code: &str) -> bool {
    error.code().as_deref() == Some(code)
}
fn system(code: &str, message: &str) -> Error {
    Error::System {
        code: code.into(),
        message: message.into(),
    }
}
fn locked() -> Error {
    system("ELOCKED", "Lock file is already being held")
}
