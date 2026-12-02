use crate::{
    Error, Result, admission::Command, commands::reject, registry::Registry,
    session_lifecycle::OpenTarget,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, atomic::Ordering},
};
use tokio::sync::oneshot;

impl Registry {
    pub(crate) async fn copy_session(self: &Arc<Self>, cmd: &Command, id: &str) -> Result<String> {
        let entry = self.entry(id)?;
        let row = self.input.store.lock().unwrap().session_metadata(id)?;
        let path = self
            .input
            .owner
            .assert_owns_path(Path::new(row["piPath"].as_str().unwrap()))?;
        let from = &cmd.request["params"]["from"];
        let before = if cmd.request["op"] == "fork" {
            Some(
                entry
                    .engine
                    .read_transcript(|t| {
                        let mut rows = t.entries().filter(|r| {
                            r["type"] == "message"
                                && r["message"]["role"] == "user"
                                && !crate::session_tree::text_content(&r["message"]["content"])
                                    .is_empty()
                        });
                        (if from["kind"] == "entry" {
                            rows.find(|r| r["id"] == from["entryId"])
                        } else {
                            rows.nth(from["position"].as_u64()? as usize)
                        })
                        .and_then(|r| r["id"].as_str().map(str::to_owned))
                    })
                    .ok_or_else(|| {
                        Error::new(
                            "unavailable",
                            "Fork selector does not identify a stored user message.",
                        )
                    })?,
            )
        } else {
            None
        };
        self.commit(cmd, id)?;
        self.open(
            &json!({"cwd":row["cwd"],"sessionDir":path.parent(),"profile":row["profile"]}),
            OpenTarget::Copy {
                path: &path,
                before: before.as_deref(),
            },
        )
        .await
    }
    pub(crate) async fn change_tree(
        &self,
        cmd: &Command,
        id: &str,
        response: oneshot::Receiver<()>,
    ) -> Result<()> {
        let e = self.entry(id)?;
        let params = &cmd.request["params"];
        let target = params["entryId"].as_str().unwrap();
        if !e.engine.read_transcript(|t| t.entry(target).is_some()) {
            return Err(reject("not_found"));
        }
        self.commit(cmd, id)?;
        if cmd.request["op"] == "session.branch.select" {
            if !e
                .engine
                .navigate_tree(target, params["summarize"] == true)
                .await
                .map_err(|s| Error::new("unavailable", s))?
            {
                return Err(reject("unavailable"));
            }
        } else {
            e.engine
                .context()
                .session_access
                .ok_or_else(|| reject("unavailable"))?
                .set_label(target, params["label"].as_str())
                .map_err(|s| Error::new("unavailable", s))?;
            let entry = e.clone();
            tokio::spawn(async move {
                let _ = response.await;
                for (out, _) in entry.attachments.lock().unwrap().values() {
                    out.closed.cancel();
                }
            });
        }
        e.projection.with_state(|p, v, s| p.refresh(v, s))?;
        e.flush().await
    }
    pub(crate) async fn reload(self: &Arc<Self>, cmd: &Command, id: &str) -> Result<()> {
        let row = self.input.store.lock().unwrap().session_metadata(id)?;
        if row.get("parent").is_some() {
            return Err(Error::new("unavailable", "Only root sessions can reload."));
        }
        if row["state"] != "open" {
            return Err(Error::new(
                "unavailable",
                "Session is closing, cancelling or has a pinned copy in progress.",
            ));
        }
        let entry = self.entry(id).ok();
        if !matches!(row["run"]["state"].as_str(), Some("idle" | "interrupted"))
            || entry
                .as_ref()
                .is_some_and(|e| e.busy.load(Ordering::Acquire) || !e.shells.borrow().is_empty())
        {
            return Err(Error::new(
                "busy",
                "Wait for the current run to finish before reloading.",
            ));
        }
        if let Some(e) = &entry {
            self.commit(cmd, id)?;
            self.close(id, false).await?;
            let clients = std::mem::take(&mut *e.attachments.lock().unwrap());
            let new = self.restore(id).await?;
            for (out, _) in clients.values() {
                out.closed.cancel();
            }
            *new.attachments.lock().unwrap() = clients;
        } else {
            cmd.dispatch(|| ())?;
            self.restore(id).await?;
        }
        Ok(())
    }
    pub(crate) async fn delete(&self, cmd: &Command, id: &str) -> Result<()> {
        let _opening = self.opening.lock().await;
        let rows = self.input.store.lock().unwrap().session_metadatas()?;
        let mut tree = vec![
            rows.iter()
                .find(|r| r["id"] == id)
                .ok_or_else(|| reject("not_found"))?,
        ];
        let mut i = 0;
        while i < tree.len() {
            let parent = tree[i];
            for child in rows.iter().filter(|r| r["parent"] == parent["id"]) {
                if !tree.iter().any(|r| r["id"] == child["id"]) {
                    tree.push(child);
                }
            }
            i += 1;
        }
        let owner = &self.input.owner;
        let mut paths = Vec::new();
        for row in tree.into_iter().rev() {
            let sid = row["id"].as_str().unwrap();
            if row["state"] != "closed" {
                if self.entry(sid).is_ok() {
                    self.close(sid, true).await?;
                } else {
                    self.input
                        .store
                        .lock()
                        .unwrap()
                        .transition_session_for_safety(sid, "closed")?;
                }
            }
            let path = Path::new(row["piPath"].as_str().unwrap());
            if owner.assert_owns_path(path)? != path {
                return Err(Error::new(
                    "ownership_lost",
                    "Owned file changed its canonical destination.",
                ));
            }
            paths.push(path);
        }
        cmd.assert_dispatch()?;
        self.input
            .store
            .lock()
            .unwrap()
            .mark_session_deleted(cmd.request["id"].as_str().unwrap())?;
        for path in paths {
            if owner.assert_owns_path(path)? != path {
                return Err(Error::new(
                    "ownership_lost",
                    "Owned file changed its canonical destination.",
                ));
            }
            match std::fs::remove_file(path) {
                Ok(()) => felan_store::sync_owned_directory(owner, path.parent().unwrap())?,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    }
    pub(crate) async fn import_session(
        self: &Arc<Self>,
        cmd: &Command,
        params: &Value,
    ) -> Result<String> {
        self.open(params, OpenTarget::Import(cmd)).await
    }
}
