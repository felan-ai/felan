#[cfg(unix)]
mod service;
#[cfg(unix)]
pub use service::*;

use crate::{
    Error, Result,
    admission::{Command, Handler, Outcome, diagnostic_message},
};
use async_trait::async_trait;
use felan_models::CancellationToken;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Stop,
    Restart,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Drain,
    Force,
    Hold,
}
#[derive(Clone, Copy, Default)]
pub struct Activity {
    pub runs: u64,
    pub work: u64,
    pub questions: u64,
    pub processes: u64,
}
#[async_trait]
pub trait LifecycleHost: Send + Sync {
    fn assert_identity(&self, expected: &Value) -> Result<()>;
    fn begin_drain(&self) -> Result<()>;
    fn end_drain(&self) -> Result<()>;
    fn supports_hold(&self) -> bool {
        false
    }
    fn supports_hold_runs(&self) -> bool {
        false
    }
    fn restoring(&self) -> bool {
        false
    }
    fn hold_admission(&self) -> Result<()> {
        Err(unavailable_hold())
    }
    async fn activity(&self) -> Result<Activity> {
        Err(unavailable_hold())
    }
    async fn hold_runs(&self, _signal: CancellationToken) -> Result<u64> {
        Err(unavailable_hold())
    }
    fn can_retry(&self) -> bool {
        false
    }
    fn record(&self, _event: &'static str) -> Result<()> {
        Ok(())
    }
    fn on_blocked(&self, _blocked: &Value) {}
    async fn settle(&self, mode: Mode, signal: CancellationToken) -> Result<()>;
    async fn complete(&self, action: Action) -> Result<()>;
}
fn unavailable_hold() -> Error {
    Error::new("unavailable", "This daemon cannot hold admission.")
}
fn rejection(code: &'static str) -> Error {
    Error::new(code, "Operation unavailable or rejected.")
}
#[derive(Clone)]
struct Pending {
    id: String,
    action: Action,
    mode: Mode,
    token: CancellationToken,
    held: Option<Value>,
    generation: u64,
}
struct Inner {
    state: &'static str,
    pending: Option<Pending>,
    blocked: Option<Value>,
    generation: u64,
    completing: bool,
}
#[derive(Clone)]
pub struct HostLifecycle {
    host: Arc<dyn LifecycleHost>,
    inner: Arc<Mutex<Inner>>,
    timeout: Duration,
    hold_ms: u64,
    stopped: watch::Sender<Option<Action>>,
}
impl HostLifecycle {
    pub fn new(host: Arc<dyn LifecycleHost>, timeout_ms: u64, hold_ms: u64) -> Result<Self> {
        if !(1..=120000).contains(&timeout_ms) {
            return Err(Error::new("invalid_request", "Invalid drain deadline."));
        }
        if !(1..=600000).contains(&hold_ms) {
            return Err(Error::new("invalid_request", "Invalid hold deadline."));
        }
        Ok(Self {
            host,
            inner: Arc::new(Mutex::new(Inner {
                state: "ready",
                pending: None,
                blocked: None,
                generation: 0,
                completing: false,
            })),
            timeout: Duration::from_millis(timeout_ms),
            hold_ms,
            stopped: watch::channel(None).0,
        })
    }
    pub fn state(&self) -> &'static str {
        self.inner.lock().unwrap().state
    }
    pub fn held(&self) -> Option<Value> {
        self.inner.lock().unwrap().pending.as_ref()?.held.clone()
    }
    pub fn blocked(&self) -> Option<Value> {
        self.inner.lock().unwrap().blocked.clone()
    }
    pub fn modes(&self) -> Vec<&'static str> {
        let mut modes = vec!["drain", "force"];
        if self.host.supports_hold() {
            modes.push("hold");
        }
        modes
    }
    pub fn holds_runs(&self) -> bool {
        self.host.supports_hold() && self.host.supports_hold_runs()
    }
    pub async fn stopped(&self) -> Action {
        *self
            .stopped
            .subscribe()
            .wait_for(Option::is_some)
            .await
            .expect("sender lives with lifecycle")
            .as_ref()
            .unwrap()
    }
    fn clear(inner: &mut Inner) {
        if let Some(p) = inner.pending.take() {
            p.token.cancel();
        }
        inner.generation += 1;
    }
    fn block_locked(&self, i: &mut Inner, error: Error, step: &str, retryable: bool) {
        Self::clear(i);
        i.completing = false;
        let msg = diagnostic_message(&format!("Error: {}", error.message));
        let mut end = msg.len().min(1000);
        while !msg.is_char_boundary(end) {
            end -= 1;
        }
        let blocked = json!({"recoverable":retryable && self.host.can_retry(),"since":now(),"message":&msg[..end],"step":step,"pid":std::process::id()});
        i.state = "blocked";
        i.blocked = Some(blocked.clone());
        self.host.on_blocked(&blocked);
        let _ = self.host.record("drain_blocked");
    }
    pub fn block(&self, error: Error, step: &str) {
        self.block_locked(&mut self.inner.lock().unwrap(), error, step, false);
    }
    fn block_for_ownership_loss(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let was_ready = inner.state == "ready";
        self.block_locked(
            &mut inner,
            Error::new("ownership_lost", "Daemon ownership was lost."),
            "ownership-lost",
            false,
        );
        was_ready
    }
    fn blocked_error(&self, b: &Value, work: bool) -> Error {
        let recovery = if b["recoverable"] == true {
            if work {
                "Retry the stop or restart with force."
            } else {
                "Retry with force to finish cleanup."
            }
            .to_owned()
        } else {
            let pid = std::process::id();
            format!(
                "Cleanup cannot be retried safely; force-terminate the daemon process {pid} (kill -9 {pid})."
            )
        };
        Error::new(
            "host_blocked",
            if work {
                format!(
                    "The daemon is blocked after an incomplete shutdown and refuses new work. {recovery}"
                )
            } else {
                format!(
                    "The daemon is blocked after an incomplete shutdown at {}: {} {recovery}",
                    b["step"].as_str().unwrap(),
                    b["message"].as_str().unwrap()
                )
            },
        )
    }
    pub fn blocked_work_error(&self) -> Option<Error> {
        self.blocked().map(|b| self.blocked_error(&b, true))
    }
    fn reopen(&self, i: &mut Inner, reason: &str, step: &str) -> bool {
        if let Some(p) = &i.pending {
            p.token.cancel();
        }
        if self.host.end_drain().is_err() {
            self.block_locked(i, Error::new("host_blocked", reason), step, false);
            return false;
        }
        Self::clear(i);
        i.state = "ready";
        i.blocked = None;
        true
    }
    pub fn handler(&self) -> Handler {
        let lc = self.clone();
        Box::new(move |cmd| Box::pin(async move { lc.prepare(cmd).map_err(Into::into) }))
    }
    fn prepare(&self, cmd: &Command) -> Result<Outcome> {
        let req = &cmd.request;
        let id = req["id"]
            .as_str()
            .ok_or_else(|| rejection("invalid_request"))?;
        let action = match req["op"].as_str() {
            Some("host.stop") => Action::Stop,
            Some("host.restart") => Action::Restart,
            _ => return Err(rejection("invalid_request")),
        };
        self.host.assert_identity(&req["params"]["expected"])?;
        let mode = match req["params"]["mode"].as_str() {
            Some("force") => Mode::Force,
            Some("hold") => Mode::Hold,
            Some("drain") => Mode::Drain,
            _ => return Err(rejection("invalid_request")),
        };
        let mut i = self.inner.lock().unwrap();
        if i.state == "stopped" {
            return Err(rejection("unavailable"));
        }
        if let Some(b) = i.blocked.as_mut() {
            if mode == Mode::Force && b["recoverable"] == true && !self.host.can_retry() {
                b["recoverable"] = false.into();
            }
            if mode != Mode::Force || b["recoverable"] != true {
                return Err(self.blocked_error(b, false));
            }
        }
        if i.completing {
            return Err(rejection("busy"));
        }
        let limit = req["params"]["stepTimeoutMs"].as_u64();
        if limit.is_some() && mode != Mode::Hold {
            return Err(Error::new(
                "invalid_request",
                "stepTimeoutMs applies only to mode hold.",
            ));
        }
        if mode == Mode::Hold {
            if let Some(p) = &i.pending
                && p.action == action
                && p.mode == mode
                && let Some(h) = &p.held
            {
                cmd.dispatch(|| ())?;
                return Ok(Outcome::ready(accepted(id, Some(h))));
            }
            if i.state != "ready" {
                return Err(Error::new(
                    "busy",
                    "The daemon is already stopping or restarting.",
                ));
            }
            if self.host.restoring() {
                return Err(Error::new(
                    "busy",
                    "The daemon is still continuing the runs its previous run held.",
                ));
            }
            if !self.host.supports_hold() {
                return Err(unavailable_hold());
            }
        } else if let Some(p) = &i.pending
            && p.mode != Mode::Hold
            && (p.action != action || (p.mode == Mode::Force && mode != Mode::Force))
        {
            return Err(rejection("busy"));
        }
        let result = cmd.dispatch(|| {
            if mode == Mode::Hold {
                self.host.hold_admission()
            } else {
                self.host.begin_drain()
            }
        })?;
        if let Err(e) = result {
            self.block_locked(&mut i, e.clone(), "begin-drain", false);
            return Err(e);
        }
        if i.pending
            .as_ref()
            .is_some_and(|p| p.mode == mode && p.action == action)
            && mode != Mode::Hold
        {
            return Ok(Outcome::ready(accepted(id, None)));
        }
        Self::clear(&mut i);
        let p = Pending {
            id: id.into(),
            mode,
            action,
            held: None,
            token: CancellationToken::new(),
            generation: i.generation,
        };
        i.state = "draining";
        i.blocked = None;
        i.pending = Some(p.clone());
        if mode == Mode::Hold {
            let host = self.clone();
            return Ok(Outcome::pending(async move {
                Ok(host.prepare_hold(p, limit.unwrap_or(180000)).await)
            }));
        }
        if let Err(e) = self.host.record(if action == Action::Stop {
            "stop_requested"
        } else {
            "restart_requested"
        }) {
            self.block_locked(&mut i, e.clone(), "begin-drain", false);
            return Err(e);
        }
        Ok(Outcome::ready(accepted(id, None)))
    }
    async fn prepare_hold(&self, p: Pending, limit: u64) -> Value {
        let replaced = || {
            denied(
                &p.id,
                Error::new("busy", "Another stop or restart replaced the hold."),
            )
        };
        let observed = timeout(Duration::from_secs(10), self.host.activity())
            .await
            .unwrap_or_else(|_| {
                Err(Error::new(
                    "unavailable",
                    "Daemon activity could not be read in time.",
                ))
            });
        if p.token.is_cancelled() {
            return replaced();
        }
        let holding_runs = self.holds_runs();
        let mut parked = false;
        let runs = match observed {
            Ok(a) if a.runs != 0 && holding_runs && a.questions == 0 && a.processes == 0 => {
                parked = true;
                let waiting = self.host.hold_runs(p.token.clone());
                tokio::pin!(waiting);
                let mut expired = false;
                let result = tokio::select! {
                    result = &mut waiting => result,
                    _ = sleep(Duration::from_millis(limit)) => {
                        expired = true;
                        p.token.cancel();
                        waiting.await
                    }
                };
                result.map_err(|e| Error::new("hold_cancelled", if expired {
                    format!("A run did not reach the end of its step within {limit} ms. The hold was cancelled, held runs continued and admission reopened.")
                } else {format!("The hold was cancelled before every run held: {}", e.message)}))
            }
            Ok(a) if a.runs != 0 || a.work != 0 => Err(Error::new(
                "busy",
                if a.runs != 0 && holding_runs && (a.questions > 0 || a.processes > 0) {
                    format!(
                        "The daemon has {} questions waiting for a person and {} live processes; a run held now could not reach the end of its step.",
                        a.questions, a.processes
                    )
                } else {
                    format!(
                        "The daemon has {} active runs and {} units of interruptible work; it holds only while idle.",
                        a.runs, a.work
                    )
                },
            )),
            Ok(_) => Ok(0),
            Err(e) => Err(Error::new("unavailable", e.message)),
        };
        let mut i = self.inner.lock().unwrap();
        if i.generation != p.generation {
            return replaced();
        }
        let count = match runs {
            Ok(n) => n,
            Err(e) => {
                let reason = if parked {
                    "Admission could not reopen after a cancelled hold."
                } else {
                    "Admission could not reopen after a refused hold."
                };
                let reopened = self.reopen(&mut i, reason, "end-drain");
                return denied(
                    &p.id,
                    if reopened {
                        e
                    } else {
                        Error::new("host_blocked", reason)
                    },
                );
            }
        };
        if let Err(e) = self.host.begin_drain() {
            self.block_locked(&mut i, e, "begin-drain", false);
            return denied(
                &p.id,
                Error::new("host_blocked", "The daemon could not close admission."),
            );
        }
        let since = now();
        let mut h = json!({"action":p.action,"since":since,"until":since+self.hold_ms});
        if holding_runs {
            h["runs"] = count.into();
        }
        i.pending.as_mut().unwrap().held = Some(h.clone());
        accepted(&p.id, Some(&h))
    }
    pub fn after_response(&self, id: &str, committed: bool) {
        let mut i = self.inner.lock().unwrap();
        let Some(p) = i.pending.as_mut().filter(|p| p.id == id && !id.is_empty()) else {
            return;
        };
        if !committed {
            if self.reopen(
                &mut i,
                "Management outcome could not be committed.",
                "management-response",
            ) {
                let _ = self.host.record("drain_cancelled");
            }
            return;
        }
        p.id.clear();
        let p = p.clone();
        let lc = self.clone();
        tokio::spawn(async move {
            if p.mode == Mode::Hold {
                let _ = lc.host.record("hold_started");
                let until = p
                    .held
                    .as_ref()
                    .and_then(|h| h["until"].as_u64())
                    .unwrap_or_default();
                tokio::select! {_=p.token.cancelled()=>return,_=sleep(Duration::from_millis(until.saturating_sub(now())))=>{}}
                let mut i = lc.inner.lock().unwrap();
                if i.generation == p.generation
                    && lc.reopen(
                        &mut i,
                        "Admission could not reopen after the hold expired.",
                        "end-drain",
                    )
                {
                    let _ = lc.host.record("hold_expired");
                }
            } else {
                lc.finish(p).await;
            }
        });
    }
    async fn finish(&self, p: Pending) {
        let r = tokio::select! {_=p.token.cancelled()=>return,r=timeout(self.timeout,self.host.settle(p.mode,p.token.clone()))=>r};
        {
            let mut i = self.inner.lock().unwrap();
            if i.generation != p.generation {
                return;
            }
            match r {
                Err(_) => {
                    self.block_locked(
                        &mut i,
                        Error::new("unavailable", "Settlement deadline exceeded."),
                        "settlement-deadline",
                        false,
                    );
                    return;
                }
                Ok(Err(e)) => {
                    self.block_locked(&mut i, e, "settlement", true);
                    return;
                }
                Ok(Ok(())) => {
                    i.completing = true;
                    if let Err(e) = self.host.record("releasing") {
                        self.block_locked(&mut i, e, "release", false);
                        return;
                    }
                }
            }
        }
        let r = self.host.complete(p.action).await;
        let mut i = self.inner.lock().unwrap();
        if i.generation != p.generation {
            return;
        }
        match r {
            Ok(()) => {
                Self::clear(&mut i);
                i.state = "stopped";
                self.stopped.send_replace(Some(p.action));
            }
            Err(e) => self.block_locked(&mut i, e, "release", false),
        }
    }
}
fn accepted(id: &str, held: Option<&Value>) -> Value {
    let mut result = json!({"state":"draining"});
    if let Some(h) = held {
        result["held"] = h.clone();
    }
    json!({"v":1,"re":id,"outcome":"accepted","result":result})
}
fn denied(id: &str, e: Error) -> Value {
    json!({"v":1,"re":id,"outcome":"rejected","error":{"code":e.code,"message":e.message,"retryable":false}})
}

#[cfg(all(test, unix))]
#[path = "../tests/lifecycle/checks.rs"]
mod tests;
