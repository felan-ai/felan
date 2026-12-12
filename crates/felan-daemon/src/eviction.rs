use crate::{
    Error, Result,
    lifecycle::now,
    registry::{Entry, Registry},
};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, atomic::Ordering},
};

/// How many sessions stay loaded without a client before the one detached longest ago is evicted.
///
/// The original keeps every such session for 60 s. A client that opens sessions quickly then has all of the
/// last minute loaded at once, at about 20 MiB for a transcript of 1 MiB.
const DETACHED_LIMIT: usize = 8;
const DETACHED_IDLE_MS: u64 = 60_000;

fn open_evicted(row: &Value) -> bool {
    row["state"] == "open" && row["residency"] == "evicted" && row.get("deletedAt").is_none()
}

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
    pub(crate) async fn evict_idle(self: &Arc<Self>) -> Result<()> {
        self.evict_idle_at(now).await
    }

    /// At a drain the original settles the interrupted run of every session it still has loaded. The limit
    /// evicted these sessions before the original would have, so their rows get the same transition here.
    pub(crate) async fn settle_early_evictions(&self, at: u64) -> Result<()> {
        let _opening = self.opening.lock().await;
        let mut store = self.input.store.lock().unwrap();
        let mut entries = self.entries.lock().unwrap();
        for (id, detached) in &entries.early_evictions {
            if at.saturating_sub(*detached) < DETACHED_IDLE_MS
                && let Some(row) = store.find_session_metadata(id)?
                && open_evicted(&row)
                && row["run"]["state"] == "interrupted"
                && row["run"]["id"].is_string()
            {
                store.transition_session_for_safety(id, "idle")?;
            }
        }
        entries.early_evictions.clear();
        Ok(())
    }

    pub(crate) async fn evict_idle_at(self: &Arc<Self>, clock: impl FnOnce() -> u64) -> Result<()> {
        self.evict_detached(clock, true).await
    }

    pub(crate) async fn evict_excess_detached(self: &Arc<Self>) -> Result<()> {
        self.evict_detached(now, false).await
    }

    async fn evict_detached(
        self: &Arc<Self>,
        clock: impl FnOnce() -> u64,
        expire_idle: bool,
    ) -> Result<()> {
        // A detach must not wait for a session that is being opened when nothing can be over the limit.
        if !expire_idle && self.residents().len() <= DETACHED_LIMIT {
            return Ok(());
        }
        let _opening = self.opening.lock().await;
        let residents = self.residents();
        let at = clock();
        let rows = {
            let s = self.input.store.lock().unwrap();
            if expire_idle {
                s.snapshot()?.sessions
            } else {
                let roots: HashSet<_> = residents
                    .iter()
                    .map(|(_, entry)| entry.process_runtime.root_session())
                    .collect();
                s.session_rows_for_roots(roots)?
            }
        };
        if expire_idle {
            let mut entries = self.entries.lock().unwrap();
            let early = &mut entries.early_evictions;
            early.retain(|_, detached| at.saturating_sub(*detached) < DETACHED_IDLE_MS);
            if !early.is_empty() {
                for row in rows.iter().filter(|row| !open_evicted(row)) {
                    early.swap_remove(row["id"].as_str().unwrap());
                }
            }
        }
        let mut warm_children = HashSet::new();
        for (id, entry) in &residents {
            let root = entry.process_runtime.root_session();
            if root != id {
                warm_children.insert(root);
            }
        }
        if self.session_threads.is_some() {
            let warm_children = warm_children.into_iter().map(str::to_owned).collect();
            return self
                .evict_detached_on_owners(residents, rows, warm_children, at, expire_idle)
                .await;
        }
        let mut eligible = Vec::new();
        for (id, entry) in &residents {
            if self
                .idle_candidate(id, entry, &rows, &warm_children)?
                .is_some()
            {
                eligible.push((entry.last_detached.load(Ordering::Acquire), id, entry));
            }
        }
        let excess = eligible.len().saturating_sub(DETACHED_LIMIT);
        eligible.sort_unstable_by_key(|(at, id, _)| (*at, *id));
        for (index, (detached, id, entry)) in eligible.into_iter().enumerate() {
            let expired = at.saturating_sub(detached) >= DETACHED_IDLE_MS;
            if index >= excess && !(expire_idle && expired) {
                break;
            }
            // Closing a session can yield, so check the other eviction rules again before closing the next one.
            if let Some(discard) = self.idle_candidate(id, entry, &rows, &warm_children)? {
                self.evict_candidate(id, entry, discard).await?;
                if !discard && !expired {
                    self.entries
                        .lock()
                        .unwrap()
                        .early_evictions
                        .insert(id.clone(), detached);
                }
            }
        }
        Ok(())
    }

    async fn evict_detached_on_owners(
        self: &Arc<Self>,
        residents: Vec<(String, Arc<Entry>)>,
        rows: Vec<Arc<Value>>,
        warm_children: HashSet<String>,
        at: u64,
        expire_idle: bool,
    ) -> Result<()> {
        let rows = Arc::new(rows);
        let warm_children = Arc::new(warm_children);
        let mut eligible = Vec::new();
        for (id, entry) in residents {
            let rows = rows.clone();
            let warm_children = Arc::clone(&warm_children);
            let observed = entry.clone();
            if let Some(detached) = self
                .on_owner(&id, |r, id| async move {
                    if !r.entry(&id).is_ok_and(|e| Arc::ptr_eq(&e, &entry)) {
                        return Ok(None);
                    }
                    Ok(r.idle_candidate(&id, &entry, &rows, &warm_children)?
                        .map(|_| entry.last_detached.load(Ordering::Acquire)))
                })
                .await?
            {
                eligible.push((detached, id, observed));
            }
        }

        let mut excess = eligible.len().saturating_sub(DETACHED_LIMIT);
        eligible.sort_unstable_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        for (detached, id, observed) in eligible {
            let expired = at.saturating_sub(detached) >= DETACHED_IDLE_MS;
            if excess == 0 && !(expire_idle && expired) {
                break;
            }
            let warm_children = Arc::clone(&warm_children);
            let evicted = self
                .on_owner(&id, |r, id| async move {
                    let Ok(entry) = r.entry(&id) else {
                        return Ok(None);
                    };
                    if !Arc::ptr_eq(&entry, &observed)
                        || entry.last_detached.load(Ordering::Acquire) != detached
                    {
                        return Ok(None);
                    }
                    let rows = r
                        .input
                        .store
                        .lock()
                        .unwrap()
                        .session_rows_for_roots([entry.process_runtime.root_session()])?;
                    let Some(discard) = r.idle_candidate(&id, &entry, &rows, &warm_children)?
                    else {
                        return Ok(None);
                    };
                    entry.closing.store(true, Ordering::Release);
                    r.evict_candidate(&id, &entry, discard).await?;
                    Ok(Some(discard))
                })
                .await?;
            if let Some(discard) = evicted {
                excess = excess.saturating_sub(1);
                if !discard && !expired {
                    self.entries
                        .lock()
                        .unwrap()
                        .early_evictions
                        .insert(id, detached);
                }
            }
        }
        Ok(())
    }

    fn idle_candidate<T: std::borrow::Borrow<str> + Eq + std::hash::Hash>(
        &self,
        id: &str,
        e: &Entry,
        rows: &[Arc<Value>],
        warm_children: &HashSet<T>,
    ) -> Result<Option<bool>> {
        if self.draining.load(Ordering::Acquire)
            || !e.attachments.clients().is_empty()
            || e.busy.load(Ordering::Acquire)
            || e.closing.load(Ordering::Acquire)
            || e.cancelling.load(Ordering::Acquire)
            || !e.engine.is_idle()
            || warm_children.contains(id)
            || e.process_runtime.has_blocking_operations()
        {
            return Ok(None);
        }
        let (steer, follow) = e.engine.queues();
        if !steer.is_empty() || !follow.is_empty() {
            return Ok(None);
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
                || pending_executions(rows, id, root)
                || self
                    .processes
                    .blocks_eviction(&s.resources(Some(root))?, own)
            {
                return Ok(None);
            }
            let pending = if let Some(own) = own {
                s.interactions_for_session(own)?
            } else {
                s.interactions_for_root(root)?
            };
            if pending.iter().any(|v| {
                v["scope"]["kind"] == "session"
                    && v["scope"]["root"] == root
                    && own.is_none_or(|id| v["scope"]["session"] == id)
                    && v["state"] == "waiting"
            }) {
                return Ok(None);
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
        Ok(Some(discard))
    }

    async fn evict_candidate(&self, id: &str, e: &Entry, discard: bool) -> Result<()> {
        let root = e.process_runtime.root_session();
        if !discard {
            e.projection.with_state(|p, _, s| {
                if s.session_metadata(id)?["draft"] == true {
                    p.materialize(s)?;
                }
                Ok(())
            })?;
        }
        if root != id {
            self.dispose_child_processes(id, root).await?;
        }
        self.close(id, false).await?;
        if discard {
            self.discard_idle_draft(id)?;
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
