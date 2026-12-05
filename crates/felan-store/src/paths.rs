use crate::{Result, StoreError, invalid};
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    fs::{File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

/// The daemon retains the lock and root set. Store calls check that live lease before using a path.
pub trait Ownership: Send + Sync {
    fn namespace_id(&self) -> &str;
    fn agent_dir(&self) -> &Path;
    fn roots(&self) -> Vec<PathBuf>;
    fn assert_current(&self) -> Result<()>;
    /// Recheck the directory identity in `assert_current` until the returned guard is dropped.
    fn watch_path(&self, path: &Path) -> Result<Box<dyn Send + Sync>>;
    fn canonical_path(&self, path: &Path) -> Result<PathBuf>;
    fn assert_owns_path(&self, path: &Path) -> Result<PathBuf>;
    fn own_root(&self, path: &Path) -> Result<()>;
    #[cfg(windows)]
    fn assert_owned_file(&self, path: &Path, file: &File) -> Result<()>;
    #[cfg(windows)]
    fn create_store_directory(&self, path: &Path) -> Result<()>;
}
fn lost() -> StoreError {
    StoreError::new(
        "ownership_lost",
        "A daemon-owned path was replaced or removed. Stop this instance before recovery.",
    )
}
#[derive(Debug)]
pub(crate) struct Pin {
    path: PathBuf,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    identity: same_file::Handle,
}
impl Pin {
    pub(crate) fn new(path: &Path) -> Result<Self> {
        #[cfg(unix)]
        let identity = {
            let m = fs::symlink_metadata(path)?;
            (m.dev(), m.ino())
        };
        #[cfg(windows)]
        let identity = same_file::Handle::from_path(path)?;
        Ok(Self {
            path: path.to_owned(),
            identity,
        })
    }
    pub(crate) fn check(&self) -> Result<()> {
        if Self::new(&self.path).is_ok_and(|p| p.identity == self.identity) {
            Ok(())
        } else {
            Err(lost())
        }
    }
}
pub fn guard_owned_paths<'a>(
    owner: &'a dyn Ownership,
    paths: &[&Path],
) -> Result<impl Fn() -> Result<()> + 'a> {
    let mut targets = vec![];
    let mut pins = vec![];
    for &path in paths {
        let actual = owner.assert_owns_path(path)?;
        for p in actual.ancestors() {
            match Pin::new(p) {
                Ok(pin) => pins.push(pin),
                Err(e) if matches!(e.cause, crate::Cause::Io(io::ErrorKind::NotFound, _)) => (),
                Err(e) => return Err(e),
            }
        }
        targets.push((path.to_owned(), actual));
    }
    Ok(move || {
        owner.assert_current()?;
        for pin in &pins {
            pin.check()?;
        }
        for (path, actual) in &targets {
            if owner.assert_owns_path(path)? != *actual {
                return Err(StoreError::new(
                    "ownership_lost",
                    "An owned path changed its canonical destination.",
                ));
            }
        }
        owner.assert_current()
    })
}
pub(crate) fn durable() -> bool {
    std::env::var_os("FELAN_TEST_SKIP_FSYNC").as_deref() != Some(std::ffi::OsStr::new("1"))
}
pub(crate) fn sync(file: &File) -> Result<()> {
    if durable() {
        file.sync_all()?;
    }
    Ok(())
}
pub fn sync_owned_directory(owner: &dyn Ownership, path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        let actual = owner.assert_owns_path(path)?;
        guard_owned_paths(owner, &[&actual])?()
    }
    #[cfg(unix)]
    {
        sync_directory_with(owner, path, |p| {
            OpenOptions::new()
                .read(true)
                .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
                .open(p)
        })
    }
}
#[cfg(unix)]
pub(crate) fn sync_directory_with(
    owner: &dyn Ownership,
    path: &Path,
    open: impl FnOnce(&Path) -> io::Result<File>,
) -> Result<()> {
    let actual = owner.assert_owns_path(path)?;
    let check = guard_owned_paths(owner, &[&actual])?;
    let file = open(&actual)?;
    let m = file.metadata()?;
    if (m.dev(), m.ino()) != Pin::new(&actual)?.identity {
        return Err(StoreError::new(
            "ownership_lost",
            "Directory changed while syncing.",
        ));
    }
    check()?;
    sync(&file)?;
    check()
}
pub fn prepare_control_directory(owner: &dyn Ownership, path: &Path) -> Result<PathBuf> {
    let actual = owner.assert_owns_path(path)?;
    let check = guard_owned_paths(owner, &[path])?;
    #[cfg(unix)]
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&actual)?;
    #[cfg(windows)]
    owner.create_store_directory(&actual)?;
    check()?;
    if owner.canonical_path(&actual)? != actual {
        return Err(StoreError::new(
            "ownership_lost",
            "Directory changed while creating it.",
        ));
    }
    for dir in actual.ancestors() {
        sync_owned_directory(owner, dir)?;
        if owner.roots().contains(&dir.to_owned()) {
            return Ok(actual);
        }
    }
    Err(invalid("Control directory is outside owned store roots."))
}
pub(crate) fn open_file(
    owner: &dyn Ownership,
    path: &Path,
    write: bool,
    create: bool,
) -> Result<File> {
    owner.assert_current()?;
    let mut opts = OpenOptions::new();
    opts.read(!create).write(write).create_new(create);
    #[cfg(unix)]
    opts.mode(0o600).custom_flags(nix::libc::O_NOFOLLOW);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000);
    }
    let f = opts.open(path)?;
    #[cfg(windows)]
    owner.assert_owned_file(path, &f)?;
    Ok(f)
}
