use std::path::PathBuf;

use felan_protocol::{DaemonIdentity, DaemonTargetIsolated, literal};
#[cfg(unix)]
use serde::Serialize;

use crate::{Error, Result};

#[derive(Clone, Debug)]
pub struct DaemonTarget {
    pub directory: PathBuf,
    pub namespace_id: String,
    pub store_roots: Option<Vec<PathBuf>>,
    trial: bool,
}

impl DaemonTarget {
    pub fn isolated(directory: impl Into<PathBuf>, namespace_id: impl Into<String>) -> Self {
        Self {
            directory: directory.into(),
            namespace_id: namespace_id.into(),
            store_roots: None,
            trial: false,
        }
    }

    pub fn trial(directory: impl Into<PathBuf>) -> Self {
        let mut target = Self::isolated(directory, String::new());
        target.trial = true;
        target
    }

    pub fn is_trial(&self) -> bool {
        self.trial
    }

    #[cfg(unix)]
    pub fn launch_arg(&self) -> Result<String> {
        if self.is_trial() {
            return felan_json::serialize(
                &serde_json::json!({"kind":"trial", "directory": self.directory}),
            )
            .map_err(|error| Error::new("invalid_target", error.to_string()));
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct LaunchTarget<'a> {
            kind: &'static str,
            directory: &'a std::path::Path,
            namespace_id: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            store_roots: &'a Option<Vec<PathBuf>>,
        }
        Ok(felan_json::to_string(&serde_json::to_value(
            LaunchTarget {
                kind: "isolated",
                directory: &self.directory,
                namespace_id: &self.namespace_id,
                store_roots: &self.store_roots,
            },
        )?))
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedDaemonTarget {
    pub(crate) target: DaemonTarget,
    pub(crate) directory: PathBuf,
    pub(crate) runtime_dir: PathBuf,
    pub(crate) agent_dir: PathBuf,
    pub(crate) root_set: Vec<PathBuf>,
    pub(crate) endpoint: PathBuf,
    #[cfg(unix)]
    pub(crate) uid: u32,
    #[cfg(unix)]
    pub(crate) pins: Vec<unix::Pin>,
}

impl ResolvedDaemonTarget {
    pub fn resolve(target: DaemonTarget) -> Result<Self> {
        #[cfg(unix)]
        {
            unix::resolve(target)
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            Err(crate::error::platform_blocked())
        }
    }

    pub fn namespace_id(&self) -> &str {
        &self.target.namespace_id
    }
    pub fn directory(&self) -> &std::path::Path {
        &self.directory
    }
    pub fn runtime_dir(&self) -> &std::path::Path {
        &self.runtime_dir
    }
    pub fn agent_dir(&self) -> &std::path::Path {
        &self.agent_dir
    }
    pub fn endpoint(&self) -> &std::path::Path {
        &self.endpoint
    }
    pub fn root_set(&self) -> &[PathBuf] {
        &self.root_set
    }

    pub fn protocol_target(&self) -> felan_protocol::DaemonTarget {
        felan_protocol::DaemonTarget::Isolated(Box::new(DaemonTargetIsolated {
            kind: literal::Isolated,
            runtime_dir: self.runtime_dir.to_string_lossy().into_owned(),
            fixture_root: self.directory.to_string_lossy().into_owned(),
        }))
    }

    pub fn assert_identity(
        &self,
        expected: &DaemonIdentity,
        actual: &DaemonIdentity,
    ) -> Result<()> {
        if expected.instance_id != actual.instance_id
            || [expected, actual].iter().any(|id| {
                id.namespace_id != self.namespace_id()
                    || id.agent_dir != self.agent_dir().to_string_lossy()
            })
        {
            return Err(Error::new(
                "target_mismatch",
                "Daemon namespace, agent directory or instance differs from the pinned target.",
            ));
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(crate) mod unix {
    use super::*;
    use nix::unistd::{getegid, geteuid, getgid, getuid};
    use std::{
        fs, io,
        os::unix::fs::MetadataExt,
        path::{Component, Path},
    };

    fn invalid(message: &str) -> Error {
        Error::new("invalid_target", message)
    }
    fn normalize(path: &Path) -> Result<PathBuf> {
        if !path.is_absolute()
            || path.as_os_str().len() > 4096
            || path.to_str().is_none_or(|s| s.contains('\0'))
        {
            return Err(invalid(
                "Target paths must be bounded absolute paths without NUL.",
            ));
        }
        let mut out = PathBuf::new();
        for part in path.components() {
            if part == Component::ParentDir {
                out.pop();
            } else {
                out.push(part);
            }
        }
        if let Ok(rel) = out.strip_prefix("/tmp") {
            return Ok(Path::new("/tmp").canonicalize()?.join(rel));
        }
        Ok(out)
    }

    fn canonical(fixture: &Path, path: &Path, depth: u8) -> Result<PathBuf> {
        let path = normalize(path)?;
        let rel = path
            .strip_prefix(fixture)
            .map_err(|_| invalid("Isolated paths must stay inside the explicit /tmp fixture."))?;
        if depth > 40 {
            return Err(invalid("Too many symlinks in isolated target."));
        }
        let mut at = fixture.to_owned();
        let mut parts = rel.components();
        while let Some(part) = parts.next() {
            at.push(part);
            match at.symlink_metadata() {
                Ok(m) if m.is_symlink() => {
                    let dest = at
                        .parent()
                        .ok_or_else(|| invalid("Invalid symlink path."))?
                        .join(fs::read_link(&at)?);
                    let resolved = canonical(fixture, &dest, depth + 1)?;
                    resolved.symlink_metadata()?;
                    return canonical(fixture, &resolved.join(parts.as_path()), depth + 1);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    // Joining an empty remainder would append a separator, and the daemon
                    // compares the runtime directory as text.
                    let rest = parts.as_path();
                    return Ok(if rest.as_os_str().is_empty() {
                        at
                    } else {
                        at.join(rest)
                    });
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(at)
    }

    pub(crate) fn private_directory(m: &fs::Metadata, uid: u32) -> Result<()> {
        if !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 {
            return Err(Error::new(
                "unsafe_path",
                "Daemon path must be owner-only, non-symlink and owned by the real OS account (regular files require one link).",
            ));
        }
        Ok(())
    }

    #[derive(Clone, Debug)]
    pub(crate) struct Pin {
        path: PathBuf,
        dev: u64,
        ino: u64,
    }
    impl Pin {
        pub(crate) fn new(path: &Path, m: &fs::Metadata) -> Self {
            Self {
                path: path.into(),
                dev: m.dev(),
                ino: m.ino(),
            }
        }
        pub(crate) fn check(&self) -> Result<()> {
            if self
                .path
                .symlink_metadata()
                .is_ok_and(|m| m.dev() == self.dev && m.ino() == self.ino)
            {
                Ok(())
            } else {
                Err(Error::new(
                    "ownership_lost",
                    "A daemon-owned path was replaced or removed. Stop this instance before recovery.",
                ))
            }
        }
    }

    pub(crate) fn pin_directories(path: &Path, uid: u32) -> Result<Vec<Pin>> {
        path.ancestors()
            .map(|p| {
                let m = p.symlink_metadata()?;
                if !m.is_dir()
                    || (m.uid() != 0 && m.uid() != uid)
                    || (m.mode() & 0o022 != 0 && !(m.uid() == 0 && m.mode() & 0o1000 != 0))
                {
                    return Err(Error::new(
                        "unsafe_path",
                        "Daemon path has an untrusted or writable non-sticky ancestor.",
                    ));
                }
                Ok(Pin::new(p, &m))
            })
            .collect()
    }

    pub(super) fn resolve(target: DaemonTarget) -> Result<ResolvedDaemonTarget> {
        if target.is_trial() {
            #[cfg(feature = "trial")]
            return resolve_trial(target);
            #[cfg(not(feature = "trial"))]
            return Err(invalid(
                "Trial daemon targets are unavailable in this client build.",
            ));
        }
        if !cfg!(all(
            any(target_os = "macos", target_os = "linux"),
            any(target_arch = "aarch64", target_arch = "x86_64")
        )) {
            return Err(crate::error::platform_blocked());
        }
        let uid = getuid();
        if geteuid() != uid || getgid() != getegid() {
            return Err(Error::new(
                "platform_blocked",
                "Daemon ownership refuses set-ID execution.",
            ));
        }
        let uid = uid.as_raw();
        let ns = target.namespace_id.as_bytes();
        if ns.is_empty()
            || ns.len() > 64
            || !ns[0].is_ascii_alphanumeric()
            || ns
                .iter()
                .any(|b| !b.is_ascii_alphanumeric() && !b"_-".contains(b))
            || ns == b"production"
        {
            return Err(invalid(
                "An isolated target requires a non-production namespace ID.",
            ));
        }
        let tmp = Path::new("/tmp").canonicalize()?;
        let input = normalize(&target.directory)?;
        let top = input
            .strip_prefix(&tmp)
            .ok()
            .and_then(|r| r.components().next())
            .ok_or_else(|| invalid("An isolated target requires a private fixture below /tmp."))?;
        let fixture = tmp.join(top);
        if top
            .as_os_str()
            .eq_ignore_ascii_case(format!("felan-{uid}-daemon-v1"))
        {
            return Err(invalid(
                "An isolated target cannot contain or use production paths.",
            ));
        }
        let fixture_metadata = fixture.symlink_metadata()?;
        private_directory(&fixture_metadata, uid)?;
        let directory = canonical(&fixture, &input, 0)?;
        let agent_error = || {
            invalid(
                "Isolated agent, runtime and stores must remain inside the canonical fixture directory.",
            )
        };
        let runtime_error = || invalid("The isolated runtime directory must not be a symlink.");
        let runtime_dir = canonical(&fixture, &directory.join("runtime"), 0).map_err(|e| {
            if e.code == "invalid_target" {
                runtime_error()
            } else {
                e
            }
        })?;
        if runtime_dir != directory.join("runtime") {
            return Err(runtime_error());
        }
        let agent_dir = canonical(&fixture, &directory.join("agent"), 0).map_err(|e| {
            if e.code == "invalid_target" {
                agent_error()
            } else {
                e
            }
        })?;
        if !agent_dir.starts_with(&directory) {
            return Err(agent_error());
        }
        let mut roots = vec![agent_dir.clone()];
        if let Some(paths) = &target.store_roots {
            for path in paths {
                let root_error = || {
                    invalid(
                        "All isolated stores must remain inside the explicit fixture directory.",
                    )
                };
                let root = canonical(&fixture, path, 0).map_err(|e| {
                    if e.code == "invalid_target" {
                        root_error()
                    } else {
                        e
                    }
                })?;
                if !root.starts_with(&directory) {
                    return Err(root_error());
                }
                roots.push(root);
            }
        }
        roots.sort_by(|a, b| {
            a.to_string_lossy()
                .encode_utf16()
                .cmp(b.to_string_lossy().encode_utf16())
        });
        roots.dedup();
        let root_set = roots
            .iter()
            .filter(|r| !roots.iter().any(|p| p != *r && r.starts_with(p)))
            .cloned()
            .collect();
        let mut nearest = runtime_dir.as_path();
        loop {
            match nearest.symlink_metadata() {
                Ok(m) => {
                    if nearest == runtime_dir {
                        private_directory(&m, uid)?;
                    }
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    nearest = nearest
                        .parent()
                        .ok_or_else(|| invalid("Target filesystem root does not exist."))?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        let pins = pin_directories(nearest, uid)?;
        let endpoint = runtime_dir.join("ipc.sock");
        let limit = if cfg!(target_os = "macos") {
            felan_protocol::limits::DARWIN_SOCKET_PATH_BYTES
        } else {
            felan_protocol::limits::LINUX_SOCKET_PATH_BYTES
        };
        if endpoint.as_os_str().len() > limit {
            return Err(Error::new(
                "invalid_endpoint",
                format!(
                    "Use a shorter explicit runtime directory: endpoint exceeds {limit} bytes."
                ),
            ));
        }
        Ok(ResolvedDaemonTarget {
            target,
            directory,
            runtime_dir,
            agent_dir,
            root_set,
            endpoint,
            uid,
            pins,
        })
    }

    #[cfg(feature = "trial")]
    fn resolve_trial(mut target: DaemonTarget) -> Result<ResolvedDaemonTarget> {
        let resolved = felan_daemon::target::resolve_trial_target(&target.directory)
            .map_err(|error| Error::new(error.code, error.message))?;
        resolved
            .check_trial_data_paths()
            .map_err(|error| Error::new(error.code, error.message))?;
        let directory = resolved.directory().to_owned();
        let pins = resolved
            .pins()
            .iter()
            .map(|pin| Pin {
                path: pin.path.clone(),
                dev: pin.dev,
                ino: pin.ino,
            })
            .collect();
        target.directory = directory.clone();
        target.namespace_id = resolved.namespace_id().into();
        Ok(ResolvedDaemonTarget {
            target,
            directory,
            runtime_dir: resolved.runtime_directory().into(),
            agent_dir: resolved.agent_dir().into(),
            root_set: resolved.root_set(),
            endpoint: resolved.endpoint().into(),
            uid: resolved.uid(),
            pins,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::canonical;

        #[test]
        fn a_missing_last_component_gets_no_trailing_separator() {
            let fixture = tempfile::tempdir_in("/tmp").unwrap();
            let fixture = fixture.path().canonicalize().unwrap();
            let runtime = canonical(&fixture, &fixture.join("runtime"), 0).unwrap();
            assert_eq!(runtime, fixture.join("runtime"));
            assert!(!runtime.as_os_str().to_string_lossy().ends_with('/'));
            let nested = canonical(&fixture, &fixture.join("missing/child"), 0).unwrap();
            assert_eq!(nested, fixture.join("missing/child"));
        }
    }
}
