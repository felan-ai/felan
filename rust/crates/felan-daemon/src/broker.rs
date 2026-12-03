use crate::{
    Result,
    commands::reject,
    lifecycle::now,
    registry::Registry,
    ui_vocabulary::{UiCallbacks, VocabularyRequest, validate_request_options},
};
use async_trait::async_trait;
use felan_extension::ui::{Audience, CancelReason, UiForm, UiRequestResult};
use felan_store::ControlCommit;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak, atomic::Ordering},
};
use tokio::sync::oneshot;

#[derive(Default)]
pub(crate) struct Broker {
    waiters: Mutex<HashMap<String, oneshot::Sender<Reply>>>,
}
pub(crate) enum Reply {
    Answered(Value),
    Deferred(String),
    Cancelled(CancelReason),
}
pub(crate) struct SessionUi {
    pub entry: Arc<std::sync::OnceLock<Weak<crate::registry::Entry>>>,
    pub registry: Weak<Registry>,
    pub session: String,
}
impl SessionUi {
    fn registry(&self) -> Result<Arc<Registry>> {
        self.registry.upgrade().ok_or_else(|| reject("unavailable"))
    }
}
impl Registry {
    fn interaction(&self, c: &ControlCommit<Value>) -> Result<()> {
        let v = &c.value;
        let sid = v["scope"]["session"]
            .as_str()
            .ok_or_else(|| reject("invalid_request"))?;
        let kind = if matches!(v["state"].as_str(), Some("waiting" | "deferred")) {
            "interaction.requested"
        } else {
            "interaction.resolved"
        };
        self.entry(sid)?.publish(json!({"v":1,"session":sid,"rev":c.revisions[sid],"change":{"type":kind,"interaction":v}}));
        Ok(())
    }
    pub(crate) async fn answer(
        self: &Arc<Self>,
        req: &Value,
        client: &str,
        kinds: &[&str],
        gate: oneshot::Receiver<()>,
    ) -> Result<()> {
        let args = &req["params"];
        let id = args["interactionId"].as_str().unwrap();
        let answer = &args["answer"];
        let (commit, continuation) = {
            let mut s = self.input.store.lock().unwrap();
            let rows = s.interactions()?;
            let item = rows
                .iter()
                .find(|i| i["id"] == id)
                .ok_or_else(|| reject("not_found"))?;
            if item["scope"]["session"] != req["session"]
                || !kinds.contains(&item["request"]["kind"].as_str().unwrap_or_default())
            {
                return Err(reject("forbidden"));
            }
            if !matches!(item["state"].as_str(), Some("waiting" | "deferred"))
                || item["expiresAt"].as_u64().is_some_and(|t| t <= now())
            {
                return Err(reject("already_resolved"));
            }
            if answer.get("cancelled").is_none() {
                felan_protocol::wire::validate_interaction_answer(item, answer)?;
            }
            let continuation = (item["state"] == "deferred" && answer.get("cancelled").is_none())
                .then(|| uuid::Uuid::new_v4().to_string());
            (
                s.answer_interaction(
                    req["id"].as_str().unwrap(),
                    answer,
                    continuation.as_deref(),
                    Some(client),
                )?,
                continuation,
            )
        };
        self.interaction(&commit)?;
        let result = if answer.get("cancelled").is_some() {
            Reply::Cancelled(serde_json::from_value(answer["reason"].clone())?)
        } else {
            Reply::Answered(answer.clone())
        };
        if let Some(tx) = self.broker.waiters.lock().unwrap().remove(id) {
            let _ = tx.send(result);
        }
        if let Ok(entry) = self.entry(req["session"].as_str().unwrap_or_default())
            && entry
                .projection
                .with_state(|p, _, _| Ok(p.has_command_run()))?
        {
            entry.flush().await?;
        }
        if let Some(cid) = continuation {
            let r = self.clone();
            let item = commit.value;
            let (started, dispatched) = oneshot::channel();
            tokio::spawn(async move {
                if let Err(e) = r.resume_answer(&cid, &item, started, gate).await {
                    r.fenced.store(true, Ordering::Release);
                    eprintln!("Deferred answer continuation failed: {}", e.message);
                }
            });
            let _ = dispatched.await;
        }
        Ok(())
    }
    async fn resume_answer(
        self: &Arc<Self>,
        cid: &str,
        item: &Value,
        started: oneshot::Sender<()>,
        gate: oneshot::Receiver<()>,
    ) -> Result<()> {
        let sid = item["scope"]["session"].as_str().unwrap();
        let e = self.restore(sid).await?;
        let _lane = e.continuation_lane.lock().await;
        if self.draining.load(Ordering::Acquire) || e.busy.load(Ordering::Acquire) {
            return Ok(());
        }
        self.check()?;
        let origin = json!({"kind":"automation","source":format!("interaction:{}",item["id"].as_str().unwrap())});
        let run = json!({"state":"running","id":cid,"origin":origin});
        e.projection.with_state(|p,v,s|{p.set_origin(origin);p.sync_cursor(v,s)?;s.transition_continuation(cid,"dispatch_intent")?;let m=s.session_metadata(sid)?;e.publish(json!({"v":1,"session":sid,"rev":m["revision"],"change":{"type":"run.updated","run":m["run"]}}));p.publish(s,json!({"type":"run.updated","run":run}),Some(json!({"run":run})))})?;
        e.busy.store(true, Ordering::Release);
        e.run_done.send_replace(false);
        e.flush().await?;
        let _ = started.send(());
        let _ = gate.await;
        let result = e
            .engine
            .prompt(&format!(
                "A previously deferred question was answered:\n{}",
                felan_json::to_string(&item["result"])
            ))
            .await;
        self.finish_run(&e, cid);
        e.flush().await?;
        let phase = if result.is_ok() {
            "completed"
        } else {
            "indeterminate"
        };
        let mut s = self.input.store.lock().unwrap();
        s.transition_continuation(cid, phase)?;
        let m = s.session_metadata(sid)?;
        e.publish(json!({"v":1,"session":sid,"rev":m["revision"],"change":{"type":"run.updated","run":m["run"]}}));
        result
            .map(|_| ())
            .map_err(|e| crate::Error::new("unavailable", e))
    }
    pub(crate) fn cancel_session_questions(&self, session: &str) -> Result<()> {
        let rows = self.input.store.lock().unwrap().interactions()?;
        for item in rows.iter().filter(|item| {
            item["scope"]["session"] == session
                && matches!(item["state"].as_str(), Some("waiting" | "deferred"))
        }) {
            let id = item["id"]
                .as_str()
                .ok_or_else(|| reject("invalid_request"))?;
            let commit = self
                .input
                .store
                .lock()
                .unwrap()
                .cancel_interaction(id, "abort")?;
            self.interaction(&commit)?;
            if let Some(tx) = self.broker.waiters.lock().unwrap().remove(id) {
                let _ = tx.send(Reply::Cancelled(CancelReason::Abort));
            }
        }
        Ok(())
    }
    pub(crate) fn drain_questions(&self) -> Result<()> {
        let ids = self
            .broker
            .waiters
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in ids {
            let mut s = self.input.store.lock().unwrap();
            let rows = s.interactions()?;
            let Some(i) = rows.iter().find(|i| i["id"] == id) else {
                continue;
            };
            let (c, result) = if i["deferrable"] == true {
                (s.defer_interaction(&id)?, Reply::Deferred(id.clone()))
            } else {
                (
                    s.cancel_interaction(&id, "drain")?,
                    Reply::Cancelled(CancelReason::Drain),
                )
            };
            drop(s);
            self.interaction(&c)?;
            if let Some(tx) = self.broker.waiters.lock().unwrap().remove(&id) {
                let _ = tx.send(result);
            }
        }
        Ok(())
    }
}
#[async_trait]
impl UiCallbacks for SessionUi {
    fn can_request(&self, _: &UiForm, a: Audience) -> bool {
        matches!(a, Audience::Session)
            && self.registry().is_ok_and(|r| {
                r.entry(&self.session)
                    .is_ok_and(|e| !e.attachments.lock().unwrap().is_empty())
            })
    }
    async fn publish(&self, value: Value) -> Result<()> {
        let entry = self
            .entry
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| reject("unavailable"))?;
        entry
            .projection
            .with_state(|p, v, s| p.set_ui_element(s, &value, v.idle))?;
        if !entry.attachments.lock().unwrap().is_empty() {
            entry.flush().await?;
        }
        Ok(())
    }
    async fn request(&self, form: UiForm, o: VocabularyRequest) -> Result<UiRequestResult> {
        Ok(
            match self.ask(json!({"kind":"form","form":form}), o).await? {
                Reply::Answered(value) => UiRequestResult::Answered {
                    answer: serde_json::from_value(value)?,
                },
                Reply::Deferred(interaction_id) => UiRequestResult::Deferred { interaction_id },
                Reply::Cancelled(reason) => UiRequestResult::Cancelled { reason },
            },
        )
    }
}
impl SessionUi {
    pub(crate) async fn ask(&self, request: Value, o: VocabularyRequest) -> Result<Reply> {
        let r = self.registry()?;
        r.check()?;
        if r.draining.load(Ordering::Acquire) {
            return Err(reject("busy"));
        }
        validate_request_options(o.audience, o.timeout_ms, o.transient, o.deferrable)?;
        if !matches!(o.audience, Audience::Session) {
            return Ok(Reply::Cancelled(CancelReason::Unsupported));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let sid = &self.session;
        let commit = {
            let mut s = r.input.store.lock().unwrap();
            let m = s.session_metadata(sid)?;
            let at = now().max(s.snapshot()?.clock as u64);
            let mut item = json!({"id":id,"state":"waiting","scope":{"kind":"session","session":sid,"root":m["root"]},"request":request,"createdAt":at});
            if let Some(b) = o.deferrable {
                item["deferrable"] = json!(b)
            }
            if let Some(t) = o.timeout_ms {
                item["expiresAt"] = json!(at.saturating_add(t))
            }
            s.put_interaction(&item)?
        };
        let (tx, rx) = oneshot::channel();
        r.broker.waiters.lock().unwrap().insert(id.clone(), tx);
        r.interaction(&commit)?;
        tokio::select! {biased; v=rx=>v.map_err(|_|reject("unavailable")),_=o.signal.cancelled()=>{
            r.broker.waiters.lock().unwrap().remove(&id);let reason=if commit.value["expiresAt"].as_u64().is_some_and(|t|t<=now()){CancelReason::Timeout}else{CancelReason::Abort};
            let c=r.input.store.lock().unwrap().cancel_interaction(&id,reason.as_str())?;r.interaction(&c)?;Ok(Reply::Cancelled(reason))
        }}
    }
}
