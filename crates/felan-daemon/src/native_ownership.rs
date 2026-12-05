use crate::{Error, Result};
use nix::{
    libc,
    unistd::{Gid, Uid},
};
use std::{
    fs::{File, Metadata, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
pub fn account_uid() -> Result<u32> {
    if !cfg!(all(
        any(target_os = "linux", target_os = "macos"),
        any(target_arch = "x86_64", target_arch = "aarch64")
    )) {
        return Err(Error::new(
            "platform_blocked",
            "Daemon ownership is not available on this platform; other native ABIs require verification. No fallback is permitted.",
        ));
    }
    if Uid::current() != Uid::effective() || Gid::current() != Gid::effective() {
        return Err(Error::new(
            "platform_blocked",
            "Daemon ownership refuses set-ID execution.",
        ));
    }
    Ok(Uid::current().as_raw())
}
pub fn assert_private(m: &Metadata, uid: u32, dir: bool) -> Result<()> {
    if m.uid() != uid
        || m.mode() & 0o077 != 0
        || if dir {
            !m.is_dir()
        } else {
            !m.is_file() || m.nlink() != 1
        }
    {
        return Err(Error::new(
            "unsafe_path",
            "Daemon path must be owner-only, non-symlink and owned by the real OS account (regular files require one link).",
        ));
    }
    Ok(())
}
pub fn assert_owned_file(m: &Metadata, uid: u32) -> Result<()> {
    if !m.is_file() || m.nlink() != 1 || m.uid() != uid {
        return Err(Error::new(
            "unsafe_path",
            "Expected a regular file with one owned link.",
        ));
    }
    Ok(())
}
pub(crate) fn open_file(path: &Path, create: bool, uid: Option<u32>) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    if let Some(uid) = uid {
        let m = f.metadata()?;
        assert_private(&m, uid, false)?;
        let p = path.symlink_metadata()?;
        if (m.dev(), m.ino()) != (p.dev(), p.ino()) {
            return Err(Error::new(
                "unsafe_path",
                "Daemon file changed while opening.",
            ));
        }
    }
    Ok(f)
}
pub fn try_lock(f: &File) -> Result<bool> {
    match f.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(e)) => Err(Error::new(
            "native_failure",
            format!(
                "flock failed (errno {}).",
                e.raw_os_error().unwrap_or_default()
            ),
        )),
    }
}
pub(crate) fn lock_file(path: &Path, uid: Option<u32>) -> Result<Option<File>> {
    let f = open_file(path, true, uid)?;
    Ok(try_lock(&f)?.then_some(f))
}
pub const SOCKET_LIMIT: usize = if cfg!(target_os = "macos") { 103 } else { 107 };
fn native_failure(op: &str, errno: nix::errno::Errno) -> Error {
    Error::new(
        "native_failure",
        format!("{op} failed (errno {}).", errno as i32),
    )
}
pub fn peer_uid(fd: &impl std::os::fd::AsFd) -> Result<u32> {
    #[cfg(target_os = "macos")]
    {
        Ok(nix::unistd::getpeereid(fd)
            .map_err(|e| native_failure("getpeereid", e))?
            .0
            .as_raw())
    }
    #[cfg(target_os = "linux")]
    {
        Ok(
            nix::sys::socket::getsockopt(fd, nix::sys::socket::sockopt::PeerCredentials)
                .map_err(|e| native_failure("SO_PEERCRED", e))?
                .uid(),
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = fd;
        Err(Error::new("platform_blocked", "Unsupported Unix platform."))
    }
}
pub(crate) fn exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
