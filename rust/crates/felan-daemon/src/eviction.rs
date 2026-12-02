use crate::{Error, Result, lifecycle::now, registry::Registry};
use serde_json::Value;
use std::{path::Path, sync::atomic::Ordering};

fn conversation(row: &Value) -> bool {
    row["type"] == "message"
        && matches!(
            row["message"]["role"].as_str(),
            Some("assistant" | "user" | "bashExecution")
        )
}
impl Registry {
    pub(crate) async fn evict_idle(&self) -> Result<()> {
        let _opening = self.opening.lock().await;
        let at = now();
        let rows = self.input.store.lock().unwrap().session_metadatas()?;
        for (id, e) in self.residents() {
            if self.draining.load(Ordering::Acquire) {
                break;
            }
            if at.saturating_sub(e.last_detached.load(Ordering::Acquire)) < 60_000
                || !e.attachments.lock().unwrap().is_empty()
                || e.busy.load(Ordering::Acquire)
            {
                continue;
            }
            let (steer, follow) = e.engine.queues();
            if !steer.is_empty() || !follow.is_empty() {
                continue;
            }
            let discard = {
                let s = self.input.store.lock().unwrap();
                let m = s.session_metadata(&id)?;
                let root = m["root"].as_str().unwrap();
                if matches!(
                    m["run"]["state"].as_str(),
                    Some("running" | "waiting" | "cancelling")
                ) || rows
                    .iter()
                    .any(|r| r["parent"] == id && self.entry(r["id"].as_str().unwrap()).is_ok())
                    || s.resources(Some(root))?
                        .iter()
                        .any(|r| matches!(r["state"].as_str(), Some("running" | "reconciling")))
                {
                    continue;
                }
                let pending = s.interactions()?;
                if pending
                    .iter()
                    .any(|v| v["scope"]["root"] == root && v["state"] == "waiting")
                {
                    continue;
                }
                m["draft"] == true
                    && !rows
                        .iter()
                        .any(|r| r["parent"] == id && r.get("deletedAt").is_none())
                    && !pending
                        .iter()
                        .any(|v| v["scope"]["session"] == id && v["state"] == "deferred")
                    && !e.engine.read_transcript(|t| t.entries().any(conversation))
            };
            if !discard {
                e.projection.with_state(|p, _, s| {
                    if s.session_metadata(&id)?["draft"] == true {
                        p.materialize(s)?;
                    }
                    Ok(())
                })?;
            }
            self.close(&id, false).await?;
            if discard {
                self.discard_idle_draft(&id)?;
            }
        }
        Ok(())
    }
    fn discard_idle_draft(&self, id: &str) -> Result<()> {
        let owner = &self.input.owner;
        let mut s = self.input.store.lock().unwrap();
        let m = s.session_metadata(id)?;
        let path = Path::new(m["piPath"].as_str().unwrap());
        if owner.assert_owns_path(path)? != path {
            return Err(Error::new(
                "ownership_lost",
                "Owned file changed its canonical destination.",
            ));
        }
        let meta = match std::fs::symlink_metadata(path) {
            Ok(m) => Some(m),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(meta) = &meta {
            crate::native_ownership::assert_owned_file(meta, owner.target().uid())?;
        }
        s.discard_draft(id)?;
        drop(s);
        if meta.is_some() {
            std::fs::remove_file(path)?;
            felan_store::sync_owned_directory(owner, path.parent().unwrap())?;
        }
        Ok(())
    }
}
