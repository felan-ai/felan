use crate::{Error, Result, target::ResolvedDaemonTarget};
use std::{
    fs::{self, FileTimes, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use uuid::Uuid;
#[derive(Clone, Debug)]
pub struct Retries {
    pub count: usize,
    pub factor: f64,
    pub min: Duration,
    pub max: Duration,
    pub randomize: bool,
}
impl Default for Retries {
    fn default() -> Self {
        Self {
            count: 10,
            factor: 2.,
            min: Duration::from_secs(1),
            max: Duration::MAX,
            randomize: false,
        }
    }
}
#[derive(Clone, Debug)]
pub struct LockOptions {
    pub stale: Duration,
    pub update: Option<Duration>,
    pub retries: Option<Retries>,
    pub realpath: bool,
    pub lockfile_path: Option<PathBuf>,
    pub preserve_path_on_release: bool,
}
impl Default for LockOptions {
    fn default() -> Self {
        Self {
            stale: Duration::from_secs(10),
            update: None,
            retries: None,
            realpath: true,
            lockfile_path: None,
            preserve_path_on_release: false,
        }
    }
}
#[derive(Clone, PartialEq)]
struct Identity {
    dev: u64,
    ino: u64,
    birth: Option<SystemTime>,
}
fn identity(m: &fs::Metadata) -> Identity {
    Identity {
        dev: m.dev(),
        ino: m.ino(),
        birth: m.created().ok(),
    }
}
fn held() -> Error {
    Error::new("ELOCKED", "Lock file is already being held")
}
fn compromised() -> Error {
    Error::new(
        "ECOMPROMISED",
        "Unable to update lock within the stale threshold",
    )
}
fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn stamp(path: &Path, t: u64) -> Result<()> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_DIRECTORY)
        .open(path)?;
    let t = UNIX_EPOCH + Duration::from_millis(t);
    f.set_times(FileTimes::new().set_modified(t).set_accessed(t))?;
    Ok(())
}
fn claimed(p: &Path, id: &Identity, observed: Option<u64>) -> Result<bool> {
    let mut name = p.as_os_str().to_owned();
    name.push(format!(
        ".{}-{}-{}",
        if observed.is_some() {
            "reclaim"
        } else {
            "release"
        },
        std::process::id(),
        Uuid::new_v4()
    ));
    let dest = PathBuf::from(name);
    match fs::rename(p, &dest) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        r => r?,
    };
    let result = (|| {
        let m = dest.symlink_metadata()?;
        if identity(&m) != *id || observed.is_some_and(|t| m.modified().ok().map(millis) != Some(t))
        {
            return Ok(false);
        }
        match fs::remove_dir(&dest) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty && observed.is_some() => {
                Ok(false)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(e) => Err(e.into()),
        }
    })();
    if !matches!(result, Ok(true))
        && p.symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        fs::rename(dest, p)?;
    }
    result
}
fn acquire_dir(p: &Path, stale: Duration) -> Result<()> {
    match fs::create_dir(p) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    };
    match p.symlink_metadata() {
        Ok(m) => {
            let time = millis(m.modified()?);
            if u128::from(millis(SystemTime::now()).saturating_sub(time)) <= stale.as_millis()
                || !claimed(p, &identity(&m), Some(time))?
            {
                return Err(held());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    };
    fs::create_dir(p).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            held()
        } else {
            e.into()
        }
    })
}
struct Heartbeat {
    mtime: u64,
    seconds: bool,
    last: SystemTime,
    released: bool,
}
struct Inner {
    path: PathBuf,
    id: Identity,
    state: Mutex<Heartbeat>,
    lost: watch::Sender<Option<Error>>,
    preserve: bool,
}
pub struct LocalFileLock {
    inner: Arc<Inner>,
}
impl LocalFileLock {
    pub async fn acquire(
        target: &ResolvedDaemonTarget,
        path: &Path,
        opts: LockOptions,
    ) -> Result<Self> {
        let lexical = |path: &Path| target.canonical_leaf(&std::path::absolute(path)?);
        let p = if opts.realpath {
            let p = target.canonical(&std::path::absolute(path)?)?;
            p.symlink_metadata()?;
            p
        } else {
            lexical(path)?
        };
        let lock = if let Some(lock) = opts.lockfile_path {
            lexical(&lock)?
        } else {
            let mut lock = p.into_os_string();
            lock.push(".lock");
            lock.into()
        };
        let stale = opts.stale.max(Duration::from_secs(2));
        let update = opts
            .update
            .unwrap_or(stale / 2)
            .min(stale / 2)
            .max(Duration::from_secs(1));
        let mut delays = vec![];
        if let Some(r) = opts.retries {
            if r.min > r.max {
                return Err(Error::new(
                    "invalid_request",
                    "minTimeout is greater than maxTimeout",
                ));
            }
            for i in 0..r.count {
                let jitter = if r.randomize {
                    1. + rand::random::<f64>()
                } else {
                    1.
                };
                delays.push(Duration::from_millis(
                    ((r.min.as_millis() as f64 * jitter * r.factor.powf(i as f64)).round() as u64)
                        .min(u64::try_from(r.max.as_millis()).unwrap_or(u64::MAX)),
                ));
            }
            delays.sort();
        }
        let mut retries = delays.into_iter();
        let (id, mtime) = loop {
            let attempt = (|| {
                acquire_dir(&lock, stale)?;
                let m = lock.symlink_metadata()?;
                let id = identity(&m);
                let r = (|| {
                    let ms = millis(SystemTime::now()).div_ceil(1000) * 1000 + 5;
                    stamp(&lock, ms)?;
                    let m = lock.symlink_metadata()?;
                    if identity(&m) != id {
                        return Err(held());
                    }
                    Ok(millis(m.modified()?))
                })();
                if r.is_err() {
                    let _ = claimed(&lock, &id, None);
                }
                Ok((id, r?))
            })();
            match attempt {
                Ok(v) => break v,
                Err(e) => match retries.next() {
                    None => return Err(e),
                    Some(d) => tokio::time::sleep(d).await,
                },
            }
        };
        let inner = Arc::new(Inner {
            path: lock,
            id,
            state: Mutex::new(Heartbeat {
                mtime,
                seconds: mtime % 1000 == 0,
                last: SystemTime::now(),
                released: false,
            }),
            lost: watch::channel(None).0,
            preserve: opts.preserve_path_on_release,
        });
        let weak = Arc::downgrade(&inner);
        tokio::spawn(async move {
            let mut delay = update;
            loop {
                tokio::time::sleep(delay).await;
                let Some(i) = weak.upgrade() else { break };
                let mut s = i.state.lock().unwrap();
                if s.released {
                    break;
                }
                let now = SystemTime::now();
                let result = (|| {
                    let m = i.path.symlink_metadata()?;
                    if identity(&m) != i.id || millis(m.modified()?) != s.mtime {
                        return Err(compromised());
                    }
                    let ms = millis(now);
                    let ms = if s.seconds {
                        ms.div_ceil(1000) * 1000
                    } else {
                        ms
                    };
                    stamp(&i.path, ms)?;
                    s.mtime = ms;
                    let m = i.path.symlink_metadata()?;
                    if identity(&m) != i.id || millis(m.modified()?) != ms {
                        return Err(compromised());
                    }
                    Ok(())
                })();
                match result {
                    Ok(()) => {
                        s.last = now;
                        delay = update
                    }
                    Err(e)
                        if matches!(e.code, "ENOENT" | "ECOMPROMISED")
                            || now.duration_since(s.last).is_ok_and(|d| d > stale) =>
                    {
                        i.lost
                            .send_replace(Some(Error::new("ECOMPROMISED", e.message)));
                        break;
                    }
                    Err(_) => delay = Duration::from_secs(1),
                }
            }
        });
        Ok(Self { inner })
    }
    pub fn compromised(&self) -> watch::Receiver<Option<Error>> {
        self.inner.lost.subscribe()
    }
    pub fn assert_current(&self) -> Result<()> {
        self.inner.lost.borrow().clone().map_or(Ok(()), Err)
    }
    pub fn is_current(&self) -> Result<bool> {
        if self.assert_current().is_err() {
            return Ok(false);
        }
        match self.inner.path.symlink_metadata() {
            Ok(m) => Ok(identity(&m) == self.inner.id),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    pub fn release(&self) -> Result<()> {
        let mut s = self.inner.state.lock().unwrap();
        if !s.released {
            s.released = true;
            if !self.inner.preserve && self.is_current()? {
                claimed(&self.inner.path, &self.inner.id, None)?;
            }
        }
        Ok(())
    }
    pub fn retire(&self, stale: Duration) -> Result<()> {
        if self.inner.preserve && self.is_current()? {
            let time = millis(SystemTime::now())
                .saturating_sub(stale.max(Duration::from_secs(2)).as_millis() as u64 + 1000);
            let _ = stamp(&self.inner.path, time);
        }
        Ok(())
    }
}
impl Drop for LocalFileLock {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
pub async fn with_local_file_lock<T>(
    target: &ResolvedDaemonTarget,
    path: &Path,
    mut options: LockOptions,
    op: impl AsyncFnOnce(&LocalFileLock) -> Result<T>,
) -> Result<T> {
    let stale = options.stale;
    options.preserve_path_on_release = true;
    let lock = LocalFileLock::acquire(target, path, options).await?;
    let result = async {
        lock.assert_current()?;
        let v = op(&lock).await?;
        lock.assert_current()?;
        Ok(v)
    }
    .await;
    lock.release()?;
    lock.retire(stale)?;
    result
}
