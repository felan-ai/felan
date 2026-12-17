use crate::{
    Result,
    commands::reject,
    lifecycle::now,
    registry::{Registry, Sender},
    ui_vocabulary::{UiCallbacks, VocabularyRequest, validate_request_options},
};
use async_trait::async_trait;
use felan_extension::ui::{Audience, CancelReason, UiForm, UiRequestResult};
use felan_store::{ControlCommit, ControlStore};
use futures::future::BoxFuture;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

#[derive(Default)]
pub(crate) struct Broker {
    waiters: Mutex<HashMap<String, Waiter>>,
    attachments: Mutex<HashMap<String, SessionAttachment>>,
    consoles: Mutex<IndexMap<String, Console>>,
    transient: Mutex<IndexMap<String, Arc<Value>>>,
    listeners: Mutex<IndexMap<u64, ClientListener>>,
    next_listener: AtomicU64,
}
pub(crate) type ClientListener = Arc<dyn Fn() + Send + Sync>;
struct SessionAttachment {
    kinds: Vec<&'static str>,
    acp: Option<AcpAttachment>,
}
pub(crate) struct AcpAttachment {
    pub root: String,
    pub session: String,
}
struct Console {
    kinds: Vec<&'static str>,
    out: Sender,
}
struct Waiter {
    sender: oneshot::Sender<Resolution>,
    signal: felan_models::CancellationToken,
}

struct Resolution {
    reply: Reply,
    response_queued: Option<oneshot::Receiver<()>>,
}
impl Resolution {
    async fn into_reply(self) -> Reply {
        if let Some(queued) = self.response_queued {
            let _ = queued.await;
        }
        self.reply
    }
}
impl From<Reply> for Resolution {
    fn from(reply: Reply) -> Self {
        Self {
            reply,
            response_queued: None,
        }
    }
}

impl Broker {
    fn host_can_present(&self, item: &Value) -> bool {
        self.consoles.lock().unwrap().iter().any(|(id, console)| {
            !console.out.closed.is_cancelled() && host_allows(item, id, &console.kinds)
        })
    }

    fn find(&self, s: &ControlStore, id: &str) -> Result<(Arc<Value>, bool)> {
        if let Some(item) = self.transient.lock().unwrap().get(id) {
            return Ok((item.clone(), true));
        }
        s.interaction(id)?
            .map(|item| (item, false))
            .ok_or_else(|| reject("not_found"))
    }

    fn pending(&self, s: &ControlStore) -> Result<Vec<Arc<Value>>> {
        Ok(s.interactions()?
            .into_iter()
            .filter(|item| pending(item))
            .chain(self.transient.lock().unwrap().values().cloned())
            .collect())
    }

    pub(crate) fn attached(
        &self,
        id: String,
        kinds: Vec<&'static str>,
        acp: Option<AcpAttachment>,
    ) {
        self.attachments
            .lock()
            .unwrap()
            .insert(id, SessionAttachment { kinds, acp });
    }

    pub(crate) fn detached(&self, id: &str) -> Option<AcpAttachment> {
        self.attachments.lock().unwrap().remove(id)?.acp
    }

    fn has_resident_acp(&self, root: &str, resident: impl Fn(&str) -> bool) -> bool {
        self.attachments.lock().unwrap().values().any(|client| {
            client
                .acp
                .as_ref()
                .is_some_and(|acp| acp.root == root && resident(&acp.session))
        })
    }

    fn can_present(&self, attachment: &str, kind: &str) -> bool {
        self.attachments
            .lock()
            .unwrap()
            .get(attachment)
            .is_some_and(|client| client.kinds.contains(&kind))
    }

    fn finish(&self, id: &str, resolution: impl Into<Resolution>) {
        if let Some(waiter) = self.waiters.lock().unwrap().remove(id) {
            let _ = waiter.sender.send(resolution.into());
        }
    }
}

fn pending(item: &Value) -> bool {
    matches!(item["state"].as_str(), Some("waiting" | "deferred"))
}

fn host_allows(item: &Value, id: &str, kinds: &[&str]) -> bool {
    item["scope"]["kind"] == "host"
        && item["scope"]
            .get("recipient")
            .is_none_or(|recipient| recipient == id)
        && kinds.contains(&item["request"]["kind"].as_str().unwrap_or_default())
}

fn transient_result(
    item: &Value,
    answer: &Value,
    client: Option<&str>,
    at: u64,
) -> ControlCommit<Value> {
    let mut value = item.clone();
    let cancelled = answer.get("cancelled").is_some();
    value["state"] = json!(if !cancelled {
        "answered"
    } else if answer["reason"] == "timeout" {
        "expired"
    } else {
        "cancelled"
    });
    value["resolvedAt"] = json!(at.max(item["createdAt"].as_u64().unwrap_or_default()));
    if let Some(client) = client.filter(|_| !cancelled) {
        value["responder"] = json!(client);
    }
    value["result"] = answer.clone();
    ControlCommit {
        value,
        revisions: Default::default(),
    }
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
impl Registry {
    pub(crate) async fn approve_dependency(
        self: &Arc<Self>,
        request: Value,
        signal: felan_models::CancellationToken,
    ) -> Option<bool> {
        let ui = SessionUi {
            entry: Arc::default(),
            registry: Arc::downgrade(self),
            session: String::new(),
        };
        match ui
            .ask(
                request,
                VocabularyRequest {
                    binding_id: String::new(),
                    signal,
                    audience: Audience::Host,
                    timeout_ms: None,
                    deferrable: None,
                    transient: None,
                },
            )
            .await
            .ok()?
        {
            Reply::Answered(answer) if answer["kind"] == "dependency" => {
                answer["approved"].as_bool()
            }
            _ => None,
        }
    }
}

impl SessionUi {
    fn registry(&self) -> Result<Arc<Registry>> {
        self.registry.upgrade().ok_or_else(|| reject("unavailable"))
    }

    /// Whether a connected client may answer a request of this kind for the audience.
    pub(crate) fn reaches(&self, audience: Audience, kind: &str) -> bool {
        self.registry().is_ok_and(|r| {
            if r.draining.load(Ordering::Acquire) {
                return false;
            }
            match audience {
                // Every local client has the owner's principal, so both audiences reach the
                // clients attached to the session.
                Audience::Session | Audience::Owner => r.entry(&self.session).is_ok_and(|e| {
                    e.attachments
                        .clients()
                        .keys()
                        .any(|id| r.broker.can_present(id, kind))
                }),
                Audience::Host => r
                    .broker
                    .host_can_present(&json!({"scope":{"kind":"host"},"request":{"kind":kind}})),
            }
        })
    }

    pub(crate) fn subscribe_clients(
        &self,
        listener: ClientListener,
    ) -> Result<impl Fn() + Send + Sync + use<>> {
        Ok(self.registry()?.subscribe_clients(listener))
    }
}

#[cfg(test)]
mod tests;
impl Registry {
    pub(crate) fn console_connected(
        &self,
        id: String,
        kinds: Vec<&'static str>,
        out: Sender,
    ) -> Result<()> {
        let s = self.input.store.lock().unwrap();
        for item in self.broker.pending(&s)? {
            if host_allows(&item, &id, &kinds) {
                out.send(&json!({"v": 1, "interaction": item}))?;
            }
        }
        self.broker
            .consoles
            .lock()
            .unwrap()
            .insert(id, Console { kinds, out });
        drop(s);
        self.clients_changed(&mut self.input.store.lock().unwrap())
    }

    /// Calls the listener whenever a client connects, attaches, detaches or disconnects, and when
    /// the daemon starts to drain. The returned function removes it.
    pub(crate) fn subscribe_clients(
        self: &Arc<Self>,
        listener: ClientListener,
    ) -> impl Fn() + Send + Sync + use<> {
        let id = self.broker.next_listener.fetch_add(1, Ordering::Relaxed);
        self.broker.listeners.lock().unwrap().insert(id, listener);
        let registry = Arc::downgrade(self);
        move || {
            if let Some(registry) = registry.upgrade() {
                registry.broker.listeners.lock().unwrap().shift_remove(&id);
            }
        }
    }

    /// Runs the client listeners, then cancels every question whose requester gave up in one of
    /// them. The original cancels inside the listener, before the triggering operation returns.
    pub(crate) fn clients_changed(&self, s: &mut ControlStore) -> Result<()> {
        let listeners = self
            .broker
            .listeners
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for listener in listeners {
            listener();
        }
        let abandoned = self
            .broker
            .waiters
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, waiter)| waiter.signal.is_cancelled())
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in abandoned {
            self.cancel_question(s, &id, CancelReason::Abort)?;
        }
        Ok(())
    }

    pub(crate) fn console_disconnected(&self, id: &str) -> Result<()> {
        let mut s = self.input.store.lock().unwrap();
        self.broker.consoles.lock().unwrap().shift_remove(id);
        for item in self.broker.pending(&s)? {
            if item["scope"]["kind"] != "host" {
                continue;
            }
            let Some(interaction) = item["id"].as_str() else {
                continue;
            };
            let transient = self
                .broker
                .transient
                .lock()
                .unwrap()
                .contains_key(interaction);
            let reason = if item["scope"]["recipient"] == id {
                CancelReason::Abort
            } else if transient && !self.broker.host_can_present(&item) {
                CancelReason::Unsupported
            } else {
                continue;
            };
            self.cancel_question(&mut s, interaction, reason)?;
        }
        self.clients_changed(&mut s)
    }

    pub(crate) fn question_counts(&self) -> Result<(usize, usize)> {
        let s = self.input.store.lock().unwrap();
        let questions = self.broker.pending(&s)?;
        let waiting = questions.iter().filter(|i| i["state"] == "waiting");
        Ok((
            waiting.clone().count(),
            waiting.filter(|i| i["scope"]["kind"] == "host").count(),
        ))
    }

    pub(crate) fn open_interaction(
        &self,
        id: &str,
        client: &str,
        sessions: &HashMap<String, String>,
        kinds: &[&str],
    ) -> Result<()> {
        let s = self.input.store.lock().unwrap();
        let (item, _) = self.broker.find(&s, id)?;
        let eligible = if item["scope"]["kind"] == "host" {
            host_allows(&item, client, kinds)
        } else {
            item["scope"]["session"]
                .as_str()
                .and_then(|sid| sessions.get(sid))
                .is_some_and(|_| {
                    kinds.contains(&item["request"]["kind"].as_str().unwrap_or_default())
                })
        };
        if !eligible || !pending(&item) {
            return Err(reject("forbidden"));
        }
        Err(crate::Error::new(
            "unavailable",
            "This interaction cannot open an external application.",
        ))
    }

    fn interaction(&self, c: &ControlCommit<Value>) -> Result<()> {
        let v = &c.value;
        if v["scope"]["kind"] == "host" {
            let frame = json!({"v": 1, "interaction": v});
            self.broker.consoles.lock().unwrap().retain(|id, console| {
                !host_allows(v, id, &console.kinds) || console.out.send(&frame).is_ok()
            });
            return Ok(());
        }
        let sid = v["scope"]["session"]
            .as_str()
            .ok_or_else(|| reject("invalid_request"))?;
        let kind = if matches!(v["state"].as_str(), Some("waiting" | "deferred")) {
            "interaction.requested"
        } else {
            "interaction.resolved"
        };
        let frame = json!({"v":1,"session":sid,"rev":c.revisions[sid],"change":{"type":kind,"interaction":v}});
        let Ok(entry) = self.entry(sid) else {
            return Ok(());
        };
        self.publish_revisioned(&entry, frame)
    }

    pub(crate) fn detached(&self, attachment: &str) -> Result<()> {
        let _policy = self.policy_lane.lock().unwrap();
        if let Some(acp) = self.broker.detached(attachment)
            && !self.stopping.load(Ordering::Acquire)
            && !self.fenced.load(Ordering::Acquire)
            && self.entry(&acp.session).is_ok()
            && !self
                .broker
                .has_resident_acp(&acp.root, |id| self.entry(id).is_ok())
        {
            self.set_tree_policy(&acp.root, "host-default")?;
        }
        self.clients_changed(&mut self.input.store.lock().unwrap())
    }

    fn cancel_question(&self, s: &mut ControlStore, id: &str, reason: CancelReason) -> Result<()> {
        let (item, transient) = self.broker.find(s, id)?;
        if !pending(&item) {
            return Ok(());
        }
        let commit = if transient {
            self.broker.transient.lock().unwrap().shift_remove(id);
            transient_result(
                &item,
                &json!({"cancelled":true,"reason":reason}),
                None,
                now(),
            )
        } else {
            s.cancel_interaction(id, reason.as_str())?
        };
        self.interaction(&commit)?;
        self.broker.finish(id, Reply::Cancelled(reason));
        Ok(())
    }
    pub(crate) async fn answer(
        self: &Arc<Self>,
        req: &Value,
        client: &str,
        kinds: &[&str],
        gate: oneshot::Receiver<()>,
        remote: bool,
    ) -> Result<()> {
        let args = &req["params"];
        let id = args["interactionId"].as_str().unwrap();
        let answer = &args["answer"];
        let mut gate = Some(gate);
        let (commit, continuation, reply_first) = {
            let mut s = self.input.store.lock().unwrap();
            let (item, transient) = self.broker.find(&s, id)?;
            if item["scope"]["session"] != req["session"]
                || !kinds.contains(&item["request"]["kind"].as_str().unwrap_or_default())
                || remote
                    && (transient
                        || item["scope"]["kind"] != "session"
                        || item["authority"] == "local-console")
                || item["scope"]["kind"] == "host" && !host_allows(&item, client, kinds)
            {
                return Err(reject("forbidden"));
            }
            if !pending(&item) || item["expiresAt"].as_u64().is_some_and(|t| t <= now()) {
                return Err(reject("already_resolved"));
            }
            if answer.get("cancelled").is_none() {
                felan_protocol::wire::validate_interaction_answer(&item, answer)?;
            }
            let continuation = (item["state"] == "deferred"
                && item["scope"]["kind"] == "session"
                && answer.get("cancelled").is_none())
            .then(|| uuid::Uuid::new_v4().to_string());
            let request_id = req["id"].as_str().unwrap();
            let commit = if transient {
                s.mark_dispatched(request_id)?;
                self.broker.transient.lock().unwrap().shift_remove(id);
                transient_result(&item, answer, Some(client), now())
            } else {
                s.answer_interaction(request_id, answer, continuation.as_deref(), Some(client))?
            };
            self.interaction(&commit)?;
            let reply = if answer.get("cancelled").is_some() {
                Reply::Cancelled(serde_json::from_value(answer["reason"].clone())?)
            } else {
                Reply::Answered(answer.clone())
            };
            if continuation.is_none()
                && matches!(
                    item["request"]["kind"].as_str(),
                    Some("select" | "confirm" | "input")
                )
                && let Ok(entry) = self.entry(req["session"].as_str().unwrap_or_default())
                && let Some(ui) = &entry.llama
                && ui
                    .command_running
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                *ui.answer_ack.lock().unwrap() = gate.take();
            }
            // The original queues the reply while the child tool is still awaiting its form
            // result. Finishing the turn broadcasts executions.changed to the whole tree.
            let child_form_reply_first = !remote
                && item["state"] == "waiting"
                && item["request"]["kind"] == "form"
                && item["deferrable"] == true
                && item["scope"]["kind"] == "session"
                && item["scope"]["session"] != item["scope"]["root"];
            // Host replies are queued on main even when the requester runs on a worker.
            let host_reply_first =
                self.session_threads.is_some() && item["scope"]["kind"] == "host";
            let reply_first = child_form_reply_first || host_reply_first;
            self.broker.finish(
                id,
                Resolution {
                    reply,
                    response_queued: if reply_first { gate.take() } else { None },
                },
            );
            (commit, continuation, reply_first)
        };
        if !reply_first {
            // The local session handler and requester share a thread. An immediate presentation
            // may precede the reply, as when /llama removes its final status.
            tokio::task::yield_now().await;
        }
        if let Ok(entry) = self.entry(req["session"].as_str().unwrap_or_default())
            && entry
                .projection
                .with_state(|p, _, _| Ok(p.has_command_run()))?
        {
            entry.flush().await?;
        }
        if let (Some(cid), Some(gate)) = (continuation, gate) {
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
        e.projection.with_state(|p, v, s| {
            p.set_origin(origin);
            p.sync_cursor(v, s)?;
            s.transition_continuation(cid, "dispatch_intent")?;
            let m = s.session_metadata(sid)?;
            self.publish_revisioned_after(&e, p.take_frames(), json!({"v":1,"session":sid,"rev":m["revision"],"change":{"type":"run.updated","run":m["run"]}}))?;
            p.publish(s, json!({"type":"run.updated","run":run}), Some(json!({"run":run})))
        })?;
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
        self.publish_revisioned(&e, json!({"v":1,"session":sid,"rev":m["revision"],"change":{"type":"run.updated","run":m["run"]}}))?;
        result
            .map(|_| ())
            .map_err(|e| crate::Error::new("unavailable", e))
    }
    pub(crate) fn cancel_session_questions(&self, session: &str) -> Result<Vec<String>> {
        let mut s = self.input.store.lock().unwrap();
        let mut cancelled = Vec::new();
        for item in s
            .interactions_for_session(session)?
            .iter()
            .filter(|item| pending(item))
        {
            let id = item["id"]
                .as_str()
                .ok_or_else(|| reject("invalid_request"))?;
            let commit = s.cancel_interaction(id, CancelReason::Abort.as_str())?;
            self.interaction(&commit)?;
            cancelled.push(id.to_owned());
        }
        Ok(cancelled)
    }

    pub(crate) fn release_cancelled_questions(&self, cancelled: Vec<String>) {
        for id in cancelled {
            self.broker
                .finish(&id, Reply::Cancelled(CancelReason::Abort));
        }
    }

    pub(crate) fn drain_questions(&self, interrupt: bool) -> Result<()> {
        let mut s = self.input.store.lock().unwrap();
        self.clients_changed(&mut s)?;
        self.broker.listeners.lock().unwrap().clear();
        for item in self.broker.pending(&s)? {
            if interrupt && self.session_threads.is_some() && item["scope"]["kind"] == "session" {
                continue;
            }
            self.drain_question(&mut s, &item)?;
        }
        Ok(())
    }

    pub(crate) fn drain_session_questions(&self, session: &str) -> Result<()> {
        let mut store = self.input.store.lock().unwrap();
        for item in self.broker.pending(&store)? {
            if item["scope"]["session"] == session {
                self.drain_question(&mut store, &item)?;
            }
        }
        Ok(())
    }

    fn drain_question(&self, store: &mut ControlStore, item: &Value) -> Result<()> {
        let Some(id) = item["id"].as_str() else {
            return Ok(());
        };
        if item["deferrable"] == true {
            let commit = store.defer_interaction(id)?;
            self.interaction(&commit)?;
            self.broker.finish(id, Reply::Deferred(id.into()));
        } else {
            self.cancel_question(store, id, CancelReason::Drain)?;
        }
        Ok(())
    }

    pub(crate) fn recover_host_questions(self: &Arc<Self>) -> Result<()> {
        let mut s = self.input.store.lock().unwrap();
        for item in self.broker.pending(&s)? {
            if item["scope"]["kind"] != "host" {
                continue;
            }
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            if item["scope"].get("recipient").is_some() {
                self.cancel_question(&mut s, id, CancelReason::Restart)?;
            } else {
                self.expire_background(id.to_owned(), item["expiresAt"].as_u64());
            }
        }
        Ok(())
    }
    fn expire_background(self: &Arc<Self>, id: String, deadline: Option<u64>) {
        let Some(at) = deadline else { return };
        let weak = Arc::downgrade(self);
        let expire = async move {
            expiry(Some(at)).await;
            if let Some(r) = weak.upgrade()
                && !r.draining.load(Ordering::Acquire)
            {
                let result = r.cancel_question(
                    &mut r.input.store.lock().unwrap(),
                    &id,
                    CancelReason::Timeout,
                );
                if let Err(error) = result {
                    r.fenced.store(true, Ordering::Release);
                    eprintln!("Interaction expiry failed: {error}");
                }
            }
        };
        if let Some(main) = self
            .session_threads
            .as_ref()
            .and_then(|threads| threads.remote_main())
        {
            main.spawn(expire);
        } else {
            tokio::spawn(expire);
        }
    }
}
#[async_trait]
impl UiCallbacks for SessionUi {
    fn can_request(&self, _: &UiForm, a: Audience) -> bool {
        self.reaches(a, "form")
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
        if !entry.attachments.clients().is_empty() {
            entry.flush().await?;
        }
        Ok(())
    }
    async fn request(&self, form: UiForm, o: VocabularyRequest) -> Result<UiRequestResult> {
        self.start_request(form, o).await?.await
    }
    async fn start_request(
        &self,
        form: UiForm,
        mut o: VocabularyRequest,
    ) -> Result<BoxFuture<'static, Result<UiRequestResult>>> {
        let mut release = None;
        if matches!(o.audience, Audience::Host) {
            let signal = o.signal.child_token();
            let (weak, probe) = (self.registry.clone(), signal.clone());
            release = Some(self.subscribe_clients(Arc::new(move || {
                let item = json!({"scope":{"kind":"host"},"request":{"kind":"form"}});
                if weak.upgrade().is_none_or(|r| {
                    r.draining.load(Ordering::Acquire) || !r.broker.host_can_present(&item)
                }) {
                    probe.cancel();
                }
            }))?);
            o.signal = signal;
        }
        let reply = self.start_ask(json!({"kind":"form","form":form}), o);
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                if let Some(release) = release {
                    release();
                }
                return Err(error);
            }
        };
        Ok(Box::pin(async move {
            let reply = reply.await;
            if let Some(release) = release {
                release();
            }
            Ok(match reply? {
                Reply::Answered(value) => UiRequestResult::Answered {
                    answer: serde_json::from_value(value)?,
                },
                Reply::Deferred(interaction_id) => UiRequestResult::Deferred { interaction_id },
                Reply::Cancelled(reason) => UiRequestResult::Cancelled { reason },
            })
        }))
    }
}
async fn expiry(deadline: Option<u64>) {
    if let Some(at) = deadline {
        loop {
            let now = now();
            if at <= now {
                break;
            }
            tokio::time::sleep(Duration::from_millis((at - now).min(i32::MAX as u64))).await;
        }
    } else {
        std::future::pending::<()>().await;
    }
}

impl SessionUi {
    pub(crate) async fn approve_tool(
        &self,
        id: &str,
        name: &str,
        args: &Value,
        signal: &felan_models::CancellationToken,
    ) -> std::result::Result<bool, String> {
        let registry = self.registry().map_err(|error| error.message)?;
        if registry
            .input
            .store
            .lock()
            .unwrap()
            .session_metadata(&self.session)
            .map_err(|error| error.to_string())?["policy"]["effective"]
            != "acp-strict"
        {
            return Ok(true);
        }
        let id = crate::projection::tool_id(&json!(id));
        let name = json!(name);
        let name = crate::projection::tool_name(&name);
        let args = felan_json::to_string(args);
        let summary = format!("{name}\n{}", crate::projection::bounded_text(&args, 24_000));
        let request = json!({"kind":"tool_approval","toolCallId":id,"toolName":name,"summary":summary,"options":[
            {"id":"allow-once","title":"Allow once"},{"id":"reject-once","title":"Reject"}
        ]});
        let outcome = self
            .ask(
                request,
                VocabularyRequest {
                    binding_id: String::new(),
                    signal: signal.clone(),
                    audience: Audience::Session,
                    timeout_ms: None,
                    deferrable: None,
                    transient: None,
                },
            )
            .await
            .map_err(|error| error.message)?;
        Ok(
            matches!(outcome, Reply::Answered(answer) if answer["kind"] == "tool_approval" && answer["optionId"] == "allow-once"),
        )
    }

    pub(crate) async fn ask(&self, request: Value, o: VocabularyRequest) -> Result<Reply> {
        self.start_ask(request, o)?.await
    }

    fn start_ask(
        &self,
        request: Value,
        o: VocabularyRequest,
    ) -> Result<BoxFuture<'static, Result<Reply>>> {
        let r = self.registry()?;
        r.check()?;
        if r.draining.load(Ordering::Acquire) {
            return Err(reject("busy"));
        }
        validate_request_options(o.audience, o.timeout_ms, o.transient, o.deferrable)?;
        if !matches!(o.audience, Audience::Session)
            && !self.reaches(o.audience, request["kind"].as_str().unwrap_or_default())
        {
            return Ok(Box::pin(async {
                Ok(Reply::Cancelled(CancelReason::Unsupported))
            }));
        }
        if o.signal.is_cancelled() {
            return Ok(Box::pin(async {
                Ok(Reply::Cancelled(CancelReason::Abort))
            }));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let sid = &self.session;
        let (tx, mut rx) = oneshot::channel();
        let (deadline, hold) = {
            let mut s = r.input.store.lock().unwrap();
            if r.session_threads.is_some() && r.draining.load(Ordering::Acquire) {
                return Err(reject("busy"));
            }
            let host = matches!(o.audience, Audience::Host);
            let metadata = if host {
                None
            } else {
                Some(s.session_metadata(sid)?)
            };
            let at = now().max(s.clock()? as u64);
            let scope = if let Some(m) = metadata {
                if m["state"] != "open" {
                    return Err(reject("not_found"));
                }
                json!({"kind":"session","session":sid,"root":m["root"]})
            } else {
                json!({"kind":"host"})
            };
            let mut item =
                json!({"id":id,"state":"waiting","scope":scope,"request":request,"createdAt":at});
            if let Some(b) = o.deferrable {
                item["deferrable"] = json!(b)
            }
            if matches!(o.audience, Audience::Owner) {
                item["authority"] = json!("owner");
            } else if host {
                item["authority"] = json!("local-console");
                if !r.broker.host_can_present(&item) {
                    return Ok(Box::pin(async {
                        Ok(Reply::Cancelled(CancelReason::Unsupported))
                    }));
                }
            }
            let deadline = o.timeout_ms.map(|t| at.saturating_add(t));
            if let Some(t) = deadline {
                item["expiresAt"] = json!(t)
            }
            let commit = if o.transient == Some(true) {
                felan_protocol::wire::parse_interaction(&item)?;
                r.broker
                    .transient
                    .lock()
                    .unwrap()
                    .insert(id.clone(), Arc::new(item.clone()));
                ControlCommit {
                    value: item,
                    revisions: Default::default(),
                }
            } else {
                s.put_interaction(&item)?
            };
            r.broker.waiters.lock().unwrap().insert(
                id.clone(),
                Waiter {
                    sender: tx,
                    signal: o.signal.clone(),
                },
            );
            r.interaction(&commit)?;
            let hold = (!host && o.deferrable == Some(true))
                .then(|| r.input.config.value()["policy"]["interactionHoldSeconds"].as_u64())
                .flatten()
                .map(|seconds| at.saturating_add(seconds.saturating_mul(1000)));
            (deadline, hold)
        };
        Ok(Box::pin(async move {
            let resolution = async {
            let reason = tokio::select! {
                biased;
                v=&mut rx => return v.map_err(|_| reject("unavailable")),
                _=expiry(deadline) => CancelReason::Timeout,
                _=o.signal.cancelled() => if deadline.is_some_and(|at| at <= now()) { CancelReason::Timeout } else { CancelReason::Abort },
                _=expiry(hold) => {
                    let mut s = r.input.store.lock().unwrap();
                    if let Ok(resolution) = rx.try_recv() {
                        return Ok(resolution);
                    }
                    let commit = s.defer_interaction(&id)?;
                    r.interaction(&commit)?;
                    r.broker.finish(&id, Reply::Deferred(id.clone()));
                    r.expire_background(id.clone(), commit.value["expiresAt"].as_u64());
                    return Ok(Reply::Deferred(id).into());
                },
            };
            let mut s = r.input.store.lock().unwrap();
            if let Ok(resolution) = rx.try_recv() {
                return Ok(resolution);
            }
            r.cancel_question(&mut s, &id, reason)?;
            Ok(Reply::Cancelled(reason).into())
        }
        .await?;
            Ok(resolution.into_reply().await)
        }))
    }
}
