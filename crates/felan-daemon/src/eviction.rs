use crate::{Error, Result, lifecycle::now, registry::Registry};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, atomic::Ordering},
};

fn conversation(row: &Value) -> bool {
    row["type"] == "message"
        && matches!(
            row["message"]["role"].as_str(),
            Some("assistant" | "user" | "bashExecution")
        )
}

fn pending_executions(rows: &[Arc<Value>], id: &str, root: &str) -> bool {
    let active = |row: &Value| {
        row["root"] == root && row.get("deletedAt").is_none() && row["state"] == "open"
    };
    let mut branch = HashSet::from([id]);
    loop {
        let before = branch.len();
        for row in rows.iter().filter(|r| active(r)) {
            if let Some(parent) = row["parent"].as_str().filter(|p| branch.contains(p)) {
                let execution = &row["execution"];
                if execution.is_object()
                    && (execution.get("completedAt").is_none()
                        || parent == id && execution["completionPending"] == true)
                {
                    return true;
                }
                branch.insert(row["id"].as_str().unwrap());
            }
        }
        if branch.len() == before {
            return false;
        }
    }
}

impl Registry {
    pub(crate) async fn evict_idle(&self) -> Result<()> {
        self.evict_idle_at(now).await
    }

    pub(crate) async fn evict_idle_at(&self, clock: impl FnOnce() -> u64) -> Result<()> {
        let _opening = self.opening.lock().await;
        let at = clock();
        let rows = self.input.store.lock().unwrap().snapshot()?.sessions;
        let residents = self.residents();
        let mut warm_children = HashSet::new();
        for (id, entry) in &residents {
            let root = entry.process_runtime.root_session();
            if root != id {
                warm_children.insert(root);
            }
        }
        for (id, e) in &residents {
            let id = id.as_str();
            if self.draining.load(Ordering::Acquire) {
                break;
            }
            if at.saturating_sub(e.last_detached.load(Ordering::Acquire)) < 60_000
                || !e.attachments.clients().is_empty()
                || e.busy.load(Ordering::Acquire)
                || e.closing.load(Ordering::Acquire)
                || e.cancelling.load(Ordering::Acquire)
                || !e.engine.is_idle()
                || warm_children.contains(id)
                || e.process_runtime.has_blocking_operations()
            {
                continue;
            }
            let (steer, follow) = e.engine.queues();
            if !steer.is_empty() || !follow.is_empty() {
                continue;
            }
            let root = e.process_runtime.root_session();
            let own = (root != id).then_some(id);
            let discard = {
                let s = self.input.store.lock().unwrap();
                let m = s.session_metadata(id)?;
                if matches!(
                    m["run"]["state"].as_str(),
                    Some("running" | "waiting" | "cancelling")
                ) || m["execution"]["completionPending"] == true
                    || pending_executions(&rows, id, root)
                    || self
                        .processes
                        .blocks_eviction(&s.resources(Some(root))?, own)
                {
                    continue;
                }
                let pending = s.interactions()?;
                if pending.iter().any(|v| {
                    v["scope"]["kind"] == "session"
                        && v["scope"]["root"] == root
                        && own.is_none_or(|id| v["scope"]["session"] == id)
                        && v["state"] == "waiting"
                }) {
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
                    if s.session_metadata(id)?["draft"] == true {
                        p.materialize(s)?;
                    }
                    Ok(())
                })?;
            }
            if own.is_some() {
                self.dispose_child_processes(id, root).await?;
            }
            self.close(id, false).await?;
            if discard {
                self.discard_idle_draft(id)?;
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
