use crate::{Error, Result};
use felan_protocol::{request_timestamp, wire};
use felan_store::ControlDatabase;
use serde_json::Value;
pub struct Journal<'a> {
    db: &'a ControlDatabase,
    capacity: usize,
}
impl<'a> Journal<'a> {
    pub fn new(db: &'a ControlDatabase) -> Result<Self> {
        db.assert_current()?;
        Ok(Self { db, capacity: 4096 })
    }
    pub fn get(&self, id: &str) -> Result<Option<Value>> {
        let id = id.to_ascii_lowercase();
        request_timestamp(&id)?;
        let Some(raw) = self.db.record("command", &id)? else {
            return Ok(None);
        };
        let invalid = || {
            Error::new(
                "storage_failure",
                "Remote command journal is unreadable; refusing to replay.",
            )
        };
        let mut entry = felan_json::parse(&raw).map_err(|_| invalid())?;
        let parsed = validate(&id, &entry).map_err(|_| invalid())?;
        if entry["state"] == "dispatching" {
            entry["request"] = parsed;
        } else {
            let mut outcome = parsed;
            if outcome["outcome"] == "accepted" {
                outcome["result"] = entry["outcome"]["result"].take();
            }
            entry["outcome"] = outcome;
        }
        Ok(Some(entry))
    }
    pub fn write(&self, entry: &Value) -> Result<()> {
        let id = entry["id"].as_str().unwrap_or_default();
        request_timestamp(id)?;
        validate(id, entry)?;
        if self.get(id)?.is_none() && self.db.records("command")?.len() >= self.capacity {
            return Err(Error::new(
                "request_capacity",
                "Remote command journal is full; acknowledge completed commands first.",
            ));
        }
        let data = felan_json::to_string(entry);
        Ok(self
            .db
            .transaction(|db| db.put_record("command", &id.to_ascii_lowercase(), &data))?)
    }
    pub fn forget(&self, id: &str) -> Result<()> {
        let Some(entry) = self.get(id)? else {
            return Ok(());
        };
        if entry["state"] != "completed" {
            return Err(Error::new(
                "invalid_request",
                "An unfinished remote command cannot be forgotten.",
            ));
        }
        Ok(self
            .db
            .transaction(|db| db.delete_record("command", &id.to_ascii_lowercase()))?)
    }
}
fn validate(id: &str, entry: &Value) -> Result<Value> {
    let invalid = || Error::new("storage_failure", "Invalid remote command journal entry.");
    if entry["id"] != id
        || !entry["identity"].as_str().is_some_and(|h| {
            h.len() == 64
                && h.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        })
    {
        return Err(invalid());
    }
    match entry["state"].as_str() {
        Some("completed") => {
            let outcome = wire::parse_remote_command_outcome(&entry["outcome"])?;
            if outcome["re"] != id {
                return Err(invalid());
            }
            Ok(outcome)
        }
        Some("dispatching") => {
            if entry.get("deferred").is_some_and(|v| v != true)
                || entry.get("createdSession").is_some_and(|v| !v.is_string())
            {
                return Err(invalid());
            }
            Ok(wire::parse_client_envelope(&entry["request"])?)
        }
        _ => Err(invalid()),
    }
}
