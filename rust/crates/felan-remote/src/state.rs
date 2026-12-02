use crate::{Error, Result};
use felan_store::{ControlDatabase, MAX_SAFE};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub(crate) fn uuid(id: &str) -> Result<String> {
    if id.len() == 36
        && let Ok(v) = Uuid::parse_str(id)
        && id.eq_ignore_ascii_case(&v.hyphenated().to_string())
    {
        Ok(id.to_ascii_lowercase())
    } else {
        Err(Error::new(
            "invalid_request",
            "Invalid remote session UUID.",
        ))
    }
}
pub struct RemoteStore<'a> {
    db: &'a ControlDatabase,
}
impl<'a> RemoteStore<'a> {
    pub fn new(db: &'a ControlDatabase) -> Result<Self> {
        let s = Self { db };
        s.settings()?;
        Ok(s)
    }
    fn put(&self, kind: &str, id: &str, value: &Value) -> Result<()> {
        let key = if kind == "session" {
            "record"
        } else {
            "settings"
        };
        let data = felan_json::to_string(&json!({"version":1,(key):value}));
        Ok(self.db.transaction(|db| db.put_record(kind, id, &data))?)
    }
    fn get(
        &self,
        kind: &str,
        id: &str,
        key: &str,
        validate: fn(&Value) -> Result<()>,
    ) -> Result<Option<Value>> {
        let Some(raw) = self.db.record(kind, id)? else {
            return Ok(None);
        };
        if raw.len() <= 2 * 1024 * 1024
            && let Ok(mut wrapper) = felan_json::parse(&raw)
            && keys(&wrapper, &["version", key])
            && wrapper["version"].as_f64() == Some(1.0)
            && validate(&wrapper[key]).is_ok()
        {
            return Ok(Some(wrapper[key].take()));
        }
        self.db.transaction(|db| {
            db.put_record(
                "quarantine",
                &format!("{kind}:{id}:{}", Uuid::new_v4()),
                &raw,
            )?;
            db.delete_record(kind, id)
        })?;
        Ok(None)
    }
    pub fn settings(&self) -> Result<Value> {
        if let Some(r) = self.get("settings", "settings", "settings", validate_settings)? {
            return Ok(r);
        }
        let r = json!({"installId":Uuid::new_v4().to_string(),"share":"on-request","projects":[]});
        self.put("settings", "settings", &r)?;
        Ok(r)
    }
    pub fn configure(&self, patch: &Value) -> Result<Value> {
        let mut r = self.settings()?;
        for (k, v) in patch
            .as_object()
            .ok_or_else(|| Error::msg("Invalid settings."))?
        {
            if !matches!(k.as_str(), "share" | "appliedShare" | "projects" | "apiUrl") {
                return Err(Error::new("invalid_request", "Invalid settings."));
            }
            r[k] = v.clone();
        }
        validate_settings(&r)?;
        if patch.get("projects").is_some() {
            for project in r["projects"].as_array_mut().unwrap() {
                let path = canonical_project(Path::new(project["path"].as_str().unwrap()))?;
                project["path"] = json!(path);
            }
        }
        validate_settings(&r)?;
        self.put("settings", "settings", &r)?;
        Ok(r)
    }
    pub fn session(&self, id: &str) -> Result<Option<Value>> {
        self.get("session", &uuid(id)?, "record", validate_session)
    }
    pub fn add_project(&self, path: &Path, name: Option<&str>) -> Result<Value> {
        let path = canonical_project(path)?;
        let mut r = self.settings()?;
        let projects = r["projects"].as_array_mut().ok_or_else(invalid_settings)?;
        if let Some(project) = projects
            .iter()
            .find(|p| p["path"].as_str().is_some_and(|s| Path::new(s) == path))
        {
            return Ok(project.clone());
        }
        let name = name.unwrap_or_else(|| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_str()
                .unwrap_or_default()
        });
        let project = json!({"id":Uuid::new_v4().to_string(),"name":name,"path":path});
        projects.push(project.clone());
        self.configure(&json!({"projects":projects}))?;
        Ok(project)
    }
    pub fn remove_project(&self, id: &str) -> Result<()> {
        let mut r = self.settings()?;
        let projects = r["projects"].as_array_mut().ok_or_else(invalid_settings)?;
        projects.retain(|p| p["id"] != id);
        self.configure(&json!({"projects":projects}))?;
        Ok(())
    }
    pub fn set_session(&self, id: &str, r: &Value) -> Result<()> {
        validate_session(r)?;
        self.put("session", &uuid(id)?, r)
    }
    pub fn sessions(&self) -> Result<Vec<String>> {
        Ok(self
            .db
            .records("session")?
            .into_iter()
            .filter_map(|(id, _)| uuid(&id).ok())
            .collect())
    }
    pub fn remove_session(&self, id: &str) -> Result<()> {
        let id = uuid(id)?;
        Ok(self.db.transaction(|db| db.delete_record("session", &id))?)
    }
}
fn keys(r: &Value, allowed: &[&str]) -> bool {
    r.as_object()
        .is_some_and(|fields| fields.keys().all(|k| allowed.contains(&k.as_str())))
}
fn canonical_project(path: &Path) -> Result<PathBuf> {
    let invalid = || {
        Error::new(
            "invalid_request",
            "Remote project path must name an existing directory and its name must be 1–256 bytes.",
        )
    };
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(invalid());
    }
    let path = path.canonicalize().map_err(|e| {
        if matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        ) {
            invalid()
        } else {
            e.into()
        }
    })?;
    if !path.metadata()?.is_dir() || path.to_str().is_none() {
        return Err(invalid());
    }
    Ok(path)
}
fn validate_session(r: &Value) -> Result<()> {
    let valid = keys(
        r,
        &[
            "shared",
            "explicit",
            "origin",
            "backfilled",
            "unsharedPending",
            "sharedPending",
            "stateRecorded",
            "uploadAttempted",
            "skippedChanges",
            "terminal",
            "hostId",
            "indexedHostId",
        ],
    ) && r
        .get("skippedChanges")
        .is_none_or(|n| n.as_i64().is_some_and(|n| (0..=MAX_SAFE).contains(&n)))
        && ["shared", "backfilled", "unsharedPending"]
            .iter()
            .all(|k| r[k].is_boolean())
        && [
            "explicit",
            "sharedPending",
            "stateRecorded",
            "uploadAttempted",
        ]
        .iter()
        .all(|k| r.get(k).is_none_or(Value::is_boolean))
        && matches!(r["origin"].as_str(), Some("local" | "web"))
        && r.get("terminal")
            .is_none_or(|t| matches!(t.as_str(), Some("deleted" | "forbidden")))
        && ["hostId", "indexedHostId"].iter().all(|k| {
            r.get(k)
                .is_none_or(|v| v.as_str().is_some_and(|s| uuid(s).is_ok()))
        });
    if valid {
        Ok(())
    } else {
        Err(Error::new(
            "storage_failure",
            "Invalid remote session record.",
        ))
    }
}
fn invalid_settings() -> Error {
    Error::new("invalid_request", "Invalid remote settings.")
}
fn validate_settings(r: &Value) -> Result<()> {
    let err = invalid_settings;
    if !keys(
        r,
        &["installId", "share", "appliedShare", "projects", "apiUrl"],
    ) || r
        .get("appliedShare")
        .is_some_and(|v| !matches!(v.as_str(), Some("all" | "on-request")))
    {
        return Err(err());
    }
    uuid(r["installId"].as_str().ok_or_else(err)?)?;
    if !matches!(r["share"].as_str(), Some("all" | "on-request")) {
        return Err(err());
    }
    if let Some(url) = r.get("apiUrl") {
        let raw = url
            .as_str()
            .filter(|s| (1..=2048).contains(&s.len()) && !s.contains('\0'))
            .ok_or_else(err)?;
        let url = url::Url::parse(raw).map_err(|_| err())?;
        if !matches!(url.scheme(), "https" | "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(err());
        }
    }
    let mut paths = HashSet::new();
    let mut ids = HashSet::new();
    let projects = r["projects"].as_array().ok_or_else(err)?;
    if projects.len() > 256 {
        return Err(err());
    }
    for p in projects {
        if !keys(p, &["id", "path", "name"]) {
            return Err(err());
        }
        felan_protocol::parse_named("HostProjectSchema", p)?;
        let path = Path::new(p["path"].as_str().ok_or_else(err)?);
        if !path.is_absolute()
            || path.components().collect::<PathBuf>().as_os_str() != path.as_os_str()
            || path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            || !paths.insert(path)
            || !ids.insert(p["id"].as_str().ok_or_else(err)?)
        {
            return Err(err());
        }
    }
    Ok(())
}
