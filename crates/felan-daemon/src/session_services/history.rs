use crate::{
    Error, Result,
    registry::Registry,
    session_history::{HistoryReader, SessionHistoryBackend},
};
use async_trait::async_trait;
use felan_extension::services::{
    HistoryScope, SessionError, SessionErrorCode as Code, SessionRef, SessionResult,
};
use felan_models::CancellationToken;
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::{Arc, Weak},
};

struct Reader {
    registry: Weak<Registry>,
    session: Option<String>,
    project: Option<String>,
}
fn unavailable() -> SessionError {
    SessionError::new(Code::Unavailable, None)
}
fn inaccessible() -> SessionError {
    SessionError::new(Code::Inaccessible, None)
}
impl Reader {
    fn registry(&self) -> SessionResult<Arc<Registry>> {
        let registry = self.registry.upgrade().ok_or_else(unavailable)?;
        registry.check().map_err(|_| unavailable())?;
        registry
            .input
            .owner
            .assert_current()
            .map_err(|_| unavailable())?;
        if let Some(id) = &self.session {
            registry.entry(id).map_err(|_| unavailable())?;
        }
        Ok(registry)
    }
    fn source(&self, registry: &Registry, row: Value) -> Option<Value> {
        if row.get("deletedAt").is_some()
            || row["draft"] == true
            || self.project.as_ref().is_some_and(|cwd| row["cwd"] != *cwd)
        {
            return None;
        }
        let id = row["id"].as_str()?;
        let path = Path::new(row["piPath"].as_str()?);
        let mut v = json!({"key":path,"sessionId":id,"id":id,"root":row["root"],"cwd":row["cwd"],"title":row["title"],"updatedAt":row["updatedAt"],"state":row["state"]});
        if let Some(parent) = row.get("parent") {
            v["parent"] = parent.clone()
        }
        if registry.entry(id).is_ok() {
            v["growing"] = true.into()
        }
        if let Some(m) = registry
            .input
            .owner
            .assert_owns_path(path)
            .ok()
            .and_then(|p| p.metadata().ok())
            .filter(|m| m.is_file())
        {
            v["bytes"] = json!(m.len());
            v["updatedAt"] = json!(
                row["updatedAt"].as_u64().unwrap_or_default().max(
                    m.modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |t| t.as_millis() as u64)
                )
            );
            if m.len() > felan_extension::services::history_limits::FILE_BYTES as u64 {
                v["diagnostic"] = "oversize".into()
            }
        } else {
            v["diagnostic"] = "inaccessible".into()
        }
        Some(v)
    }
}
#[async_trait]
impl HistoryReader for Reader {
    fn list_scope(&self, scope: HistoryScope) -> HistoryScope {
        if self.session.is_none() {
            HistoryScope::Visible
        } else {
            scope
        }
    }
    fn generation(&self) -> String {
        let Ok(r) = self.registry() else {
            return String::new();
        };
        let Ok(rows) = r.input.store.lock().unwrap().session_metadatas() else {
            return String::new();
        };
        felan_json::to_string(&json!(
            rows.iter()
                .filter(|v| v.get("deletedAt").is_none() && v["draft"] != true)
                .map(|v| json!([
                    v["id"],
                    v["revision"],
                    v["piPath"],
                    v["id"].as_str().is_some_and(|id| r.entry(id).is_ok())
                ]))
                .collect::<Vec<_>>()
        ))
    }
    async fn inventory(&self, _: Option<&CancellationToken>) -> SessionResult<Vec<Value>> {
        let r = self.registry()?;
        let rows = r
            .input
            .store
            .lock()
            .unwrap()
            .session_metadatas()
            .map_err(|_| inaccessible())?;
        Ok(rows
            .into_iter()
            .filter_map(|row| self.source(&r, row))
            .collect())
    }
    async fn refresh(
        &self,
        source: &Value,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Option<Value>> {
        let r = self.registry()?;
        let row = r
            .input
            .store
            .lock()
            .unwrap()
            .find_session_metadata(source["sessionId"].as_str().ok_or_else(inaccessible)?)
            .map_err(|_| inaccessible())?;
        Ok(row
            .and_then(|row| self.source(&r, row))
            .filter(|s| s["key"] == source["key"]))
    }
    async fn read(
        &self,
        source: &Value,
        max: usize,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Vec<u8>> {
        let r = self.registry()?;
        let src = self
            .refresh(source, signal)
            .await?
            .ok_or_else(inaccessible)?;
        let path = r
            .input
            .owner
            .assert_owns_path(Path::new(src["key"].as_str().ok_or_else(inaccessible)?))
            .map_err(|_| inaccessible())?;
        let signal = signal.cloned().unwrap_or_default();
        tokio::task::spawn_blocking(move || {
            let guard = felan_store::guard_owned_paths(&r.input.owner, &[&path])
                .map_err(|_| inaccessible())?;
            let mut file = OpenOptions::new()
                .read(true)
                .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
                .open(path)
                .map_err(|_| inaccessible())?;
            let before = file.metadata().map_err(|_| inaccessible())?;
            crate::native_ownership::assert_owned_file(&before, r.input.owner.target().uid())
                .map_err(|_| inaccessible())?;
            if before.len() > max as u64 {
                return Err(SessionError::new(Code::Oversize, None));
            }
            let mut out = Vec::with_capacity(before.len() as usize);
            let mut chunk = [0; 65536];
            while out.len() <= before.len() as usize {
                if signal.is_cancelled() {
                    return Err(unavailable());
                }
                let size = file.read(&mut chunk).map_err(|_| inaccessible())?;
                if size == 0 {
                    break;
                }
                out.extend_from_slice(&chunk[..size]);
            }
            let after = file.metadata().map_err(|_| inaccessible())?;
            let identity = |m: &std::fs::Metadata| {
                (
                    m.dev(),
                    m.ino(),
                    m.len(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.ctime(),
                    m.ctime_nsec(),
                )
            };
            if out.len() as u64 != before.len() || identity(&before) != identity(&after) {
                return Err(SessionError::new(Code::Stale, None));
            }
            guard().map_err(|_| inaccessible())?;
            Ok(out)
        })
        .await
        .map_err(|_| unavailable())?
    }
}
pub(super) fn backend(
    registry: &Arc<Registry>,
    identity: SessionRef,
    cwd: &Path,
) -> Result<Arc<SessionHistoryBackend>> {
    let id = identity.id.clone();
    SessionHistoryBackend::new(
        identity,
        cwd.to_string_lossy().into(),
        Arc::new(Reader {
            registry: Arc::downgrade(registry),
            session: Some(id),
            project: None,
        }),
    )
    .map(Arc::new)
    .map_err(|e| Error::new("unavailable", e.message))
}

pub(crate) fn host_backend(
    registry: &Arc<Registry>,
    project: Option<String>,
) -> SessionResult<Arc<SessionHistoryBackend>> {
    SessionHistoryBackend::new(
        SessionRef {
            id: "host-maintenance".into(),
            root: "host-maintenance".into(),
            parent: None,
        },
        project.clone().unwrap_or_default(),
        Arc::new(Reader {
            registry: Arc::downgrade(registry),
            session: None,
            project,
        }),
    )
    .map(Arc::new)
}
