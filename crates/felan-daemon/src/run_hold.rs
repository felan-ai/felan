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
        let result=async {
            for (id,e,mut hold,mut done) in waiting {
                tokio::select! { biased; _=signal.cancelled()=>return Err(reject("busy")), r=done.wait_for(|d|*d)=>{r.map_err(|_|reject("unavailable"))?;continue},r=hold.wait_for(|s|*s==StepState::Parked)=>{r.map_err(|_|reject("unavailable"))?;}}
                let record=e.projection.with_state(|p,v,s|{let row=s.session_metadata(id)?;let mut run=row["run"].clone();run.as_object_mut().unwrap().remove("state");let queue=p.held_input().ok_or_else(||reject("busy"))?;let leaf=v.leaf.as_deref().ok_or_else(||reject("busy"))?;Ok(json!({"version":1,"session":id,"root":row["root"],"run":run,"leaf":leaf,"queue":queue}))})?;records.push((e.clone(),record));
            }
            if signal.is_cancelled() || self.input.providers.busy().await || self.processes.live_count()!=0{return Err(reject("busy"));}
            let values:Vec<_>=records.iter_mut().map(|(_,r)|r.take()).collect();self.input.store.lock().unwrap().put_held_runs(&values)?;
            for (e,_) in &records {e.held.store(true,Ordering::Release);}
            Ok(records.len() as u64)
        }.await;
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
            let sid = record["session"].as_str().unwrap();
            let run = record["run"]["id"].as_str().unwrap();
            let resumed = self.restore_run(&record).await;
            if let Err(err) = resumed {
                self.input
                    .store
                    .lock()
                    .unwrap()
                    .interrupt_session_run(sid, run)?;
                eprintln!("Held run interrupted: {}", err.message);
            }
        }
        for id in plan.restore_sessions {
            if !self.draining.load(Ordering::Acquire) {
                self.restore(&id).await?;
            }
        }
        Ok(())
    }
    async fn restore_run(self: &Arc<Self>, record: &Value) -> Result<()> {
        if self.draining.load(Ordering::Acquire) {
            return Err(reject("busy"));
        }
        let sid = record["session"].as_str().unwrap();
        let e = self.restore(sid).await?;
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
