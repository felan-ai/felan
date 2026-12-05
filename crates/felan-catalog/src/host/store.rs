use std::{
    ffi::OsString,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde_json::{Map, Value};

#[derive(Clone, Debug, Default)]
pub struct ModelsCache {
    entries: Map<String, Value>,
}

impl ModelsCache {
    pub fn from_json(text: &str) -> io::Result<Self> {
        if text.is_empty() {
            return Ok(Self::default());
        }
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        match felan_json::parse(text)? {
            Value::Object(entries) => Ok(Self { entries }),
            _ => Err(io::Error::new(
                ErrorKind::InvalidData,
                "Invalid models-store.json: expected an object",
            )),
        }
    }

    pub fn into_json(self) -> String {
        let mut value = Value::Object(self.entries);
        felan_json::order_keys(&mut value);
        felan_json::to_string_pretty(&value)
    }

    pub fn get(&self, provider: &str) -> Option<&Value> {
        self.entries.get(provider).filter(|entry| is_present(entry))
    }

    pub fn write(&mut self, provider: impl Into<String>, entry: Value) {
        self.entries.insert(provider.into(), entry);
    }

    pub fn delete(&mut self, provider: &str) -> Option<Value> {
        self.entries.shift_remove(provider)
    }
}

pub struct FileModelsStore {
    path: PathBuf,
}

impl FileModelsStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn load(&self) -> io::Result<ModelsCache> {
        let (path, lock) = self.lock()?;
        let cache = load(&path);
        lock.check()?;
        cache
    }

    pub fn read(&self, provider: &str) -> io::Result<Option<Value>> {
        Ok(self.load()?.delete(provider).filter(is_present))
    }

    pub fn write(&self, provider: &str, entry: Value) -> io::Result<()> {
        self.update(|cache| {
            cache.write(provider, entry);
            true
        })
    }

    pub fn delete(&self, provider: &str) -> io::Result<()> {
        self.update(|cache| {
            cache.delete(provider);
            true
        })
    }

    /// Imports offline entries without replacing a catalog saved by another writer.
    pub fn write_missing(&self, entries: Map<String, Value>) -> io::Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        self.update(|cache| {
            let mut changed = false;
            for (provider, entry) in entries {
                if cache.get(&provider).is_none() {
                    cache.write(provider, entry);
                    changed = true;
                }
            }
            changed
        })
    }

    fn update(&self, change: impl FnOnce(&mut ModelsCache) -> bool) -> io::Result<()> {
        let (path, lock) = self.lock()?;
        let mut cache = load(&path)?;
        if !change(&mut cache) {
            return lock.check();
        }
        let text = cache.into_json();
        lock.check()?;
        write_options()
            .truncate(true)
            .open(&path)?
            .write_all(text.as_bytes())?;
        lock.check()
    }

    fn lock(&self) -> io::Result<(PathBuf, DirectoryLock)> {
        let path = std::path::absolute(&self.path)?;
        if let Some(parent) = path.parent() {
            let mut builder = DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(parent)?;
        }
        let initialize = !path.try_exists()?;
        if initialize {
            write_options().append(true).open(&path)?;
        }
        let path = path.canonicalize()?;
        let lock = DirectoryLock::acquire(&path)?;
        if initialize && fs::metadata(&path)?.len() == 0 {
            lock.check()?;
            write_options().append(true).open(&path)?.write_all(b"{}")?;
        }
        Ok((path, lock))
    }
}

fn is_present(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

fn load(path: &Path) -> io::Result<ModelsCache> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(ModelsCache::default()),
        Err(error) => return Err(error),
    };
    ModelsCache::from_json(&String::from_utf8_lossy(&bytes))
}

fn write_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

struct DirectoryLock {
    path: PathBuf,
    modified: SystemTime,
}

impl DirectoryLock {
    fn acquire(path: &Path) -> io::Result<Self> {
        const TIMEOUT: Duration = Duration::from_secs(30);
        let mut lock_path = OsString::from(path.as_os_str());
        lock_path.push(".lock");
        let lock_path = PathBuf::from(lock_path);
        let start = Instant::now();
        let mut delay = Duration::from_millis(10);
        loop {
            match fs::create_dir(&lock_path) {
                Ok(()) => match Self::modified(&lock_path) {
                    Ok(modified) => {
                        return Ok(Self {
                            path: lock_path,
                            modified,
                        });
                    }
                    Err(error) => {
                        let _ = fs::remove_dir(&lock_path);
                        return Err(error);
                    }
                },
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            match Self::modified(&lock_path) {
                Ok(modified) if modified.elapsed().is_ok_and(|age| age > TIMEOUT) => {
                    if Self::modified(&lock_path).is_ok_and(|current| current == modified) {
                        match fs::remove_dir(&lock_path) {
                            Ok(()) => continue,
                            Err(error) if error.kind() == ErrorKind::NotFound => continue,
                            Err(error) => return Err(error),
                        }
                    }
                }
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
            let remaining = TIMEOUT.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    ErrorKind::WouldBlock,
                    "Lock file is already being held",
                ));
            }
            thread::sleep(delay.min(remaining));
            delay = (delay * 2).min(Duration::from_secs(1));
        }
    }

    fn modified(path: &Path) -> io::Result<SystemTime> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                "Invalid models store lock",
            ));
        }
        metadata.modified()
    }

    fn check(&self) -> io::Result<()> {
        if Self::modified(&self.path).is_ok_and(|current| current == self.modified) {
            Ok(())
        } else {
            Err(io::Error::other("Models store lock was compromised"))
        }
    }
}

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        if self.check().is_ok() {
            let _ = fs::remove_dir(&self.path);
        }
    }
}
