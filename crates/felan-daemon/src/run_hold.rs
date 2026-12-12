use crate::{Error, Result, commands::reject, registry::Registry};
use felan_engine::StepState;
use felan_models::CancellationToken;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::Ordering};

impl Registry {
    pub(crate) async fn hold_steps(&self, signal: CancellationToken) -> Result<u64> {
        let entries = self.residents();
        let mut waiting = Vec::new();
        for (id, e) in &entries {
            if e.busy.load(Ordering::Acquire) {
                waiting.push((id, e, e.engine.step_hold.request(), e.run_done.subscribe()));
            }
        }
        let mut records = Vec::new();
        let result = async {
            for (id, e, mut hold, mut done) in waiting {
                tokio::select! { biased;
                    _ = signal.cancelled() => return Err(reject("busy")),
                    r = done.wait_for(|done| *done) => {
                        r.map_err(|_| reject("unavailable"))?;
                        continue;
                    }
                    r = hold.wait_for(|s| *s == StepState::Parked) => {
                        r.map_err(|_| reject("unavailable"))?;
                    }
                }
                let turns = self.held_execution_turns(id);
                let record = e.projection.with_state(|p, v, s| {
                    let row = s.session_metadata(id)?;
                    let old_run = &row["run"];
                    let run_id = old_run["id"].as_str().ok_or_else(|| reject("busy"))?;
                    let queue = p.held_input().ok_or_else(|| reject("busy"))?;
                    let leaf = v.leaf.as_deref().ok_or_else(|| reject("busy"))?;
                    let mut run = json!({"id":run_id});
                    for key in ["origin", "turnId"] {
                        if let Some(value) = old_run.get(key) {
                            run[key] = value.clone();
                        }
                    }
                    let mut record = json!({"version":1,"session":id,"root":row["root"]});
                    if let Some(parent) = row.get("parent") {
                        record["parent"] = parent.clone();
                    }
                    record["run"] = run;
                    record["leaf"] = leaf.into();
                    record["queue"] = json!(queue);
                    if let Some(turns) = turns {
                        record["turns"] = turns.into();
                    }
                    Ok(record)
                })?;
                records.push((e.clone(), record));
            }
            if signal.is_cancelled()
                || self.input.providers.busy().await
                || self.processes.live_count() != 0
            {
                return Err(reject("busy"));
            }
            let values: Vec<_> = records.iter_mut().map(|(_, r)| r.take()).collect();
            self.input.store.lock().unwrap().put_held_runs(&values)?;
            for (e, _) in &records {
                e.held.store(true, Ordering::Release);
            }
            Ok(records.len() as u64)
        }
        .await;
        for (_, e) in entries {
            if !e.held.load(Ordering::Acquire) {
                e.engine.step_hold.release();
            }
        }
        result
    }
    pub(crate) fn release_steps(&self) -> Result<()> {
        let entries = self.residents();
        let ids = entries
            .iter()
            .filter(|(_, e)| e.held.load(Ordering::Acquire))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        self.input.store.lock().unwrap().delete_held_runs(&ids)?;
        for (_, e) in entries {
            e.held.store(false, Ordering::Release);
            e.engine.step_hold.release();
        }
        Ok(())
    }
    pub(crate) async fn restore_runs(self: &Arc<Self>) -> Result<()> {
        let plan = std::mem::take(&mut *self.recovery.lock().unwrap());
        for record in plan.continue_runs {
            if self.session_threads.is_some() {
                let sid = record["session"].as_str().unwrap().to_owned();
                if let Err(err) = self
                    .on_owner(&sid, |r, _| async move {
                        r.recover_run(&record).await;
                        Ok(())
                    })
                    .await
                {
                    eprintln!(
                        "Held run could not continue: {}",
                        crate::admission::diagnostic_message(&err.message)
                    );
                }
            } else {
                self.recover_run(&record).await;
            }
        }
        for id in plan.restore_sessions {
            if self.draining.load(Ordering::Acquire) {
                break;
            }
            if let Err(err) = self.restore(&id).await {
                eprintln!(
                    "Session restore failed: {}",
                    crate::admission::diagnostic_message(&err.message)
                );
            }
        }
        Ok(())
    }

    async fn recover_run(self: &Arc<Self>, record: &Value) {
        if let Err(err) = self.restore_run_here(record).await {
            eprintln!(
                "Held run could not continue: {}",
                crate::admission::diagnostic_message(&err.message)
            );
            let sid = record["session"].as_str().unwrap();
            let run = record["run"]["id"].as_str().unwrap();
            if let Err(err) = self
                .interrupt_held_run(sid, run)
                .and_then(|()| self.abandon_held_execution(sid))
            {
                eprintln!(
                    "Held run cleanup failed: {}",
                    crate::admission::diagnostic_message(&err.message)
                );
            }
        }
    }

    fn interrupt_held_run(&self, sid: &str, held_run: &str) -> Result<()> {
        self.with_revision_store(sid, |store, entry| {
            let Some(row) = store.find_session_metadata(sid)? else {
                return Ok(());
            };
            let run = &row["run"];
            let id = if entry.is_some() {
                if !matches!(
                    run["state"].as_str(),
                    Some("running" | "waiting" | "cancelling")
                ) {
                    return Ok(());
                }
                run["id"].as_str().unwrap()
            } else {
                held_run
            };
            let commit = store.interrupt_session_run(sid, id)?;
            if let Some(entry) = entry
                && let Some(rev) = commit.revisions.get(sid)
            {
                self.publish_revisioned(entry, json!({"v":1,"session":sid,"rev":rev,"change":{"type":"run.updated","run":commit.value["run"]}}))?;
            }
            Ok(())
        })
    }
    async fn restore_run_here(self: &Arc<Self>, record: &Value) -> Result<()> {
        if self.draining.load(Ordering::Acquire) {
            return Err(reject("busy"));
        }
        let sid = record["session"].as_str().unwrap();
        let (ancestors, is_execution) = {
            let store = self.input.store.lock().unwrap();
            let mut row = store.session_metadata(sid)?;
            let is_execution = row.get("execution").is_some();
            let mut ancestors = Vec::new();
            while let Some(parent) = row["parent"].as_str() {
                ancestors.push(parent.to_owned());
                row = store.session_metadata(parent)?;
            }
            (ancestors, is_execution)
        };
        for ancestor in ancestors.iter().rev() {
            self.restore(ancestor).await?;
        }
        let e = if is_execution {
            self.restore_execution(sid).await?
        } else {
            self.restore(sid).await?
        };
        // A completion can change the transcript before recovery continues the held run.
        if !is_execution && self.delivering_execution_completion(sid)? {
            return self.interrupt_held_run(sid, record["run"]["id"].as_str().unwrap());
        }
        if !e
            .engine
            .read_transcript(|t| t.leaf_id() == record["leaf"].as_str())
        {
            return Err(Error::new(
                "unavailable",
                "The transcript changed after the run was held.",
            ));
        }
        e.projection.with_state(|p, v, s| {
            p.set_origin(
                record["run"]
                    .get("origin")
                    .cloned()
                    .unwrap_or_else(|| json!({"kind":"automation","source":"restart"})),
            );
            p.sync_cursor(v, s)?;
            for input in record["queue"].as_array().unwrap() {
                let kind = input["kind"].as_str().unwrap();
                p.observe_enqueue(&input["message"], kind, input.get("origin"));
                e.engine
                    .restore_queued_message(kind == "follow_up", input["message"].clone());
            }
            p.clear_interrupted_queue(s)
        })?;
        if is_execution {
            return self.resume_held_execution(sid, e, record["turns"].as_u64().unwrap_or(0));
        }
        let id = record["run"]["id"].as_str().unwrap().to_owned();
        let sid = sid.to_owned();
        e.busy.store(true, Ordering::Release);
        e.run_done.send_replace(false);
        let r = self.clone();
        tokio::spawn(async move {
            if e.engine.continue_held_run().await.is_ok() {
                r.finish_run(&e, &id);
            } else {
                let res = r
                    .input
                    .store
                    .lock()
                    .unwrap()
                    .interrupt_session_run(&sid, &id);
                if res.is_err() {
                    r.fenced.store(true, Ordering::Release);
                }
                e.busy.store(false, Ordering::Release);
                e.run_done.send_replace(true);
            }
        });
        Ok(())
    }
}
