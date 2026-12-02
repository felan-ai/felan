use crate::{Error, Result};
use felan_protocol::{Schema, parse_schema};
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
use url::Url;

pub const MANAGER_PACKAGE: &str = "@felan-ai/felan";
pub const MANAGER_VERSION: &str = "0.41.1";
pub const DAEMON_VERSION: &str = "0.8.11";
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
            Err(e) => return Err(e.into()),
        }
    };
    let mut f = File::open(path)
        .map_err(|_| Error::new("unsafe_host_config", "host.json path is unavailable."))?;
    let m = f.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !m.is_file() || m.permissions().mode() & 0o022 != 0 {
            return Err(Error::new(
                "unsafe_host_config",
                "host.json must be a regular file that is not group or world writable.",
            ));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        return Err(Error::new(
            "unsupported_platform",
            "Host configuration ACL checks are unavailable.",
        ));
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
pub struct ProviderExport {
    pub module_url: String,
    pub compiled_identity: String,
}
#[derive(Clone, Debug)]
pub struct HostManager {
    pub package: String,
    pub version: String,
    pub anchor: Url,
    pub packaged_default: Option<PathBuf>,
    pub exports: IndexMap<String, ProviderExport>,
    pub reported_digest: ReportedDigest,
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
    pub fn resolve(&self, config: &HostConfig) -> Result<HostComposition> {
        if !valid_package_specifier(&self.package)
            || !(1..=128).contains(&self.version.encode_utf16().count())
        {
            return Err(Error::new(
                "invalid_manager",
                "Managing package identity is invalid.",
            ));
        }
        if self.anchor.scheme() != "file" {
            return Err(Error::new(
                "invalid_manager",
                "Managing package resolution anchor must be a file URL.",
            ));
        }
        let mut resolved = IndexMap::new();
        for row in config.services() {
            let spec = row["use"].as_str().unwrap();
            if resolved.contains_key(spec) {
                continue;
            }
            let export = self.exports.get(spec).ok_or_else(|| {
                let anchor = self.anchor.to_file_path().unwrap_or_default();
                let self_package = spec.strip_prefix(&self.package).and_then(|s| s.strip_prefix('/'));
                let reason = match (self_package, anchor.parent().and_then(Path::parent)) {
                    (Some(subpath), Some(root)) => format!(r#"Package subpath './{subpath}' is not defined by "exports" in {} imported from {}"#, root.join("package.json").display(), anchor.display()),
                    _ => missing_package(spec, &self.anchor),
                };
                let reason = format!("Error: {reason}").replace(|c:char| c.is_ascii_control(), "?");
                let reason = String::from_utf16_lossy(&reason.encode_utf16().take(512).collect::<Vec<_>>());
                Error::new("provider_unavailable", format!("Configured provider {spec} is not exported by the managing installation ({reason})."))
            })?;
            if !export.module_url.starts_with("file:") {
                return Err(Error::new(
                    "provider_unavailable",
                    format!("Configured provider {spec} did not resolve to an installed file."),
                ));
            }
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
        let urls: Vec<_> = resolved.iter().map(|(s, e)| (s, &e.module_url)).collect();
        let codes: Vec<_> = resolved
            .iter()
            .map(|(s, e)| (s, &e.compiled_identity))
            .collect();
        let manager = [&self.package, &self.version];
        Ok(HostComposition {
            manager_package: self.package.clone(),
            manager_version: self.version.clone(),
            config_digest: digest(
                &json!({"manager":manager,"config":config.value(),"providers":urls}),
            ),
            provider_digest: self.reported_digest.apply(digest(
                &json!({"manager":manager,"services":config.services(),"providers":codes}),
            )),
        })
    }
}
pub(crate) fn missing_package(spec: &str, anchor: &Url) -> String {
    let name = spec
        .split('/')
        .take(if spec.starts_with('@') { 2 } else { 1 })
        .collect::<Vec<_>>()
        .join("/");
    format!(
        "Cannot find package '{name}' imported from {}",
        anchor.to_file_path().unwrap_or_default().display()
    )
}
