use crate::{Error, Result};
use std::{
    fs::{self, File, FileTimes, Metadata},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{task::JoinHandle, time::Instant};

const STALE: Duration = Duration::from_secs(30);
// Pi's unpatched synchronous reader treats locks older than ten seconds as stale.
const UPDATE: Duration = Duration::from_secs(5);

pub(super) struct Lease {
    state: Arc<Mutex<LockState>>,
    heartbeat: JoinHandle<()>,
}

impl Lease {
    pub(super) async fn acquire(path: &Path) -> Result<Self> {
        let mut lock_path = path.as_os_str().to_os_string();
        lock_path.push(".lock");
        let lock_path = PathBuf::from(lock_path);
        let deadline = Instant::now() + STALE;
        let mut base_ms = 10;
        #[cfg(windows)]
        let mut permission_retries = 0;
        loop {
            match LockState::acquire(&lock_path) {
                Ok(Some(state)) => {
                    let state = Arc::new(Mutex::new(state));
                    let heartbeat = tokio::spawn(heartbeat(Arc::clone(&state)));
                    return Ok(Self { state, heartbeat });
                }
                Ok(None) => (),
                #[cfg(windows)]
                Err(err) if err.kind() == ErrorKind::PermissionDenied && permission_retries < 5 => {
                    permission_retries += 1;
                }
                Err(err) => return Err(err.into()),
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::msg("Lock file is already being held"));
            }
            let delay = Duration::from_millis(base_ms + rand::random_range(0..base_ms));
            tokio::time::sleep(delay.min(remaining)).await;
            base_ms = (base_ms * 2).min(1_000);
        }
    }

    pub(super) fn with_current<T>(&self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        let state = self.state.lock().map_err(|_| compromised())?;
        state.check()?;
        let result = operation()?;
        state.check()?;
        Ok(result)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.heartbeat.abort();
        if let Ok(mut state) = self.state.lock() {
            if !state.compromised {
                let _ = remove_if_current(&state.path, &state.identity, Some(state.mtime));
            }
            state.compromised = true;
        }
    }
}

struct LockState {
    path: PathBuf,
    identity: Metadata,
    directory: File,
    mtime: SystemTime,
    seconds: bool,
    compromised: bool,
}

impl LockState {
    fn acquire(path: &Path) -> io::Result<Option<Self>> {
        if !acquire_directory(path)? {
            return Ok(None);
        }
        let Some(identity) = metadata(path)? else {
            return Ok(None);
        };
        let initialized: io::Result<Option<Self>> = (|| {
            let directory = open_directory(path)?;
            if !same_directory(&directory.metadata()?, &identity) {
                return Ok(None);
            }
            let probe = millis(SystemTime::now()).div_ceil(1_000) * 1_000 + 5;
            let mtime = stamp(&directory, probe)?;
            if !is_current(path, &identity, Some(mtime))? {
                return Ok(None);
            }
            Ok(Some(Self {
                path: path.to_owned(),
                identity: identity.clone(),
                directory,
                mtime,
                seconds: millis(mtime).is_multiple_of(1_000),
                compromised: false,
            }))
        })();
        if !matches!(initialized, Ok(Some(_))) {
            let _ = remove_if_current(path, &identity, None);
        }
        match initialized {
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            result => result,
        }
    }

    fn check(&self) -> Result<()> {
        if self.compromised || !is_current(&self.path, &self.identity, Some(self.mtime))? {
            return Err(compromised());
        }
        Ok(())
    }

    fn update(&mut self) -> io::Result<bool> {
        if self.compromised || !is_current(&self.path, &self.identity, Some(self.mtime))? {
            return Ok(false);
        }
        let now = millis(SystemTime::now());
        let now = if self.seconds {
            now.div_ceil(1_000) * 1_000
        } else {
            now
        };
        // A path-based update could touch a new holder's directory after stale recovery.
        self.mtime = stamp(&self.directory, now)?;
        is_current(&self.path, &self.identity, Some(self.mtime))
    }
}

async fn heartbeat(state: Arc<Mutex<LockState>>) {
    let mut delay = UPDATE;
    let mut last_update = Instant::now();
    loop {
        tokio::time::sleep(delay).await;
        let Ok(mut state) = state.lock() else { return };
        match state.update() {
            Ok(true) => {
                last_update = Instant::now();
                delay = UPDATE;
            }
            Err(err) if err.kind() != ErrorKind::NotFound && last_update.elapsed() < STALE => {
                delay = Duration::from_secs(1);
            }
            _ => {
                state.compromised = true;
                return;
            }
        }
    }
}

fn acquire_directory(path: &Path) -> io::Result<bool> {
    match fs::create_dir(path) {
        Ok(()) => return Ok(true),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => (),
        Err(err) => return Err(err),
    }
    if let Some(observed) = metadata(path)? {
        let mtime = observed.modified()?;
        if !observed.is_dir()
            || SystemTime::now().duration_since(mtime).unwrap_or_default() <= STALE
            || !remove_if_current(path, &observed, Some(mtime))?
        {
            return Ok(false);
        }
    }
    match fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err),
    }
}

fn remove_if_current(
    path: &Path,
    identity: &Metadata,
    mtime: Option<SystemTime>,
) -> io::Result<bool> {
    if !is_current(path, identity, mtime)? {
        return Ok(false);
    }
    let mut claim = path.as_os_str().to_os_string();
    claim.push(format!(
        ".claim-{}-{:032x}",
        std::process::id(),
        rand::random::<u128>()
    ));
    let claim = PathBuf::from(claim);
    match fs::rename(path, &claim) {
        Ok(()) => (),
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(true),
        Err(err) => return Err(err),
    }
    let removal = (|| {
        if !is_current(&claim, identity, mtime)? {
            return Ok(false);
        }
        match fs::remove_dir(&claim) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == ErrorKind::DirectoryNotEmpty => Ok(false),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(true),
            Err(err) => Err(err),
        }
    })();
    if !matches!(removal, Ok(true)) && metadata(path)?.is_none() {
        match fs::rename(claim, path) {
            Ok(()) => (),
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(err) => return Err(err),
        }
    }
    removal
}

fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn is_current(path: &Path, identity: &Metadata, mtime: Option<SystemTime>) -> io::Result<bool> {
    let Some(current) = metadata(path)? else {
        return Ok(false);
    };
    Ok(same_directory(&current, identity)
        && match mtime {
            Some(mtime) => current.modified()? == mtime,
            None => true,
        })
}

fn same_directory(left: &Metadata, right: &Metadata) -> bool {
    if !left.is_dir() || !right.is_dir() || left.created().ok() != right.created().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev() && left.ino() == right.ino()
    }
    #[cfg(not(unix))]
    {
        left.created().is_ok()
    }
}

fn open_directory(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        File::options()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        File::open(path)
    }
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn stamp(directory: &File, millis: u64) -> io::Result<SystemTime> {
    let time = UNIX_EPOCH + Duration::from_millis(millis);
    directory.set_times(FileTimes::new().set_modified(time).set_accessed(time))?;
    directory.metadata()?.modified()
}

fn compromised() -> Error {
    Error::msg("Unable to update lock within the stale threshold")
}
