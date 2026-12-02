use crate::{Error, Result};
use felan_store::ControlDatabase;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Component, Path},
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
        if db.record("settings", "settings")?.is_none() {
            s.put(
                "settings",
                "settings",
                &json!({"installId":Uuid::new_v4().to_string(),"share":"on-request","projects":[]}),
            )?;
        }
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
    fn get(&self, kind: &str, id: &str, key: &str) -> Result<Option<Value>> {
        let Some(raw) = self.db.record(kind, id)? else {
            return Ok(None);
        };
        let invalid = || Error::new("storage_failure", "Remote record is unreadable.");
        if raw.len() > 2 * 1024 * 1024 {
            return Err(invalid());
        }
        let mut wrapper = felan_json::parse(&raw).map_err(|_| invalid())?;
        if wrapper["version"] != 1 || !wrapper[key].is_object() {
            return Err(invalid());
        }
        Ok(Some(wrapper[key].take()))
    }
    pub fn settings(&self) -> Result<Value> {
        let r = self
            .get("settings", "settings", "settings")?
            .ok_or_else(|| Error::msg("Remote settings are missing."))?;
        validate_settings(&r)?;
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
                let path = Path::new(project["path"].as_str().unwrap()).canonicalize()?;
                if !path.is_dir() {
                    return Err(Error::msg("Remote project path must be a directory."));
                }
                project["path"] = json!(path);
            }
        }
        validate_settings(&r)?;
        self.put("settings", "settings", &r)?;
        Ok(r)
    }
    pub fn session(&self, id: &str) -> Result<Option<Value>> {
        let v = self.get("session", &uuid(id)?, "record")?;
        if let Some(r) = &v {
            validate_session(r)?;
        }
        Ok(v)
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
fn validate_session(r: &Value) -> Result<()> {
    let valid = ["shared", "backfilled", "unsharedPending"]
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
fn validate_settings(r: &Value) -> Result<()> {
    let err = || Error::new("invalid_request", "Invalid remote settings.");
    uuid(r["installId"].as_str().ok_or_else(err)?)?;
    if !matches!(r["share"].as_str(), Some("all" | "on-request")) {
        return Err(err());
    }
    if let Some(url) = r.get("apiUrl") {
        crate::token::endpoint(url.as_str().ok_or_else(err)?)?;
    }
    let mut paths = HashSet::new();
    let mut ids = HashSet::new();
    let projects = r["projects"].as_array().ok_or_else(err)?;
    if projects.len() > 256 {
        return Err(err());
    }
    for p in projects {
        felan_protocol::parse_named("HostProjectSchema", p)?;
        let path = Path::new(p["path"].as_str().ok_or_else(err)?);
        if !path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
            || !paths.insert(path)
            || !ids.insert(p["id"].as_str().ok_or_else(err)?)
        {
            return Err(err());
        }
    }
    Ok(())
}
