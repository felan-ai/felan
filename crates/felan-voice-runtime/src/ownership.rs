use crate::{VoiceError, VoiceResult, endpoint::path_stat, error};
use nix::{
    errno::Errno,
    sys::signal::kill,
    unistd::{Pid, geteuid},
};
use std::{
    fs,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub const ALREADY_RUNNING: &str = "A voice engine is already running for this agent directory.";
pub struct ListenerClaim {
    directory: PathBuf,
    token: String,
    active: bool,
}
fn remove_claim(directory: &Path, token: &str) -> VoiceResult<()> {
    match fs::remove_file(directory.join(token)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(error(e)),
    }
    match fs::remove_dir(directory) {
        Ok(()) => Ok(()),
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(nix::libc::ENOENT | nix::libc::ENOTEMPTY | nix::libc::EEXIST)
            ) =>
        {
            Ok(())
        }
        Err(e) => Err(error(e)),
    }
}
impl ListenerClaim {
    pub fn release(mut self) -> VoiceResult<()> {
        self.active = false;
        remove_claim(&self.directory, &self.token)
    }
}
impl Drop for ListenerClaim {
    fn drop(&mut self) {
        if self.active {
            let _ = remove_claim(&self.directory, &self.token);
        }
    }
}
fn alive(pid: i32) -> VoiceResult<bool> {
    match kill(Pid::from_raw(pid), None) {
        Ok(()) | Err(Errno::EPERM) => Ok(true),
        Err(Errno::ESRCH) => Ok(false),
        Err(e) => Err(error(e)),
    }
}
pub fn claim_unix_listener(directory: &Path) -> VoiceResult<ListenerClaim> {
    let lock = directory.join("control.lock");
    let prepared = tempfile::Builder::new()
        .prefix(".launch-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(directory)
        .map_err(error)?;
    let token = format!(
        "{}-{}",
        std::process::id(),
        prepared.path().file_name().unwrap().to_string_lossy()
    );
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(prepared.path().join(&token))
        .map_err(error)?;
    for _ in 0..8 {
        match fs::rename(prepared.path(), &lock) {
            Ok(()) => {
                let _ = prepared.keep();
                return Ok(ListenerClaim {
                    directory: lock,
                    token,
                    active: true,
                });
            }
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(nix::libc::ENOTEMPTY | nix::libc::EEXIST)
                ) => {}
            Err(e) if e.raw_os_error() == Some(nix::libc::ENOTDIR) => {
                return Err(VoiceError(format!(
                    "ENOTDIR: not a directory, rename '{}' -> '{}'",
                    prepared.path().display(),
                    lock.display()
                )));
            }
            Err(e) => return Err(error(e)),
        }
        let Some(stat) = path_stat(&lock)? else {
            continue;
        };
        if !stat.is_dir() || stat.uid() != geteuid().as_raw() || stat.mode() & 0o077 != 0 {
            return Err(VoiceError(format!(
                "Unsafe voice control lock: {}",
                lock.display()
            )));
        }
        let entries = match fs::read_dir(&lock) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(error(e)),
        };
        let tokens: Vec<_> = entries.collect::<Result<Vec<_>, _>>().map_err(error)?;
        if tokens.is_empty() {
            continue;
        }
        let current = tokens[0].file_name();
        let text = current.to_string_lossy();
        let pid = text.split_once("-.launch-").and_then(|(pid, suffix)| {
            (pid.len() <= 10
                && pid.bytes().all(|c| c.is_ascii_digit())
                && !suffix.is_empty()
                && suffix.bytes().all(|c| c.is_ascii_alphanumeric()))
            .then(|| pid.parse::<i32>().ok())
            .flatten()
            .filter(|pid| *pid > 0)
        });
        if tokens.len() != 1 || pid.is_none() {
            return Err(VoiceError(format!(
                "Invalid voice control lock: {}",
                lock.display()
            )));
        }
        if alive(pid.unwrap())? {
            return Err(VoiceError(ALREADY_RUNNING.into()));
        }
        remove_claim(&lock, &text)?;
    }
    Err(VoiceError(format!(
        "Voice control lock changed repeatedly: {}",
        lock.display()
    )))
}
