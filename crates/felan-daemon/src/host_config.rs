use crate::{Error, Result};
use felan_protocol::{DependencyInstalls, Schema, parse_schema};
use indexmap::IndexMap;
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub use felan_protocol::release::{DAEMON_VERSION, MANAGER_PACKAGE, MANAGER_VERSION};
static SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
    serde_json::from_str(include_str!("host_config/schema.json"))
        .expect("built-in host config schema")
});
static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:password|passphrase|secret|client[^\n\r\x{2028}\x{2029}]?secret|(?:access|refresh|auth|bearer|api)[^\n\r\x{2028}\x{2029}]?token|token|api[^\n\r\x{2028}\x{2029}]?key|private[^\n\r\x{2028}\x{2029}]?key|credentials?)$").unwrap()
});
static GRANT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9]*(?:[.-][a-z0-9]+)*@[1-9][0-9]{0,4}$").unwrap());
fn invalid(s: impl Into<String>) -> Error {
    Error::new("invalid_host_config", s)
}
fn digest(v: &Value) -> String {
    hex::encode(Sha256::digest(felan_json::to_string(v).as_bytes()))
}

pub fn valid_package_specifier(s: &str) -> bool {
    if s.starts_with('.') || s.len() > 512 {
        return false;
    }
    let scoped = s.starts_with('@');
    let mut count = 0;
    for (i, p) in s.split('/').enumerate() {
        let p = if i == 0 && scoped { &p[1..] } else { p };
        if p.is_empty()
            || matches!(p, "." | "..") && !(scoped && i == 0)
            || !p.bytes().all(|c| {
                c.is_ascii_alphanumeric()
                    || b"._-".contains(&c)
                    || c == b'~' && i > usize::from(scoped)
            })
        {
            return false;
        }
        count += 1;
    }
    count > usize::from(scoped)
}
#[derive(Clone, Debug)]
pub struct HostConfig(Value);
impl HostConfig {
    pub fn parse(raw: &Value) -> Result<Self> {
        let v = parse_schema(&SCHEMA, raw).map_err(|e| invalid(e.message))?;
        let config = Self(v);
        let mut seen = HashSet::new();
        for row in config.services() {
            let key = format!(
                "{}@{}",
                row["id"].as_str().unwrap(),
                felan_json::to_string(&row["major"])
            );
            if !valid_package_specifier(row["use"].as_str().unwrap()) {
                return Err(invalid(format!(
                    "Service {key} must name an installed package export."
                )));
            }
            if !seen.insert(key.clone()) {
                return Err(invalid(format!(
                    "Service {key} has more than one configured provider."
                )));
            }
        }
        seen.clear();
        for row in config.extensions() {
            let p = row["package"].as_str().unwrap();
            if !valid_package_specifier(p) {
                return Err(invalid("Extensions must name installed package exports."));
            }
            if !seen.insert(p.to_owned()) {
                return Err(invalid(format!("Extension {p} is duplicated.")));
            }
            if row["grants"]
                .as_array()
                .is_some_and(|a| a.iter().any(|g| !GRANT.is_match(g.as_str().unwrap())))
            {
                return Err(invalid(format!(
                    "Extension {p} has an invalid service grant."
                )));
            }
        }
        let mut ids = HashSet::new();
        let mut paths = HashSet::new();
        for p in config.0["remote"]["projects"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let path = p["path"].as_str().unwrap();
            if !Path::new(path).is_absolute()
                || path.contains('\0')
                || (path != "/"
                    && path
                        .split('/')
                        .skip(1)
                        .any(|s| matches!(s, "" | "." | "..")))
                || !ids.insert(&p["id"])
                || !paths.insert(path)
            {
                return Err(invalid(
                    "Remote projects require unique IDs and absolute normalized paths.",
                ));
            }
        }
        fn credentials(v: &Value) -> bool {
            match v {
                Value::Object(o) => o
                    .iter()
                    .any(|(k, v)| CREDENTIAL.is_match(k) || credentials(v)),
                Value::Array(a) => a.iter().any(credentials),
                _ => false,
            }
        }
        if credentials(&config.0) {
            return Err(invalid(
                "host.json cannot contain credential values; configure a host-owned secret service.",
            ));
        }
        Ok(config)
    }
    pub fn value(&self) -> &Value {
        &self.0
    }
    pub fn dependency_install_policy(&self, limit: Option<&std::ffi::OsStr>) -> DependencyInstalls {
        use DependencyInstalls::{Allow, Ask, Deny};
        let configured = match self.0["policy"]["dependencyInstalls"].as_str() {
            Some("allow") => Allow,
            Some("deny") => Deny,
            _ => Ask,
        };
        match limit {
            None => configured,
            Some(value) if value.is_empty() || value == "allow" => configured,
            Some(value) if value == "ask" && configured != Deny => Ask,
            _ => Deny,
        }
    }
    pub fn services(&self) -> &[Value] {
        self.0["services"].as_array().unwrap()
    }
    pub fn extensions(&self) -> &[Value] {
        self.0["extensions"].as_array().unwrap()
    }
}
#[derive(Debug, Clone)]
pub struct LoadedHostConfig {
    pub config: HostConfig,
    pub path: PathBuf,
    pub kind: &'static str,
    pub digest: String,
}
fn unavailable_config_file(path: &Path, error: std::io::Error) -> Error {
    #[cfg(unix)]
    let code = error.raw_os_error().and_then(|code| {
        let errno = nix::errno::Errno::from_raw(code);
        (errno != nix::errno::Errno::UnknownErrno).then(|| format!(" ({errno:?})"))
    });
    #[cfg(not(unix))]
    let code = match error.kind() {
        std::io::ErrorKind::NotFound => Some(" (ENOENT)".to_owned()),
        std::io::ErrorKind::PermissionDenied => Some(" (EACCES)".to_owned()),
        _ => None,
    };
    Error::new(
        "unsafe_host_config",
        format!(
            "Cannot open host.json at {}{}.",
            path.display(),
            code.unwrap_or_default()
        ),
    )
}

#[cfg(unix)]
fn is_private_agent_file(agent_dir: &Path, path: &Path, opened: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(uid) = crate::native_ownership::account_uid() else {
        return false;
    };
    if crate::native_ownership::assert_owned_file(opened, uid).is_err()
        || !agent_dir
            .symlink_metadata()
            .is_ok_and(|dir| crate::native_ownership::assert_private(&dir, uid, true).is_ok())
    {
        return false;
    }
    let (Ok(agent), Ok(file)) = (agent_dir.canonicalize(), path.canonicalize()) else {
        return false;
    };
    // A symlink or hard link inside the directory must not exempt a writable external file.
    file.starts_with(agent)
        && file
            .metadata()
            .is_ok_and(|meta| (meta.dev(), meta.ino()) == (opened.dev(), opened.ino()))
}

pub fn load_host_config(
    agent_dir: &Path,
    explicit: Option<&Path>,
    packaged: Option<&Path>,
) -> Result<LoadedHostConfig> {
    let agent = agent_dir.join("host.json");
    let (path, kind) = if let Some(p) = explicit {
        if !p.is_absolute() {
            return Err(Error::new(
                "unsafe_host_config",
                "Explicit host configuration must use an absolute path.",
            ));
        }
        (p, "explicit")
    } else {
        match fs::symlink_metadata(&agent) {
            Ok(_) => (agent.as_path(), "agent-directory"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let default = packaged.filter(|p| p.is_absolute()).ok_or_else(|| Error::new(
                    "host_config_missing", "No host.json exists and the managing package supplied no default configuration."))?;
                (default, "packaged-default")
            }
            Err(e) => return Err(unavailable_config_file(&agent, e)),
        }
    };
    let mut f = File::open(path).map_err(|error| unavailable_config_file(path, error))?;
    let metadata = f.metadata()?;
    if !metadata.is_file() {
        return Err(Error::new(
            "unsafe_host_config",
            format!("host.json must be a regular file: {}.", path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o022 != 0
            && !is_private_agent_file(agent_dir, path, &metadata)
        {
            return Err(Error::new(
                "unsafe_host_config",
                format!(
                    "host.json outside the private agent directory must not be group or world writable: {}.",
                    path.display()
                ),
            ));
        }
    }
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    let text =
        std::str::from_utf8(&bytes).map_err(|_| invalid("host.json must be valid UTF-8."))?;
    let raw = felan_json::parse(text).map_err(|_| invalid("host.json is not valid JSON."))?;
    let config = HostConfig::parse(&raw)?;
    Ok(LoadedHostConfig {
        digest: digest(config.value()),
        config,
        path: path.to_owned(),
        kind,
    })
}
#[derive(Clone, Debug)]
pub struct HostManager {
    pub package: String,
    pub version: String,
    pub default_config: Option<&'static str>,
    pub exports: IndexMap<String, String>,
    pub reported_digest: ReportedDigest,
    pub reported_config_digest: ReportedDigest,
}
/// The provider digest a launcher's clients expect (ADR-023). The daemon reports it while the
/// configuration loaded at launch is current, so a later configuration change still shows.
#[derive(Clone, Debug, Default)]
pub struct ReportedDigest {
    expected: Option<String>,
    at_launch: std::sync::Arc<std::sync::OnceLock<String>>,
}
impl ReportedDigest {
    pub fn new(expected: Option<String>) -> Self {
        Self {
            expected,
            at_launch: Default::default(),
        }
    }
    fn apply(&self, computed: String) -> String {
        match &self.expected {
            Some(expected) if *self.at_launch.get_or_init(|| computed.clone()) == computed => {
                expected.clone()
            }
            _ => computed,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostComposition {
    pub manager_package: String,
    pub manager_version: String,
    pub provider_digest: String,
    pub config_digest: String,
}
impl HostManager {
    pub(crate) fn load(&self, agent: &Path, explicit: Option<&Path>) -> Result<HostConfig> {
        match load_host_config(agent, explicit, None) {
            Ok(loaded) => Ok(loaded.config),
            Err(e) if e.code == "host_config_missing" && self.default_config.is_some() => {
                let raw = felan_json::parse(self.default_config.unwrap())
                    .map_err(|_| invalid("Built-in host configuration is not valid JSON."))?;
                HostConfig::parse(&raw)
            }
            Err(e) => Err(e),
        }
    }
    pub fn resolve(&self, config: &HostConfig) -> Result<HostComposition> {
        if !valid_package_specifier(&self.package)
            || !(1..=128).contains(&self.version.encode_utf16().count())
        {
            return Err(Error::new(
                "invalid_manager",
                "Managing package identity is invalid.",
            ));
        }
        let mut resolved = IndexMap::new();
        for row in config.services() {
            let spec = row["use"].as_str().unwrap();
            if resolved.contains_key(spec) {
                continue;
            }
            let export = self.exports.get(spec).ok_or_else(|| {
                Error::new(
                    "provider_unavailable",
                    format!("Configured provider {spec} is not compiled into this host."),
                )
            })?;
            resolved.insert(spec, export);
        }
        // localeCompare uses these primary weights for the ASCII punctuation permitted in a package export.
        fn weight(c: u8) -> u8 {
            b"_-.@/~"
                .iter()
                .position(|p| *p == c)
                .map_or_else(|| c.to_ascii_lowercase(), |p| p as u8)
        }
        resolved.sort_by(|a, _, b, _| {
            a.bytes()
                .map(weight)
                .cmp(b.bytes().map(weight))
                .then_with(|| b.cmp(a))
        });
        let codes: Vec<_> = resolved.into_iter().collect();
        let manager = [&self.package, &self.version];
        Ok(HostComposition {
            manager_package: self.package.clone(),
            manager_version: self.version.clone(),
            config_digest: self.reported_config_digest.apply(digest(
                &json!({"manager":manager,"config":config.value(),"providers":codes}),
            )),
            provider_digest: self.reported_digest.apply(digest(
                &json!({"manager":manager,"services":config.services(),"providers":codes}),
            )),
        })
    }
}
