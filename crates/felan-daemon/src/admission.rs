use crate::{Error, Result};
use felan_protocol::{limits, wire};
use felan_store::ControlStore;
use futures::future::BoxFuture;
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, LazyLock, Mutex},
};
use tokio::sync::{oneshot, watch};

#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
pub enum AdmissionResponse {
    Final(Value),
    Deferred(Value),
}
impl AdmissionResponse {
    pub fn is_deferred(&self) -> bool {
        matches!(self, Self::Deferred(_))
    }
    pub fn into_frame(self) -> Value {
        match self {
            Self::Final(v) | Self::Deferred(v) => v,
        }
    }
}
pub struct StoreProtocol;
fn protocol(r: felan_protocol::Result<Value>) -> felan_store::Result<Value> {
    r.map_err(|e| Error::from(e).into())
}
impl felan_store::Protocol for StoreProtocol {
    fn client_envelope(&self, v: &Value) -> felan_store::Result<Value> {
        protocol(wire::parse_client_envelope(v))
    }
    fn response(&self, op: &str, v: &Value) -> felan_store::Result<Value> {
        protocol(wire::parse_server_envelope(v, Some(op)))
    }
    fn interaction(&self, v: &Value) -> felan_store::Result<Value> {
        protocol(wire::parse_interaction(v))
    }
    fn interaction_answer(&self, i: &Value, v: &Value) -> felan_store::Result<Value> {
        protocol(wire::validate_interaction_answer(i, v))
    }
}
pub const SAFETY_BYTES: usize = 64 * 1024;
pub fn safety_operation(op: &str) -> bool {
    matches!(
        op,
        "cancel"
            | "executions.cancel"
            | "interaction.answer"
            | "processes.stop"
            | "host.stop"
            | "host.restart"
            | "close"
    )
}
pub(crate) fn redact_diagnostic(message: &str) -> String {
    static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"(?i)(?-u:\b)Bearer\s+[^\s,;]+", "Bearer [redacted]"),
            (r"(?i)(?-u:\b)([a-z][a-z0-9+.\-]*://)[^\s/?#@:]+:[^\s/?#@]*@", "${1}[redacted]@"),
            (r"(?i)([?&](?:code|state|token|access_token|refresh_token|client_secret|key|api[_-]?key)=)[^&#\s]*", "${1}[redacted]"),
            (r#"(?i)(["']?(?-u:\b)[a-z0-9_\-]*(?:api[_-]?key|token|secret|password|authorization|credential)[a-z0-9_\-]*["']?\s*[:=]\s*)("[^"]*"|'[^']*'|[^\s,;}&]+)"#, "${1}[redacted]"),
            (r"(?-u:\b)(?:fln_pat_|bzy_team_)[A-Za-z0-9_-]+", "[redacted]"),
            (r"(?-u:\b)(?:sk|pk|rk)-[A-Za-z0-9_-]{8,}", "[redacted]"),
            (r"(?-u:\b)(?:gh[pousr]_|github_pat_|xox[abpr]-|AKIA)[A-Za-z0-9_-]{8,}", "[redacted]"),
            (r"(?-u:\b)AIza[0-9A-Za-z_-]{20,}", "[redacted]"),
            (r"(?-u:\b)dtn_[A-Za-z0-9_-]{8,}", "[redacted]"),
            (r"(?-u:\b)eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+", "[redacted]"),
            (r"[\x00-\x1f\x7f-\x9f]+", " "),
        ].into_iter().map(|(r,s)|(Regex::new(r).unwrap(),s)).collect()
    });
    let mut flat = message.to_owned();
    for (r, s) in RULES.iter() {
        flat = r.replace_all(&flat, *s).into_owned();
    }
    flat
}
pub fn diagnostic_message(message: &str) -> String {
    let flat = redact_diagnostic(message);
    let s = flat.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if s.is_empty() {
        "Operation could not be completed.".into()
    } else if s.len() > 4096 {
        format!(
            "{}…",
            String::from_utf8_lossy(&s.as_bytes()[..4090]).trim_end_matches('\u{fffd}')
        )
    } else {
        s.into()
    }
}
pub(crate) fn failure(id: &str, e: &Error) -> Value {
    let code = if felan_protocol::ERROR_CODES.contains(&e.code) || e.code == "host_blocked" {
        e.code
    } else {
        "unavailable"
    };
    json!({"v":1,"re":id,"outcome":"rejected","error":{"code":code,"message":diagnostic_message(&e.message),"retryable":false}})
}
fn indeterminate(id: &str) -> Value {
    json!({"v":1,"re":id,"outcome":"indeterminate","error":{"code":"indeterminate","message":"The operation started but its outcome is unknown. Inspect the current session before retrying.","retryable":false}})
}
fn record(st: &ControlStore, id: &str) -> Result<Value> {
    st.request(id)?
        .ok_or_else(|| Error::new("storage_failure", "Admitted request identity is missing."))
}
fn saved(r: &Value) -> Result<Value> {
    let v = wire::parse_server_envelope(&r["response"], r["op"].as_str())?;
    if v.get("re").is_none() || v["re"] != r["id"] {
        return Err(Error::new(
            "storage_failure",
            "Stored outcome identity is invalid.",
        ));
    }
    Ok(v)
}
fn retained(st: &mut ControlStore, r: &Value, id: &str) -> Result<Value> {
    if r["phase"] == "terminal" {
        return saved(r);
    }
    let v = if r["phase"] == "dispatch_intent" {
        indeterminate(id)
    } else {
        failure(
            id,
            &Error::new(
                "unavailable",
                "The daemon stopped before this request was dispatched.",
            ),
        )
    };
    Ok(st.finish_request(id, &v)?.value)
}
pub type RevisionHook = Arc<dyn Fn(&IndexMap<String, i64>) -> Result<()> + Send + Sync>;
pub struct Options {
    pub max_pending: usize,
    pub max_bytes: usize,
    pub committed: Option<RevisionHook>,
    pub dispatched: Option<RevisionHook>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            max_pending: limits::INFLIGHT_REQUESTS,
            max_bytes: limits::UNSENT_BYTES,
            committed: None,
            dispatched: None,
        }
    }
}
pub struct Command {
    pub request: Value,
    id: String,
    store: Arc<Mutex<ControlStore>>,
    hook: Option<RevisionHook>,
}
impl Command {
    pub fn assert_dispatch(&self) -> Result<()> {
        let st = self.store.lock().unwrap();
        if !st
            .request(&self.id)?
            .is_some_and(|r| r["phase"] == "intent")
        {
            return Err(Error::new(
                "already_resolved",
                "Request is no longer undispatched.",
            ));
        }
        Ok(())
    }
    pub fn dispatch<T>(&self, effect: impl FnOnce() -> T) -> Result<T> {
        self.assert_dispatch()?;
        let c = self.store.lock().unwrap().mark_dispatched(&self.id)?;
        if let Some(h) = &self.hook {
            h(&c.revisions)?;
        }
        self.store.lock().unwrap().assert_current()?;
        Ok(effect())
    }
}
pub enum HandlerError {
    Failed(Error),
    Withdrawn(Error),
}
impl From<Error> for HandlerError {
    fn from(e: Error) -> Self {
        Self::Failed(e)
    }
}
pub struct Outcome(BoxFuture<'static, Result<Value>>);
impl Outcome {
    pub fn ready(v: Value) -> Self {
        Self::pending(async { Ok(v) })
    }
    pub fn pending(f: impl Future<Output = Result<Value>> + Send + 'static) -> Self {
        Self(Box::pin(f))
    }
}
pub type Handler = Box<
    dyn for<'a> FnOnce(&'a Command) -> BoxFuture<'a, std::result::Result<Outcome, HandlerError>>
        + Send,
>;
#[cfg(unix)]
pub(crate) struct Route {
    pub owner: crate::session_threads::SessionOwner,
    pub reply: Option<crate::server::output::Reply>,
}
type Pending = watch::Receiver<Option<Result<Value>>>;
#[derive(Default)]
struct State {
    pending: HashMap<String, Pending>,
    lanes: HashMap<String, watch::Receiver<bool>>,
    bytes: usize,
    duplicates: usize,
}
impl State {
    fn settled(&mut self, id: &str, submission: &Pending, bytes: usize) {
        if self
            .pending
            .get(id)
            .is_some_and(|r| r.same_channel(submission))
        {
            self.pending.remove(id);
        }
        self.bytes -= bytes;
    }
}
struct Inner {
    store: Arc<Mutex<ControlStore>>,
    options: Options,
    state: Mutex<State>,
}
#[derive(Clone)]
pub struct OrderedAdmission(Arc<Inner>);
impl OrderedAdmission {
    pub fn new(store: Arc<Mutex<ControlStore>>, options: Options) -> Result<Self> {
        if !(2..=limits::INFLIGHT_REQUESTS).contains(&options.max_pending)
            || !(SAFETY_BYTES + 1..=limits::UNSENT_BYTES).contains(&options.max_bytes)
        {
            return Err(Error::new(
                "invalid_request",
                "Admission limits must preserve bounded safety capacity.",
            ));
        }
        Ok(Self(Arc::new(Inner {
            store,
            options,
            state: Mutex::new(State::default()),
        })))
    }
    pub(crate) async fn settle(&self) {
        let pending: Vec<_> = self
            .0
            .state
            .lock()
            .unwrap()
            .pending
            .values()
            .cloned()
            .collect();
        for mut request in pending {
            let _ = wait_result(&mut request).await;
        }
    }
    pub fn submit(
        &self,
        v: &Value,
        principal: &str,
        handler: Option<Handler>,
        committed: Option<RevisionHook>,
    ) -> Result<impl Future<Output = Result<Value>> + Send + 'static + use<>> {
        self.submit_inner(
            v,
            principal,
            handler,
            committed,
            #[cfg(unix)]
            None,
        )
    }

    #[cfg(unix)]
    pub(crate) fn submit_on(
        &self,
        v: &Value,
        principal: &str,
        handler: Option<Handler>,
        route: Route,
    ) -> Result<impl Future<Output = Result<Value>> + Send + 'static + use<>> {
        self.submit_inner(v, principal, handler, None, Some(route))
    }

    fn submit_inner(
        &self,
        v: &Value,
        principal: &str,
        handler: Option<Handler>,
        committed: Option<RevisionHook>,
        #[cfg(unix)] mut route: Option<Route>,
    ) -> Result<impl Future<Output = Result<Value>> + Send + 'static + use<>> {
        let inner = &self.0;
        let mut s = inner.state.lock().unwrap();
        let mut st = inner.store.lock().unwrap();
        st.assert_current()?;
        let principal = felan_protocol::parse_named("IdSchema", &json!(principal))?;
        let principal = principal.as_str().unwrap();
        let req = wire::parse_client_envelope(v)?;
        let op = req["op"].as_str().unwrap();
        if felan_protocol::operation_definition(op).is_none_or(|d| d.storage != "durable") {
            return Err(Error::new(
                "invalid_request",
                "Only durable commands enter ordered admission.",
            ));
        }
        let bytes = felan_json::to_string(&req).len() + principal.len();
        let safe = safety_operation(op);
        let limit = inner.options.max_bytes - if safe { 0 } else { SAFETY_BYTES };
        let id = req["id"].as_str().unwrap().to_owned();
        let (tx, rx) = oneshot::channel();
        #[cfg(unix)]
        let reply_id = route
            .as_ref()
            .and_then(|route| route.reply.as_ref())
            .map(|_| id.clone());
        if st.request(&id)?.is_some() {
            let r = st.admit(&req, principal, None)?.value;
            if let Some(mut pending) = s.pending.get(&id).cloned() {
                if s.duplicates >= inner.options.max_pending || s.bytes + bytes > limit {
                    return Err(Error::new(
                        "request_capacity",
                        "Too many retries are awaiting their original outcome.",
                    ));
                }
                s.duplicates += 1;
                s.bytes += bytes;
                let inner = inner.clone();
                tokio::spawn(async move {
                    let result = wait_result(&mut pending).await;
                    let mut s = inner.state.lock().unwrap();
                    s.duplicates -= 1;
                    s.bytes -= bytes;
                    let _ = tx.send(result);
                });
            } else {
                let _ = tx.send(retained(&mut st, &r, &id));
            }
        } else {
            if s.pending.len() >= inner.options.max_pending - usize::from(!safe)
                || s.bytes + bytes > limit
            {
                return Err(Error::new(
                    "request_capacity",
                    "Admission capacity reached; retry after pending work settles.",
                ));
            }
            let hook = committed.as_ref().or(inner.options.committed.as_ref());
            st.admit(
                &req,
                principal,
                Some(&mut |rev| {
                    if let Some(f) = hook {
                        Ok(f(rev)?)
                    } else {
                        Ok(())
                    }
                }),
            )?;
            let lane = req["session"].as_str().unwrap_or("").to_owned();
            let (tail, tail_rx) = watch::channel(false);
            let prev = s.lanes.insert(lane.clone(), tail_rx.clone());
            let (send, recv) = watch::channel(None);
            s.pending.insert(id.clone(), recv.clone());
            s.bytes += bytes;
            let inner = inner.clone();
            #[cfg(unix)]
            let (owner, reply) = route
                .take()
                .map_or((None, None), |route| (Some(route.owner), route.reply));
            #[cfg(unix)]
            let runtime = owner
                .as_ref()
                .map(crate::session_threads::SessionOwner::runtime);
            let job = async move {
                #[cfg(unix)]
                let _owner = owner;
                if let Some(mut prev) = prev {
                    let _ = prev.wait_for(|b| *b).await;
                }
                let prepared = inner.prepare(&id, req, handler).await;
                tail.send_replace(true);
                {
                    let mut s = inner.state.lock().unwrap();
                    if s.lanes.get(&lane).is_some_and(|r| r.same_channel(&tail_rx)) {
                        s.lanes.remove(&lane);
                    }
                }
                let result = match prepared {
                    Ok(Prepared::Withdrawn(v)) => Ok(v),
                    Ok(Prepared::Run(out, op)) => inner.finish(&id, &op, out.0.await),
                    Err(e) => Err(e),
                };
                {
                    let mut s = inner.state.lock().unwrap();
                    s.settled(&id, &recv, bytes);
                    send.send_replace(Some(result.clone()));
                }
                #[cfg(unix)]
                if let Some(reply) = reply {
                    reply.send(&id, &result).await;
                }
                let _ = tx.send(result);
            };
            #[cfg(unix)]
            if let Some(runtime) = runtime {
                runtime.spawn(job);
            } else {
                tokio::spawn(job);
            }
            #[cfg(not(unix))]
            tokio::spawn(job);
        }
        Ok(async move {
            let result = rx
                .await
                .map_err(|_| Error::new("unavailable", "Admission stopped before completion."))?;
            #[cfg(unix)]
            if let (
                Some(Route {
                    owner,
                    reply: Some(reply),
                }),
                Some(id),
            ) = (route, reply_id)
            {
                use crate::session_threads::on;
                return on(owner, async move {
                    reply.send(&id, &result).await;
                    result
                })
                .await;
            }
            result
        })
    }
}
async fn wait_result(r: &mut Pending) -> Result<Value> {
    r.wait_for(|v| v.is_some())
        .await
        .map_err(|_| Error::new("unavailable", "Admission stopped before completion."))?
        .as_ref()
        .unwrap()
        .clone()
}
enum Prepared {
    Withdrawn(Value),
    Run(Outcome, String),
}
impl Inner {
    async fn prepare(&self, id: &str, req: Value, handler: Option<Handler>) -> Result<Prepared> {
        let op = req["op"].as_str().unwrap().to_owned();
        {
            let mut st = self.store.lock().unwrap();
            let r = record(&st, id)?;
            if r["phase"] != "intent" {
                return Ok(Prepared::Run(
                    Outcome::ready(retained(&mut st, &r, id)?),
                    op,
                ));
            }
        }
        let cmd = Command {
            request: req,
            id: id.into(),
            store: self.store.clone(),
            hook: self
                .options
                .dispatched
                .clone()
                .or(self.options.committed.clone()),
        };
        cmd.assert_dispatch()?;
        let result = match handler {
            Some(f) => f(&cmd).await,
            None => Ok(Outcome::ready(failure(
                id,
                &Error::new("unavailable", "No handler is available for this operation."),
            ))),
        };
        self.store.lock().unwrap().assert_current()?;
        match result {
            Ok(out) => Ok(Prepared::Run(out, op)),
            Err(err) => {
                let mut st = self.store.lock().unwrap();
                let r = record(&st, id)?;
                let e = match err {
                    HandlerError::Withdrawn(e) if r["phase"] == "intent" => {
                        st.withdraw_request(id)?;
                        return Ok(Prepared::Withdrawn(failure(id, &e)));
                    }
                    HandlerError::Withdrawn(e) | HandlerError::Failed(e) => e,
                };
                Ok(Prepared::Run(Outcome::ready(failed(&r, id, &e)?), op))
            }
        }
    }
    fn finish(&self, id: &str, op: &str, response: Result<Value>) -> Result<Value> {
        let mut st = self.store.lock().unwrap();
        let r = record(&st, id)?;
        let v = response.and_then(|v| {
            let v = wire::parse_server_envelope(&v, Some(op))?;
            if v["re"] != id {
                return Err(Error::new(
                    "invalid_request",
                    "Outcome must identify its admitted request.",
                ));
            }
            if v["outcome"] == "accepted" && r["phase"] == "intent" {
                return Err(Error::new(
                    "invalid_request",
                    "Acceptance requires committed dispatch intent.",
                ));
            }
            Ok(v)
        });
        if r["phase"] == "terminal" {
            return saved(&r);
        }
        let v = match v {
            Ok(v) => v,
            Err(e) => failed(&r, id, &e)?,
        };
        Ok(st.finish_request(id, &v)?.value)
    }
}
fn failed(r: &Value, id: &str, e: &Error) -> Result<Value> {
    if r["phase"] == "terminal" {
        saved(r)
    } else if r["phase"] == "dispatch_intent" {
        Ok(indeterminate(id))
    } else {
        Ok(failure(id, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settling_withdrawal_keeps_resubmission() {
        let (_, original) = watch::channel(None);
        let (_, next) = watch::channel(None);
        let mut state = State {
            bytes: 512,
            ..Default::default()
        };
        state.pending.insert("id".into(), next.clone());
        state.settled("id", &original, 256);
        assert!(state.pending["id"].same_channel(&next));
        state.settled("id", &next, 256);
        assert!(state.pending.is_empty());
        assert_eq!(state.bytes, 0);
    }
}
