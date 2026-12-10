use crate::{Error, Result};
use felan_protocol::DaemonIdentity;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const TRIAL_HOME_ENV: &str = "FELAN_RUST_TRIAL_HOME";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TargetKind {
    #[default]
    Isolated,
    Trial,
    #[cfg(feature = "production-target")]
    Production,
}

#[derive(Clone, Debug)]
pub struct DaemonTarget {
    pub kind: TargetKind,
    pub directory: PathBuf,
    pub namespace_id: String,
    pub store_roots: Option<Vec<PathBuf>>,
}
fn invalid(s: &str) -> Error {
    Error::new("invalid_target", s)
}
impl DaemonTarget {
    pub fn trial(directory: impl Into<PathBuf>) -> Self {
        Self {
            kind: TargetKind::Trial,
            directory: directory.into(),
            namespace_id: String::new(),
            store_roots: None,
        }
    }

    pub fn parse(v: &Value) -> Result<Self> {
        let kind = &v["kind"];
        if kind == "production" {
            #[cfg(feature = "production-target")]
            return Self::parse_production(v);
            #[cfg(not(feature = "production-target"))]
            return Err(invalid(
                "Production daemon targets are disabled before cutover. Use an explicit isolated target.",
            ));
        }
        if kind == "trial" {
            if !v
                .as_object()
                .is_some_and(|o| o.len() == 2 && v["directory"].is_string())
            {
                return Err(invalid("Invalid trial daemon target fields."));
            }
            return Ok(Self::trial(v["directory"].as_str().unwrap()));
        }
        if kind != "isolated" {
            return Err(invalid(
                "An explicit production or isolated target is required.",
            ));
        }
        if v.as_object().is_some_and(|o| {
            o.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "kind" | "directory" | "namespaceId" | "storeRoots"
                )
            })
        }) {
            return Err(invalid("Invalid daemon target fields."));
        }
        Ok(Self {
            kind: TargetKind::Isolated,
            directory: v["directory"].as_str().unwrap_or_default().into(),
            namespace_id: v["namespaceId"].as_str().unwrap_or_default().into(),
            store_roots: parse_store_roots(v)?,
        })
    }

    #[cfg(feature = "production-target")]
    fn parse_production(v: &Value) -> Result<Self> {
        if v.as_object().is_some_and(|o| {
            o.keys()
                .any(|k| !matches!(k.as_str(), "kind" | "agentDir" | "storeRoots"))
        }) {
            return Err(invalid("Invalid daemon target fields."));
        }
        if !v["storeRoots"].is_array() {
            return Err(invalid(
                "Production targets require an explicit store-root array.",
            ));
        }
        Ok(Self {
            kind: TargetKind::Production,
            directory: v["agentDir"].as_str().unwrap_or_default().into(),
            namespace_id: "production".into(),
            store_roots: parse_store_roots(v)?,
        })
    }
}

fn parse_store_roots(v: &Value) -> Result<Option<Vec<PathBuf>>> {
    v.get("storeRoots")
        .map(|a| {
            a.as_array()
                .and_then(|a| {
                    a.iter()
                        .map(|v| v.as_str().map(PathBuf::from))
                        .collect::<Option<Vec<_>>>()
                })
                .ok_or_else(|| invalid("Store roots must be an array of absolute paths."))
        })
        .transpose()
}
#[derive(Clone, Debug)]
pub struct LaunchArgs {
    pub target: DaemonTarget,
    pub foreground: bool,
    pub host_config: Option<PathBuf>,
    pub replacing: Option<DaemonIdentity>,
    pub provider_digest: Option<String>,
    pub config_digest: Option<String>,
}
impl LaunchArgs {
    pub fn parse(args: &[String]) -> Result<Self> {
        let err = || invalid("Invalid daemon launch arguments.");
        let bounded = |s: &&String| s.encode_utf16().count() <= 65536 && !s.is_empty();
        let mut it = args.iter();
        let json = |s: &str| felan_json::parse(s).map_err(|e| invalid(&e.to_string()));
        let target = DaemonTarget::parse(&json(it.next().filter(bounded).ok_or_else(err)?)?)?;
        let mut launch = Self {
            target,
            foreground: false,
            host_config: None,
            replacing: None,
            provider_digest: None,
            config_digest: None,
        };
        while let Some(opt) = it.next() {
            match opt.as_str() {
                "--foreground" if !launch.foreground => launch.foreground = true,
                "--host-config" if launch.host_config.is_none() => {
                    launch.host_config = Some(it.next().filter(bounded).ok_or_else(err)?.into())
                }
                "--replace" if launch.replacing.is_none() => {
                    let v = felan_protocol::parse_named(
                        "DaemonIdentitySchema",
                        &json(it.next().filter(bounded).ok_or_else(err)?)?,
                    )?;
                    launch.replacing = Some(serde_json::from_value(v).map_err(|_| err())?);
                }
                "--provider-digest" | "--config-digest" => {
                    let value = if opt == "--provider-digest" {
                        &mut launch.provider_digest
                    } else {
                        &mut launch.config_digest
                    };
                    if value.is_some() {
                        return Err(err());
                    }
                    let hex = it.next().ok_or_else(err)?;
                    if hex.len() != 64
                        || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    {
                        return Err(err());
                    }
                    *value = Some(hex.clone());
                }
                _ => return Err(err()),
            }
        }
        Ok(launch)
    }
}
#[cfg(not(unix))]
pub fn resolve_daemon_target(_: &DaemonTarget, _: &Path) -> Result<ResolvedDaemonTarget> {
    Err(Error::new(
        "platform_blocked",
        "Unix socket operations are unavailable on Windows.",
    ))
}
#[cfg(not(unix))]
#[derive(Debug)]
pub struct ResolvedDaemonTarget;
#[cfg(unix)]
pub use unix::*;
#[cfg(unix)]
#[path = "target_trial.rs"]
mod trial;
#[cfg(unix)]
mod unix {
    use super::trial::ProtectedPaths;
    use super::*;
    use crate::native_ownership::{SOCKET_LIMIT, account_uid, assert_private, exists};
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, MetadataExt},
        path::Component,
    };
    #[derive(Clone, Debug)]
    pub struct PathIdentity {
        pub path: PathBuf,
        pub dev: u64,
        pub ino: u64,
        pub mode: u32,
        pub uid: u32,
        pub links: u64,
    }
    impl PathIdentity {
        pub fn read(p: &Path) -> Result<Self> {
            let m = p.symlink_metadata()?;
            Ok(Self {
                path: p.into(),
                dev: m.dev(),
                ino: m.ino(),
                mode: m.mode(),
                uid: m.uid(),
                links: if m.is_dir() { 0 } else { m.nlink() },
            })
        }
        pub fn check(&self) -> Result<()> {
            if self
                .path
                .symlink_metadata()
                .is_ok_and(|m| m.ino() == self.ino && m.dev() == self.dev)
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
    #[derive(Clone, Debug)]
    pub struct ResolvedDaemonTarget {
        pub(crate) namespace_id: String,
        pub(crate) uid: u32,
        pub(crate) coordinator: PathBuf,
        pub(crate) directory: PathBuf,
        pub(crate) runtime: PathBuf,
        pub(crate) agent: PathBuf,
        pub(crate) endpoint: PathBuf,
        pub(super) roots: std::sync::Arc<std::sync::RwLock<Vec<PathBuf>>>,
        pub(crate) pins: Vec<PathIdentity>,
        pub(super) fixture: PathBuf,
        pub(super) trial: Option<ProtectedPaths>,
    }
    impl ResolvedDaemonTarget {
        pub fn is_trial(&self) -> bool {
            self.trial.is_some()
        }
        pub fn pins(&self) -> &[PathIdentity] {
            &self.pins
        }
        pub fn namespace_id(&self) -> &str {
            &self.namespace_id
        }
        pub fn uid(&self) -> u32 {
            self.uid
        }
        pub fn principal(&self) -> String {
            self.uid.to_string()
        }
        pub fn coordinator(&self) -> &Path {
            &self.coordinator
        }
        pub fn runtime_directory(&self) -> &Path {
            &self.runtime
        }
        pub fn directory(&self) -> &Path {
            &self.directory
        }
        pub fn agent_dir(&self) -> &Path {
            &self.agent
        }
        pub fn endpoint(&self) -> &Path {
            &self.endpoint
        }
        pub fn root_set(&self) -> Vec<PathBuf> {
            self.roots.read().unwrap().clone()
        }
        pub(crate) fn add_root(&self, root: PathBuf) -> bool {
            let mut roots = self.roots.write().unwrap();
            if roots.contains(&root) {
                false
            } else {
                roots.push(root);
                true
            }
        }
        pub fn protocol_target(&self) -> Value {
            #[cfg(feature = "production-target")]
            if self.namespace_id == "production" {
                return serde_json::json!({"kind":"production"});
            }
            serde_json::json!({"kind":"isolated","runtimeDir":self.runtime,"fixtureRoot":self.directory})
        }
        pub fn identity(&self, id: &str) -> DaemonIdentity {
            DaemonIdentity {
                namespace_id: self.namespace_id.clone(),
                instance_id: id.into(),
                agent_dir: self.agent.to_string_lossy().into_owned(),
                root_set: self
                    .root_set()
                    .iter()
                    .map(|r| r.to_string_lossy().into_owned())
                    .collect(),
            }
        }
        pub fn assert_identity(
            &self,
            expected: &DaemonIdentity,
            actual: &DaemonIdentity,
        ) -> Result<()> {
            if expected.instance_id != actual.instance_id
                || [expected, actual].iter().any(|i| {
                    i.namespace_id != self.namespace_id
                        || i.agent_dir != self.agent.to_string_lossy()
                })
            {
                return Err(Error::new(
                    "target_mismatch",
                    "Daemon namespace, agent directory or instance differs from the pinned target.",
                ));
            }
            Ok(())
        }
        pub(crate) fn canonical_store(&self, path: &Path, message: &str) -> Result<PathBuf> {
            let canonical = self
                .canonical(path)
                .map_err(|e| outside(e, "root_not_owned", message))?;
            if self.is_trial() && canonical.starts_with(&self.runtime) {
                return Err(Error::new("root_not_owned", message));
            }
            Ok(canonical)
        }
        pub fn open_private_file(&self, path: &Path) -> Result<std::fs::File> {
            crate::native_ownership::open_file(&self.canonical_leaf(path)?, true, Some(self.uid))
        }
        pub(crate) fn canonical_leaf(&self, path: &Path) -> Result<PathBuf> {
            let path = normalize(path)?;
            if path == self.fixture {
                return self.canonical(&path);
            }
            let parent = path.parent().ok_or_else(|| invalid(LEAVES_FIXTURE))?;
            Ok(self
                .canonical(parent)?
                .join(path.file_name().ok_or_else(|| invalid(LEAVES_FIXTURE))?))
        }
        pub fn canonical(&self, path: &Path) -> Result<PathBuf> {
            #[cfg(feature = "production-target")]
            if self.namespace_id == "production" {
                return canonical_prospective(path);
            }
            if let Some(trial) = &self.trial {
                trial.within(&self.directory, path)
            } else {
                canonical(&self.fixture, path, 0)
            }
        }
        pub(crate) fn check_trial_project(&self, cwd: &Path) -> Result<()> {
            match &self.trial {
                Some(trial) => trial.check_project(cwd),
                None => Ok(()),
            }
        }
        pub(crate) fn canonical_cwd(&self, path: &Path) -> Result<PathBuf> {
            match &self.trial {
                Some(trial) => trial.work_directory(path),
                None => self.canonical(path),
            }
        }
    }
    pub(super) fn normalize(p: &Path) -> Result<PathBuf> {
        if !p.is_absolute()
            || p.as_os_str().len() > 4096
            || p.to_str().is_none_or(|s| s.contains('\0'))
        {
            return Err(invalid(
                "Target paths must be bounded absolute paths without NUL.",
            ));
        }
        let mut out = PathBuf::new();
        for c in p.components() {
            if c == Component::ParentDir {
                out.pop();
            } else {
                out.push(c);
            }
        }
        let tmp = Path::new("/tmp").canonicalize()?;
        Ok(if let Ok(rel) = out.strip_prefix("/tmp") {
            tmp.join(rel)
        } else {
            out
        })
    }
    const LEAVES_FIXTURE: &str = "Isolated paths must stay inside the explicit /tmp fixture.";
    fn outside(e: Error, code: &'static str, message: &str) -> Error {
        if e.code == "invalid_target" && e.message == LEAVES_FIXTURE {
            Error::new(code, message)
        } else {
            e
        }
    }
    fn canonical(fixture: &Path, p: &Path, depth: u8) -> Result<PathBuf> {
        let p = normalize(p)?;
        let rel = p
            .strip_prefix(fixture)
            .map_err(|_| invalid(LEAVES_FIXTURE))?;
        if depth > 40 {
            return Err(invalid("Too many symlinks in isolated target."));
        }
        if !fixture.symlink_metadata()?.is_dir() {
            return Err(Error::new(
                "ownership_lost",
                "Isolated fixture directory was replaced.",
            ));
        }
        let mut at = fixture.to_owned();
        let mut parts = rel.components();
        while let Some(c) = parts.next() {
            at.push(c);
            match at.symlink_metadata() {
                Ok(m) if m.is_symlink() => {
                    let dest = at.parent().unwrap().join(fs::read_link(&at)?);
                    let resolved = canonical(fixture, &dest, depth + 1)?;
                    if !exists(&resolved)? {
                        return Err(Error::new("ENOENT", "Symlink destination does not exist."));
                    }
                    return canonical(fixture, &resolved.join(parts.as_path()), depth + 1);
                }
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if !parts.as_path().as_os_str().is_empty() {
                        at.push(parts.as_path());
                    }
                    return Ok(at);
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(at)
    }
    pub(crate) fn overlap(a: &Path, b: &Path) -> bool {
        a.starts_with(b) || b.starts_with(a)
    }
    pub(crate) fn pins(p: &Path, uid: Option<u32>) -> Result<Vec<PathIdentity>> {
        p.ancestors()
            .map(|p| {
                if let Some(uid) = uid {
                    let m = p.symlink_metadata()?;
                    if !m.is_dir()
                        || (m.uid() != uid && m.uid() != 0)
                        || (m.mode() & 0o022 != 0 && !(m.uid() == 0 && m.mode() & 0o1000 != 0))
                    {
                        return Err(Error::new(
                            "unsafe_path",
                            "Daemon path has an untrusted or writable non-sticky ancestor.",
                        ));
                    }
                }
                PathIdentity::read(p)
            })
            .collect()
    }
    pub(crate) fn check(p: &[PathIdentity]) -> Result<()> {
        p.iter().try_for_each(PathIdentity::check)
    }
    pub(super) fn nearest(mut p: &Path) -> Result<&Path> {
        while !exists(p)? {
            p = p
                .parent()
                .ok_or_else(|| invalid("Target filesystem root does not exist."))?;
        }
        Ok(p)
    }
    pub(crate) fn private_dir(p: &Path, uid: u32) -> Result<()> {
        if !exists(p)? {
            if let Some(parent) = p.parent()
                && !exists(parent)?
            {
                private_dir(parent, uid)?;
            }
            match fs::DirBuilder::new().mode(0o700).create(p) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                r => r?,
            }
        }
        assert_private(&p.symlink_metadata()?, uid, true)
    }
    pub(crate) fn store_dir(p: &Path) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(p)?;
        Ok(())
    }
    pub fn resolve_trial_target(directory: &Path) -> Result<ResolvedDaemonTarget> {
        super::trial::resolve(directory, account_uid()?)
    }

    pub fn resolve_daemon_target(
        t: &DaemonTarget,
        coordinator: &Path,
    ) -> Result<ResolvedDaemonTarget> {
        if t.kind == TargetKind::Trial {
            return resolve_trial_target(&t.directory);
        }
        let uid = account_uid()?;
        #[cfg(feature = "production-target")]
        if t.kind == TargetKind::Production {
            let coord = Path::new("/tmp")
                .canonicalize()?
                .join(format!("felan-{uid}-daemon-v1"));
            return resolve_production(t, coord, uid);
        }
        let ns = t.namespace_id.as_bytes();
        if ns.is_empty()
            || ns.len() > 64
            || !ns[0].is_ascii_alphanumeric()
            || !ns
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(b))
            || ns == b"production"
        {
            return Err(invalid(
                "An isolated target requires a non-production namespace ID.",
            ));
        }
        let input = normalize(&t.directory)?;
        let tmp = Path::new("/tmp").canonicalize()?;
        let top = input
            .strip_prefix(&tmp)
            .ok()
            .and_then(|r| r.components().next())
            .ok_or_else(|| invalid("An isolated target requires a private fixture below /tmp."))?;
        let fixture = tmp.join(top);
        if top
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&format!("felan-{uid}-daemon-v1"))
        {
            return Err(invalid(
                "An isolated target cannot contain or use production paths.",
            ));
        }
        assert_private(&fixture.symlink_metadata()?, uid, true)?;
        let directory = canonical(&fixture, &input, 0)?;
        let coord = canonical(&fixture, coordinator, 0)?;
        let agent = canonical(&fixture, &directory.join("agent"), 0).map_err(|e|outside(e,"invalid_target","Isolated agent, runtime and stores must remain inside the canonical fixture directory."))?;
        let runtime = canonical(&fixture, &directory.join("runtime"), 0).map_err(|e| {
            outside(
                e,
                "invalid_target",
                "The isolated runtime directory must not be a symlink.",
            )
        })?;
        if runtime != directory.join("runtime") {
            return Err(invalid(
                "The isolated runtime directory must not be a symlink.",
            ));
        }
        if !agent.starts_with(&directory) {
            return Err(invalid(
                "Isolated agent, runtime and stores must remain inside the canonical fixture directory.",
            ));
        }
        if overlap(&coord, &runtime) || coord == fixture || directory.starts_with(&coord) {
            return Err(invalid("Invalid isolated coordinator directory."));
        }
        let mut all = vec![agent.clone()];
        for p in t
            .store_roots
            .clone()
            .unwrap_or_else(|| vec![agent.join("storage")])
        {
            let root = canonical(&fixture, &p, 0).map_err(|e| {
                outside(
                    e,
                    "invalid_target",
                    "All isolated stores must remain inside the explicit fixture directory.",
                )
            })?;
            if !root.starts_with(&directory) {
                return Err(invalid(
                    "All isolated stores must remain inside the explicit fixture directory.",
                ));
            }
            all.push(root);
        }
        let roots = reduce_roots(all);
        if roots.iter().any(|r| overlap(r, &coord)) {
            return Err(invalid(
                "Store roots cannot overlap the account coordinator.",
            ));
        }
        if exists(&runtime)? {
            assert_private(&runtime.symlink_metadata()?, uid, true)?;
        }
        let mut p = pins(nearest(&runtime)?, Some(uid))?;
        p.extend(pins(nearest(&coord)?, Some(uid))?);
        for r in &roots {
            p.extend(pins(nearest(r)?, None)?);
        }
        let endpoint = endpoint(&runtime)?;
        Ok(ResolvedDaemonTarget {
            namespace_id: t.namespace_id.clone(),
            uid,
            coordinator: coord,
            directory,
            runtime,
            agent,
            endpoint,
            roots: std::sync::Arc::new(std::sync::RwLock::new(roots)),
            pins: p,
            fixture,
            trial: None,
        })
    }
    fn reduce_roots(mut all: Vec<PathBuf>) -> Vec<PathBuf> {
        all.sort_by(|a, b| {
            a.to_str()
                .unwrap()
                .encode_utf16()
                .cmp(b.to_str().unwrap().encode_utf16())
        });
        all.dedup();
        all.iter()
            .filter(|r| !all.iter().any(|a| a != *r && r.starts_with(a)))
            .cloned()
            .collect()
    }

    fn endpoint(runtime: &Path) -> Result<PathBuf> {
        let endpoint = runtime.join("ipc.sock");
        if endpoint.as_os_str().len() > SOCKET_LIMIT {
            return Err(Error::new(
                "invalid_endpoint",
                format!(
                    "Use a shorter explicit runtime directory: endpoint exceeds {SOCKET_LIMIT} bytes."
                ),
            ));
        }
        Ok(endpoint)
    }

    #[cfg(feature = "production-target")]
    fn canonical_prospective(path: &Path) -> Result<PathBuf> {
        let path = normalize(path)?;
        let existing = nearest(&path)?;
        let canonical = existing.canonicalize()?;
        Ok(match path.strip_prefix(existing) {
            Ok(suffix) if !suffix.as_os_str().is_empty() => canonical.join(suffix),
            _ => canonical,
        })
    }

    #[cfg(feature = "production-target")]
    fn resolve_production(
        t: &DaemonTarget,
        coord: PathBuf,
        uid: u32,
    ) -> Result<ResolvedDaemonTarget> {
        let explicit = t
            .store_roots
            .as_ref()
            .ok_or_else(|| invalid("Production targets require an explicit store-root array."))?;
        let agent = canonical_prospective(&t.directory)?;
        let mut all = vec![agent.clone()];
        for path in explicit {
            all.push(canonical_prospective(path)?);
        }
        let roots = reduce_roots(all);
        let runtime = canonical_prospective(&coord.join("production"))?;
        if !runtime.starts_with(&coord) {
            return Err(invalid(
                "Production runtime cannot be redirected outside the account coordinator.",
            ));
        }
        if roots.iter().any(|r| overlap(r, &coord)) {
            return Err(invalid(
                "Store roots cannot overlap the account coordinator.",
            ));
        }
        if exists(&runtime)? {
            assert_private(&runtime.symlink_metadata()?, uid, true)?;
        }
        let mut p = pins(nearest(&runtime)?, Some(uid))?;
        for root in &roots {
            p.extend(pins(nearest(root)?, None)?);
        }
        let endpoint = endpoint(&runtime)?;
        Ok(ResolvedDaemonTarget {
            namespace_id: "production".into(),
            uid,
            coordinator: coord,
            directory: agent.clone(),
            runtime,
            agent: agent.clone(),
            endpoint,
            roots: std::sync::Arc::new(std::sync::RwLock::new(roots)),
            pins: p,
            fixture: agent,
            trial: None,
        })
    }

    #[cfg(all(test, feature = "production-target"))]
    #[test]
    fn production_roots_stay_distinct_from_the_account_coordinator() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let fixture = temp.path().canonicalize().unwrap();
        let coord = fixture.join("account");
        let agent = fixture.join("agent");
        let extra = fixture.join("external");
        let mut target = DaemonTarget::parse(&serde_json::json!({
            "kind": "production", "agentDir": agent,
            "storeRoots": [extra.join("child"), agent.join("storage"), extra, extra]
        }))
        .unwrap();
        let uid = account_uid().unwrap();
        let resolved = resolve_production(&target, coord.clone(), uid).unwrap();
        assert_eq!(resolved.agent_dir(), agent);
        assert_eq!(resolved.endpoint(), coord.join("production/ipc.sock"));
        assert_eq!(resolved.root_set(), [agent, extra]);
        assert_eq!(
            resolved.protocol_target(),
            serde_json::json!({"kind": "production"})
        );
        target.store_roots = Some(vec![coord.clone()]);
        let error = resolve_production(&target, coord, uid).unwrap_err();
        assert_eq!(
            error.message,
            "Store roots cannot overlap the account coordinator."
        );
    }

    pub(crate) fn prepare(t: &mut ResolvedDaemonTarget) -> Result<()> {
        check(&t.pins)?;
        if t.is_trial() {
            t.prepare_trial_home()?;
        }
        store_dir(&t.agent)?;
        for r in &t.root_set() {
            store_dir(r)?;
        }
        private_dir(&t.runtime, t.uid)?;
        check(&t.pins)?;
        t.pins = pins(&t.runtime, Some(t.uid))?;
        for r in &t.root_set() {
            t.pins.extend(pins(r, None)?);
        }
        Ok(())
    }
}
