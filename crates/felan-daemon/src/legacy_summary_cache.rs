use crate::{Error, Result, ownership::DaemonOwnership};
use felan_runtime::CancellationToken;
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::LazyLock,
};

const MAX_ENTRIES: usize = 2048;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Cache {
    entries: IndexMap<String, Value>,
    loaded: bool,
    dirty: bool,
}

impl Cache {
    pub(super) fn get(
        &mut self,
        owner: &DaemonOwnership,
        path: &Path,
        version: &str,
        id: &str,
    ) -> Option<(String, String)> {
        self.load(owner);
        let entry = self.entries.get(&key(path))?;
        if entry["version"] != version || entry["id"] != id {
            return None;
        }
        Some((
            entry["summary"]["title"].as_str()?.into(),
            entry["summary"]["preview"].as_str()?.into(),
        ))
    }

    pub(super) fn set(
        &mut self,
        path: &Path,
        version: &str,
        id: &str,
        (title, preview): &(String, String),
    ) {
        let key = key(path);
        self.entries.shift_remove(&key);
        self.entries.insert(
            key.clone(),
            json!({"key":key,"version":version,"id":id,"summary":{"title":title,"preview":preview}}),
        );
        if self.entries.len() > MAX_ENTRIES {
            self.entries.shift_remove_index(0);
        }
        self.dirty = true;
    }

    fn load(&mut self, owner: &DaemonOwnership) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(mut value) = read(owner).ok().flatten() else {
            return;
        };
        if value["format"].as_f64() != Some(1.0)
            || value["namespace"] != owner.target().namespace_id()
            || value["agentDir"].as_str() != owner.target().agent_dir().to_str()
        {
            return;
        }
        let Value::Array(entries) = value["entries"].take() else {
            return;
        };
        if entries.len() > MAX_ENTRIES || !entries.iter().all(valid_entry) {
            return;
        }
        for entry in entries {
            if let Some(key) = entry["key"].as_str() {
                self.entries.insert(key.into(), entry);
            }
        }
    }

    pub(super) fn save(&mut self, owner: &DaemonOwnership, signal: &CancellationToken) {
        if !self.dirty || signal.is_cancelled() {
            return;
        }
        let data = felan_json::to_string(
            &json!({"format":1,"namespace":owner.target().namespace_id(),
            "agentDir":owner.target().agent_dir(),"entries":self.entries.values().collect::<Vec<_>>()}),
        );
        if data.len() > MAX_BYTES {
            return;
        }
        let path = cache_path(owner);
        let temporary = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4()));
        let mut created = false;
        let mut replace = || -> Result<()> {
            check_path(owner, &path)?;
            check_path(owner, &temporary)?;
            if signal.is_cancelled() {
                return Err(cancelled());
            }
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(nix::libc::O_NOFOLLOW)
                .mode(0o600)
                .open(&temporary)?;
            created = true;
            file.write_all(data.as_bytes())?;
            drop(file);
            check_path(owner, &path)?;
            check_path(owner, &temporary)?;
            if signal.is_cancelled() {
                return Err(cancelled());
            }
            fs::rename(&temporary, &path)?;
            Ok(())
        };
        if replace().is_ok() {
            self.dirty = false;
        } else if created
            && check_path(owner, &path).is_ok()
            && check_path(owner, &temporary).is_ok()
        {
            let _ = fs::remove_file(temporary);
        }
    }
}

fn cache_path(owner: &DaemonOwnership) -> PathBuf {
    owner
        .target()
        .agent_dir()
        .join("legacy-session-summaries.json")
}

fn check_path(owner: &DaemonOwnership, path: &Path) -> Result<()> {
    if owner.assert_owns_path(path)? != path {
        return Err(Error::new("unsafe_path", "Redirected legacy summary cache"));
    }
    Ok(())
}

fn cancelled() -> Error {
    Error::new("unavailable", "Operation cancelled.")
}

fn read(owner: &DaemonOwnership) -> Result<Option<Value>> {
    let path = cache_path(owner);
    check_path(owner, &path)?;
    let file: File = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(&path)?;
    let meta = file.metadata()?;
    crate::native_ownership::assert_private(&meta, owner.target().uid(), false)?;
    if meta.len() > MAX_BYTES as u64 {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(meta.len() + 1).read_to_end(&mut bytes)?;
    check_path(owner, &path)?;
    Ok((bytes.len() <= MAX_BYTES)
        .then(|| felan_json::parse(&String::from_utf8_lossy(&bytes)).ok())
        .flatten())
}

fn key(path: &Path) -> String {
    hex::encode(Sha256::digest(path.to_string_lossy().as_bytes()))
}

pub(super) fn file_version(meta: &Metadata) -> String {
    let milliseconds = meta.mtime() as f64 * 1000.0 + meta.mtime_nsec() as f64 / 1e6;
    let milliseconds = felan_json::to_string(&json!(milliseconds));
    format!(
        "{}:{}:{}:{milliseconds}",
        meta.dev(),
        meta.ino(),
        meta.len()
    )
}

fn valid_entry(entry: &Value) -> bool {
    static CONTROLS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").unwrap());
    let valid_snippet = |value: &Value| {
        value.as_str().is_some_and(|s| {
            s.encode_utf16().count() <= 240 && s.chars().count() <= 120 && !CONTROLS.is_match(s)
        })
    };
    entry["key"].as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) && entry["version"].as_str().is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 200
            && s.bytes()
                .all(|b| b.is_ascii_digit() || b == b'.' || b == b':')
    }) && entry["id"]
        .as_str()
        .is_some_and(|s| s.len() <= 128 && felan_session::assert_valid_session_id(s).is_ok())
        && valid_snippet(&entry["summary"]["title"])
        && valid_snippet(&entry["summary"]["preview"])
}
