use super::{ResolvedDaemonTarget, TRIAL_HOME_ENV, invalid, unix};
use crate::{
    Error, Result,
    native_ownership::{SOCKET_LIMIT, assert_private},
};
use nix::unistd::{Uid, User};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const PRODUCTION_HOME: &str = "The trial home cannot use or contain a production .felan directory.";
const PRODUCTION_RUNTIME: &str =
    "The trial home cannot use or contain the production daemon coordinator.";
const UNSAFE_HOME: &str = "The trial home must be a directory owned by the real OS account and not writable by group or others.";
const OUTSIDE_HOME: &str = "Trial daemon stores and configuration must stay inside the trial home.";

#[derive(Clone, Debug)]
pub(super) struct ProtectedPaths(Vec<(PathBuf, &'static str)>);

fn prefix(path: &Path, base: &Path) -> bool {
    if cfg!(target_os = "macos") {
        let mut path = path.components();
        base.components().all(|part| {
            path.next()
                .is_some_and(|other| other.as_os_str().eq_ignore_ascii_case(part.as_os_str()))
        })
    } else {
        path.starts_with(base)
    }
}

impl ProtectedPaths {
    fn new(uid: u32) -> Result<Self> {
        let tmp = Path::new("/tmp").canonicalize()?;
        let account = User::from_uid(Uid::from_raw(uid))?
            .ok_or_else(|| invalid("The real OS account has no home directory."))?;
        let mut paths = Self(vec![(
            tmp.join(format!("felan-{uid}-daemon-v1")),
            PRODUCTION_RUNTIME,
        )]);
        let real_home = paths.walk(&account.dir, None, false, 0)?;
        paths.protect_home(&real_home)?;
        if let Some(home) = std::env::home_dir() {
            let home = paths.walk(&home, None, false, 0)?;
            if home != real_home {
                paths.protect_home(&home)?;
            }
        }
        Ok(paths)
    }

    fn protect_home(&mut self, home: &Path) -> Result<()> {
        let path = home.join(".felan");
        // Inspect the .felan entry itself to learn its alias, never a path below it.
        self.0.push((path.clone(), PRODUCTION_HOME));
        let destination = self.walk(&path, None, true, 0)?;
        if destination != path {
            self.0.push((destination, PRODUCTION_HOME));
        }
        Ok(())
    }

    fn guard(&self, path: &Path, allow_home_entry: bool) -> Result<()> {
        for (root, message) in &self.0 {
            if prefix(path, root)
                && !(allow_home_entry && path == root && *message == PRODUCTION_HOME)
            {
                return Err(invalid(message));
            }
        }
        Ok(())
    }

    fn walk(
        &self,
        path: &Path,
        scope: Option<&Path>,
        allow_home_entry: bool,
        depth: u8,
    ) -> Result<PathBuf> {
        let path = unix::normalize(path)?;
        self.guard(&path, allow_home_entry)?;
        if depth > 40 {
            return Err(invalid("Too many symlinks in trial target."));
        }
        let (mut current, rest) = if let Some(root) = scope {
            let rest = path.strip_prefix(root).map_err(|_| invalid(OUTSIDE_HOME))?;
            match root.symlink_metadata() {
                Ok(m) if m.is_dir() => (),
                Ok(_) => return Err(Error::new("ownership_lost", "The trial home was replaced.")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(path),
                Err(e) => return Err(e.into()),
            }
            (root.to_owned(), rest)
        } else {
            (PathBuf::from("/"), path.strip_prefix("/").unwrap())
        };
        let mut parts = rest.components();
        while let Some(part) = parts.next() {
            current.push(part);
            self.guard(&current, allow_home_entry)?;
            match current.symlink_metadata() {
                Ok(m) if m.is_symlink() => {
                    let dest = current.parent().unwrap().join(fs::read_link(&current)?);
                    let dest = if parts.as_path().as_os_str().is_empty() {
                        dest
                    } else {
                        dest.join(parts.as_path())
                    };
                    return self.walk(&dest, scope, false, depth + 1);
                }
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let mut path = current.parent().unwrap().canonicalize()?;
                    path.push(part);
                    if !parts.as_path().as_os_str().is_empty() {
                        path.push(parts.as_path());
                    }
                    self.guard(&path, allow_home_entry)?;
                    return Ok(path);
                }
                Err(error) => return Err(error.into()),
            }
        }
        let path = if rest.as_os_str().is_empty() && scope.is_some() {
            current
        } else {
            current.canonicalize()?
        };
        self.guard(&path, allow_home_entry)?;
        if scope.is_some_and(|root| !path.starts_with(root)) {
            return Err(invalid(OUTSIDE_HOME));
        }
        Ok(path)
    }

    pub(super) fn within(&self, root: &Path, path: &Path) -> Result<PathBuf> {
        self.walk(path, Some(root), false, 0)
    }

    pub(super) fn check_project(&self, cwd: &Path) -> Result<()> {
        for path in [".felan/agents", ".agents/agents", ".agents/skills"] {
            self.work_directory(&cwd.join(path))?;
        }
        if let Some(home) = std::env::home_dir() {
            for path in [".agents/agents", ".agents/skills"] {
                self.work_directory(&home.join(path))?;
            }
        }
        Ok(())
    }

    pub(super) fn work_directory(&self, path: &Path) -> Result<PathBuf> {
        self.walk(path, None, false, 0)
    }
}

fn assert_home(path: &Path, uid: u32) -> Result<()> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() && m.uid() == uid && m.mode() & 0o022 == 0 => Ok(()),
        Ok(_) => Err(Error::new("unsafe_path", UNSAFE_HOME)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn resolve(directory: &Path, uid: u32) -> Result<ResolvedDaemonTarget> {
    if !directory.is_absolute() {
        return Err(invalid("FELAN_RUST_TRIAL_HOME must be an absolute path."));
    }
    let protected = ProtectedPaths::new(uid)?;
    let directory = protected.work_directory(directory)?;
    for (root, message) in &protected.0 {
        if prefix(root, &directory) {
            return Err(invalid(message));
        }
    }
    assert_home(&directory, uid)?;
    let runtime = directory.join("runtime");
    let coordinator = runtime.join("coordinator");
    let endpoint = runtime.join("ipc.sock");
    if endpoint.as_os_str().len() > SOCKET_LIMIT {
        return Err(Error::new(
            "invalid_endpoint",
            format!(
                "Use a shorter explicit runtime directory: endpoint exceeds {SOCKET_LIMIT} bytes."
            ),
        ));
    }
    let pins = if directory.is_dir() {
        for path in [&runtime, &coordinator] {
            match path.symlink_metadata() {
                Ok(m) => assert_private(&m, uid, true)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        unix::pins(unix::nearest(&runtime)?, Some(uid))?
    } else {
        unix::pins(unix::nearest(&directory)?, Some(uid))?
    };
    let hash = hex::encode(Sha256::digest(directory.as_os_str().as_encoded_bytes()));
    Ok(ResolvedDaemonTarget {
        namespace_id: format!("rust-trial-{}", &hash[..32]),
        uid,
        coordinator,
        directory: directory.clone(),
        runtime,
        agent: directory.clone(),
        endpoint,
        roots: std::sync::Arc::new(std::sync::RwLock::new(vec![directory.clone()])),
        pins,
        fixture: directory,
        trial: Some(protected),
    })
}

impl ResolvedDaemonTarget {
    pub fn assert_trial_environment(&self) -> Result<()> {
        let Some(trial) = &self.trial else {
            return Ok(());
        };
        let path = std::env::var_os(TRIAL_HOME_ENV)
            .ok_or_else(|| invalid("Trial daemon targets require FELAN_RUST_TRIAL_HOME."))?;
        if trial.work_directory(Path::new(&path))? != self.directory {
            return Err(invalid(
                "The daemon trial target differs from FELAN_RUST_TRIAL_HOME.",
            ));
        }
        Ok(())
    }

    pub fn prepare_trial_home(&self) -> Result<()> {
        unix::check(self.pins())?;
        assert_home(&self.directory, self.uid)?;
        if !self.directory.is_dir() {
            match fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(&self.directory)
            {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                r => r?,
            }
        }
        assert_home(&self.directory, self.uid)?;
        unix::check(self.pins())
    }

    pub fn check_trial_data_paths(&self) -> Result<()> {
        if self.is_trial() {
            for path in [
                ".env",
                "APPEND_SYSTEM.md",
                "auth.json",
                "daemon-store-roots.json",
                "executions",
                "host.json",
                "memory/v1",
                "models.json",
                "models-store.json",
                "sessions",
                "settings.json",
                "storage/agent",
                "storage/sessions",
                "storage/setup",
                "tui/settings.json",
                "themes",
                "agents",
            ] {
                let requested = self.directory.join(path);
                if self.canonical(&requested)? != requested {
                    return Err(invalid("Trial daemon data paths must not be symlinks."));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trial_home_refuses_another_owner() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let uid = home.path().symlink_metadata().unwrap().uid();
        let error = assert_home(home.path(), uid ^ 1).unwrap_err();
        assert_eq!(error.code, "unsafe_path");
        assert_eq!(error.message, UNSAFE_HOME);
    }
}
