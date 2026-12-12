use super::{
    InvocationCache, InvocationError,
    cli::{self, CliResult, Options, Scope},
    installer::Invocation,
    js_whitespace,
};
use async_trait::async_trait;
use felan_agent::ToolUpdate;
use felan_extension::{ExtensionContext, services::ServiceContract};
use felan_runtime::{AgentRuntime, CancellationToken};
use futures::{
    FutureExt,
    future::{BoxFuture, join_all},
};
use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, LazyLock, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tokio::{
    runtime::Handle,
    sync::{Mutex as AsyncMutex, mpsc, oneshot, watch},
};
use url::Url;

pub static BROWSER_AUTHORIZATION_SERVICE: LazyLock<
    ServiceContract<dyn BrowserAuthorizationService>,
> = LazyLock::new(|| {
    ServiceContract::new("felan.browser.authorization", 1).expect("static browser service key")
});
#[async_trait]
pub trait BrowserAuthorizationService: Send + Sync {
    async fn check_execution(&self) -> Result<(), String> {
        Ok(())
    }
    async fn authorize(&self, request: Request) -> Result<HostOutcome, String>;
}
pub enum HostOutcome {
    Authorized,
    Cancelled,
    Unavailable(Option<String>),
}
pub struct Connection {
    pub port: i64,
    pub web_socket_path: String,
}
#[async_trait]
pub trait Lease: Send + Sync {
    fn signal(&self) -> CancellationToken;
    async fn close(&self) -> Result<(), String>;
}
#[derive(Serialize)]
pub struct AttachmentResult {
    pub ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
pub type Attach = Arc<
    dyn Fn(Connection, Option<Arc<dyn Lease>>) -> BoxFuture<'static, AttachmentResult>
        + Send
        + Sync,
>;
pub struct Request {
    pub origin: String,
    pub reason: String,
    pub authorization_policy: String,
    pub context: ExtensionContext,
    pub signal: CancellationToken,
    pub attach: Attach,
}
#[derive(Clone)]
pub(crate) struct Outcome {
    pub state: &'static str,
    pub message: Option<String>,
    pub reused: bool,
}
impl Outcome {
    fn new(state: &'static str, message: Option<&str>) -> Self {
        Self {
            state,
            message: message.map(str::to_owned),
            reused: false,
        }
    }
}
pub(super) fn strip_controls(value: &str) -> std::borrow::Cow<'_, str> {
    static CONTROLS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]+").expect("valid regex"));
    CONTROLS.replace_all(value, " ")
}

fn host_message(value: &str) -> Option<String> {
    let cleaned = strip_controls(value);
    let message = cleaned.trim_matches(js_whitespace);
    (!message.is_empty() && message.encode_utf16().take(501).count() <= 500)
        .then(|| message.to_owned())
}

#[derive(Copy, Clone, PartialEq, Default)]
enum Phase {
    #[default]
    Pending,
    Authorized,
    Blocked,
    Revoked,
}
#[derive(Default)]
struct Mutable {
    phase: Phase,
    attempted: bool,
    started: bool,
    verified: bool,
    clean: Option<bool>,
    leases: Vec<Arc<dyn Lease>>,
    generation: u64,
}
pub(crate) struct Attachment {
    root: Scope,
    pub scope: Scope,
    pub endpoint: OnceLock<String>,
    pub signal: CancellationToken,
    lease: OnceLock<Arc<dyn Lease>>,
    invocation: OnceLock<Invocation>,
    dependency_failure: OnceLock<String>,
    inner: Mutex<Mutable>,
    open: AsyncMutex<()>,
    cleanup: AsyncMutex<()>,
    answer: watch::Sender<Option<Outcome>>,
}
impl Attachment {
    fn phase(&self) -> Phase {
        self.inner.lock().unwrap().phase
    }
    pub fn disconnected(&self) -> bool {
        self.signal.is_cancelled() || self.lease.get().is_some_and(|l| l.signal().is_cancelled())
    }
}
#[derive(Clone)]
pub(crate) struct Attachments {
    rt: Arc<dyn AgentRuntime>,
    host: Option<Arc<dyn BrowserAuthorizationService>>,
    policy: String,
    cache: Arc<InvocationCache>,
    history: Arc<Mutex<Vec<Arc<Attachment>>>>,
    closed: Arc<AtomicBool>,
}
impl Attachments {
    pub fn new(
        rt: Arc<dyn AgentRuntime>,
        host: Option<Arc<dyn BrowserAuthorizationService>>,
        policy: String,
        cache: Arc<InvocationCache>,
    ) -> Self {
        Self {
            rt,
            host,
            policy,
            cache,
            history: Default::default(),
            closed: Default::default(),
        }
    }
    fn history(&self, root: &Scope) -> Vec<Arc<Attachment>> {
        self.history
            .lock()
            .unwrap()
            .iter()
            .filter(|a| a.root == *root)
            .cloned()
            .collect()
    }
    fn current_generation(&self, a: &Arc<Attachment>) -> bool {
        let h = self.history(&a.root);
        !self.closed.load(SeqCst)
            && !a.disconnected()
            && h.last().is_some_and(|v| Arc::ptr_eq(v, a))
            && h.iter()
                .rev()
                .skip(1)
                .all(|p| p.inner.lock().unwrap().clean == Some(true))
            && matches!(a.phase(), Phase::Pending | Phase::Authorized)
    }
    pub fn current(&self, root: &Scope) -> Result<Option<Arc<Attachment>>, String> {
        if self.closed.load(SeqCst) {
            return Err("Browser session is closed.".into());
        }
        let a = self.history(root).pop();
        if let Some(a) = &a {
            self.assert_active(a)?
        }
        Ok(a)
    }
    pub fn assert_active(&self, a: &Arc<Attachment>) -> Result<(), String> {
        if self.current_generation(a) && a.phase() == Phase::Authorized {
            Ok(())
        } else {
            Err("Existing-browser authorization is inactive or quarantined; authorize again before using browser.".into())
        }
    }
    pub async fn status(&self, root: &Scope) -> Outcome {
        let mut h = self.history(root);
        let Some(a) = h.pop() else {
            return Outcome::new("idle", None);
        };
        if h.iter()
            .any(|a| a.inner.lock().unwrap().clean != Some(true))
        {
            return Outcome::new(
                "unavailable",
                Some("Previous browser cleanup is unconfirmed."),
            );
        }
        match a.phase() {
            Phase::Authorized if !a.disconnected() => Outcome::new("authorized", None),
            Phase::Revoked if a.inner.lock().unwrap().clean != Some(true) => Outcome::new(
                "unavailable",
                Some("Browser access is blocked, but cleanup is unconfirmed."),
            ),
            Phase::Revoked => Outcome::new("revoked", None),
            _ => Outcome::new("blocked", None),
        }
    }
    pub async fn authorize(
        &self,
        root: &Scope,
        origin: &str,
        context: &ExtensionContext,
        caller: &CancellationToken,
        reason: &str,
        update: &ToolUpdate<'_>,
    ) -> Outcome {
        let Some(host) = self.host.clone() else {
            return Outcome::new(
                "unavailable",
                Some("Existing-browser authorization is unavailable in this host."),
            );
        };
        let (a, leader) = {
            let mut h = self.history.lock().unwrap();
            if self.closed.load(SeqCst) || caller.is_cancelled() {
                return Outcome::new("cancelled", None);
            }
            let mut previous = h.iter().rev().filter(|v| &v.root == root);
            let last = previous.next();
            let unclean = previous.any(|a| a.inner.lock().unwrap().clean != Some(true));
            match last {
                Some(p) if p.phase() == Phase::Pending => (p.clone(), false),
                Some(p) if p.phase() == Phase::Authorized && !p.disconnected() && !unclean => {
                    return Outcome {
                        reused: true,
                        ..Outcome::new("authorized", None)
                    };
                }
                Some(p) if unclean || p.inner.lock().unwrap().clean != Some(true) => {
                    return Outcome::new(
                        "unavailable",
                        Some(
                            "Previous browser cleanup is unconfirmed. Revoke again before requesting authorization.",
                        ),
                    );
                }
                _ => {
                    let a = Arc::new(Attachment {
                        root: root.clone(),
                        scope: cli::attachment_scope(self.rt.as_ref(), &context.session_id),
                        endpoint: Default::default(),
                        signal: CancellationToken::new(),
                        lease: Default::default(),
                        invocation: Default::default(),
                        dependency_failure: Default::default(),
                        inner: Default::default(),
                        open: Default::default(),
                        cleanup: Default::default(),
                        answer: watch::channel(None).0,
                    });
                    h.push(a.clone());
                    (a, true)
                }
            }
        };
        let mut answer = a.answer.subscribe();
        let (progress, mut pending) = mpsc::channel::<oneshot::Sender<()>>(1);
        if leader {
            let mgr = self.clone();
            let att = a.clone();
            let origin = origin.to_owned();
            let context = context.clone();
            let reason = reason.to_owned();
            let caller = caller.clone();
            tokio::spawn(async move {
                let callback = {
                    let mgr = mgr.clone();
                    let a = att.clone();
                    let origin = origin.clone();
                    let owner = Handle::current();
                    Arc::new(move |connection, lease: Option<Arc<dyn Lease>>| {
                        let mgr = mgr.clone();
                        let a = a.clone();
                        let origin = origin.clone();
                        let owner = owner.clone();
                        let progress = progress.clone();
                        async move {
                            if Handle::try_current().is_ok_and(|current| current.id() == owner.id()) {
                                return mgr.attach(&a, &origin, connection, lease, &progress).await;
                            }
                            let attached_lease = lease.clone();
                            match owner
                                .spawn(async move { mgr.attach(&a, &origin, connection, attached_lease, &progress).await })
                                .await
                            {
                                Ok(result) => result,
                                Err(_) => {
                                    if let Some(lease) = lease {
                                        let _ = timeout(Duration::from_secs(5), lease.close()).await;
                                    }
                                    AttachmentResult {
                                        ready: false,
                                        reason: Some("Chrome attachment is no longer available for this request.".into()),
                                    }
                                }
                            }
                        }
                        .boxed()
                    })
                };
                let request = Request {
                    origin,
                    reason,
                    authorization_policy: mgr.policy.clone(),
                    context,
                    signal: att.signal.clone(),
                    attach: callback,
                };
                // A late host callback must still reject and close its lease after cancellation.
                let mut work = tokio::spawn(async move { host.authorize(request).await });
                let response = tokio::select! {biased; _=caller.cancelled()=>None,_=att.signal.cancelled()=>None,_=sleep(Duration::from_secs(120))=>None,r=&mut work=>r.ok().and_then(Result::ok)};
                let accepted = matches!(response, Some(HostOutcome::Authorized))
                    && mgr.current_generation(&att)
                    && att.inner.lock().unwrap().verified;
                let result = if accepted {
                    let mut m = att.inner.lock().unwrap();
                    if m.phase == Phase::Pending && !att.disconnected() {
                        m.phase = Phase::Authorized;
                        Outcome::new("authorized", None)
                    } else {
                        Outcome::new(
                            "unavailable",
                            Some("Chrome authorization could not be completed."),
                        )
                    }
                } else {
                    let aborted = att.signal.is_cancelled();
                    let cancelled = caller.is_cancelled()
                        || mgr.closed.load(SeqCst)
                        || att.phase() == Phase::Revoked
                        || matches!(response, Some(HostOutcome::Cancelled));
                    mgr.invalidate(&att).await;
                    if cancelled {
                        Outcome::new(
                            "cancelled",
                            Some("Existing-browser authorization was cancelled."),
                        )
                    } else if let Some(message) = att.dependency_failure.get() {
                        Outcome::new("unavailable", Some(message))
                    } else if response.is_none() || aborted {
                        Outcome::new(
                            "unavailable",
                            Some("Chrome authorization could not be completed."),
                        )
                    } else {
                        let message = match response {
                            Some(HostOutcome::Unavailable(Some(message))) => host_message(&message),
                            _ => None,
                        };
                        Outcome {
                            message: Some(message.unwrap_or_else(|| {
                                "Chrome authorization did not complete a verified attachment."
                                    .into()
                            })),
                            ..Outcome::new("unavailable", None)
                        }
                    }
                };
                att.answer.send_replace(Some(result));
            });
        }
        let wait = async {
            answer
                .wait_for(Option::is_some)
                .await
                .expect("attempt owns sender")
                .clone()
                .expect("authorization settled")
        };
        if leader {
            tokio::pin!(wait);
            tokio::select! {
                r = pending.recv() => {
                    if let Some(ack) = r {
                        super::tool::install_update(update, json!({"operation":"authorize","state":"pending"}));
                        let _ = ack.send(());
                    }
                    wait.await
                }
                r = &mut wait => r,
            }
        } else {
            tokio::select! {_ = caller.cancelled()=>Outcome::new("cancelled",Some("This authorization request was cancelled.")),r=wait=>r}
        }
    }
    async fn attach(
        &self,
        a: &Arc<Attachment>,
        origin: &str,
        connection: Connection,
        lease: Option<Arc<dyn Lease>>,
        progress: &mpsc::Sender<oneshot::Sender<()>>,
    ) -> AttachmentResult {
        let denied = |reason: &str| AttachmentResult {
            ready: false,
            reason: Some(reason.into()),
        };
        let current = self.current_generation(a);
        let first = {
            let mut m = a.inner.lock().unwrap();
            let first =
                current && !m.attempted && m.phase == Phase::Pending && !a.signal.is_cancelled();
            if first
                && let Some(l) = &lease
                && !l.signal().is_cancelled()
            {
                let _ = a.lease.set(l.clone());
            }
            m.attempted = true;
            first
        };
        if !first {
            if let Some(l) = lease
                && !a.lease.get().is_some_and(|old| Arc::ptr_eq(old, &l))
            {
                self.reject_lease(a, l).await;
            }
            return denied("Chrome attachment is no longer available for this request.");
        }
        let Some(l) = lease else {
            return denied("The host must provide a revocable single-connection browser lease.");
        };
        if a.lease.get().is_none() {
            self.reject_lease(a, l).await;
            return denied("The host must provide a revocable single-connection browser lease.");
        }
        let signal = l.signal();
        let stop = a.signal.clone();
        let mgr = self.clone();
        let att = a.clone();
        tokio::spawn(async move {
            tokio::select! {biased;_=stop.cancelled()=>{},_=signal.cancelled()=>{mgr.invalidate(&att).await;}}
        });
        let native = async {
            let p = &connection.web_socket_path;
            if !(1..=65535).contains(&connection.port)
                || p.len() > 4096
                || !(p == "/devtools/browser"
                    || ["/devtools/browser/", "/felan-browser/"]
                        .iter()
                        .any(|prefix| {
                            p.strip_prefix(prefix).is_some_and(|s| {
                                !matches!(s, "" | "." | "..")
                                    && s.bytes().all(|c| {
                                        c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')
                                    })
                            })
                        }))
            {
                return Err("Invalid connection".into());
            }
            let endpoint = format!("ws://127.0.0.1:{}{}", connection.port, p);
            let _ = a.endpoint.set(endpoint.clone());
            let inv = match self
                .cache
                .get(&a.signal, async || {
                    let (ack, delivered) = oneshot::channel();
                    progress
                        .send(ack)
                        .await
                        .map_err(|_| "Authorization request is no longer active.")?;
                    delivered
                        .await
                        .map_err(|_| "Authorization request is no longer active.".to_owned())
                })
                .await
            {
                Ok(inv) => inv,
                Err(InvocationError::Setup(message)) => {
                    let _ = a.dependency_failure.set(message.clone());
                    return Err(message);
                }
                Err(error) => return Err(error.into()),
            };
            {
                let _open = a.open.lock().await;
                if !self.current_generation(a) {
                    return Err("Inactive attachment".into());
                }
                let _ = a.invocation.set(inv.clone());
                a.inner.lock().unwrap().started = true;
                let r = cli::run(
                    self.rt.as_ref(),
                    &inv,
                    &[
                        "open",
                        origin,
                        "--cdp",
                        &endpoint,
                        "--pin-tab",
                        "--no-auto-dialog",
                        "--no-webmcp",
                    ]
                    .map(str::to_owned),
                    &a.scope,
                    Options {
                        internal_attachment: true,
                        timeout_ms: Some(120000),
                        signal: Some(&a.signal),
                        ..Default::default()
                    },
                )
                .await?;
                success_data(&r)?;
            }
            let read = |cmd: [&'static str; 2]| {
                let inv = &inv;
                let endpoint = &endpoint;
                async move {
                    if !self.current_generation(a) {
                        return Err("Inactive attachment".into());
                    }
                    self.cache.guard().await?;
                    if !self.current_generation(a) {
                        return Err("Inactive attachment".into());
                    }
                    success_data(
                        &cli::run(
                            self.rt.as_ref(),
                            inv,
                            &cmd.map(str::to_owned),
                            &a.scope,
                            Options {
                                internal_attachment: true,
                                signal: Some(&a.signal),
                                timeout_ms: Some(15000),
                                endpoint: (cmd[0] != "session").then_some(endpoint.as_str()),
                                ..Default::default()
                            },
                        )
                        .await?,
                    )
                }
            };
            let info = read(["session", "info"]).await?;
            let pid = info["pid"].as_f64();
            if info["active"] != true
                || info["runtime"]["browserLaunched"] != true
                || !pid.is_some_and(|v| v > 0.0 && v <= 9_007_199_254_740_991.0 && v.fract() == 0.0)
                || info["runtime"]["backgroundPid"].as_f64() != pid
                || !info["runtimeError"].is_null()
            {
                return Err("Invalid daemon".into());
            }
            if read(["get", "cdp-url"]).await?["cdpUrl"] != endpoint {
                return Err("Invalid endpoint".into());
            }
            let pages = read(["tab", "list"]).await?;
            let mut tabs = pages["tabs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|t| t["active"] == true);
            let Some(tab) = tabs.next() else {
                return Err("No active tab".into());
            };
            if tabs.next().is_some()
                || tab["targetId"].as_str().is_none_or(str::is_empty)
                || !safe_url(&tab["url"])
            {
                return Err("Invalid tab".into());
            }
            if !safe_url(&read(["get", "url"]).await?["url"]) || !self.current_generation(a) {
                return Err("Inactive target".into());
            }
            Ok::<_, String>(())
        }
        .await;
        if native.is_ok() {
            a.inner.lock().unwrap().verified = true;
            AttachmentResult {
                ready: true,
                reason: None,
            }
        } else {
            self.invalidate(a).await;
            denied(a.dependency_failure.get().map_or(
                "Chrome did not complete the verified existing-browser connection.",
                String::as_str,
            ))
        }
    }
    async fn reject_lease(&self, a: &Arc<Attachment>, lease: Arc<dyn Lease>) {
        {
            let mut m = a.inner.lock().unwrap();
            if !m.leases.iter().any(|p| Arc::ptr_eq(p, &lease)) {
                m.leases.push(lease);
            }
            m.generation += 1;
            m.clean = None;
            if m.phase != Phase::Revoked {
                m.phase = Phase::Blocked;
            }
        }
        a.signal.cancel();
        if !self.cleanup(a, true).await
            && let Some(current) = self.history(&a.root).pop()
            && !Arc::ptr_eq(a, &current)
        {
            self.invalidate(&current).await;
        }
    }
    pub async fn invalidate(&self, a: &Arc<Attachment>) -> bool {
        {
            let mut m = a.inner.lock().unwrap();
            if m.phase != Phase::Revoked {
                m.phase = Phase::Blocked;
            }
        }
        a.signal.cancel();
        self.cleanup(a, false).await
    }
    async fn cleanup(&self, a: &Arc<Attachment>, retry: bool) -> bool {
        let generation = a.inner.lock().unwrap().generation;
        let _single = a.cleanup.lock().await;
        let (extra, epoch) = {
            let m = a.inner.lock().unwrap();
            if let Some(clean) = m.clean
                && (clean || !retry || generation != m.generation)
            {
                return clean;
            }
            (m.leases.clone(), m.generation)
        };
        let close = |l: Arc<dyn Lease>| async move {
            timeout(Duration::from_secs(5), l.close())
                .await
                .is_ok_and(|r| r.is_ok())
                && l.signal().is_cancelled()
        };
        let mut clean = true;
        if let Some(l) = a.lease.get() {
            clean = close(l.clone()).await;
        }
        for l in extra {
            if close(l.clone()).await {
                a.inner
                    .lock()
                    .unwrap()
                    .leases
                    .retain(|p| !Arc::ptr_eq(p, &l));
            } else {
                clean = false;
            }
        }
        let open = timeout(Duration::from_secs(15), a.open.lock()).await;
        if open.is_err() {
            clean = false;
        }
        drop(open);
        if let Some(inv) = a.invocation.get()
            && a.inner.lock().unwrap().started
        {
            let native = async {
                self.cache.guard().await?;
                success_data(
                    &cli::run(
                        self.rt.as_ref(),
                        inv,
                        &["close".into()],
                        &a.scope,
                        Options {
                            internal_attachment: true,
                            timeout_ms: Some(15000),
                            ..Default::default()
                        },
                    )
                    .await?,
                )?;
                let s = CancellationToken::new();
                let poll = async {
                    loop {
                        self.cache.guard().await?;
                        let v = success_data(
                            &cli::run(
                                self.rt.as_ref(),
                                inv,
                                &["session".into(), "info".into()],
                                &a.scope,
                                Options {
                                    internal_attachment: true,
                                    timeout_ms: Some(5000),
                                    signal: Some(&s),
                                    ..Default::default()
                                },
                            )
                            .await?,
                        )?;
                        if v["active"] == false
                            && v.get("pid") == Some(&Value::Null)
                            && v.get("runtime") == Some(&Value::Null)
                            && v["runtimeError"].is_null()
                        {
                            return Ok(());
                        }
                        if v["active"] != true
                            || (!v["runtime"].is_null() && v["runtime"]["browserLaunched"] != false)
                        {
                            return Err("Unconfirmed shutdown".to_owned());
                        }
                        sleep(Duration::from_millis(50)).await;
                    }
                };
                let result = timeout(Duration::from_secs(5), poll).await;
                s.cancel();
                result.map_err(|_| "Unconfirmed shutdown")?
            }
            .await;
            clean &= native.is_ok();
        }
        let mut m = a.inner.lock().unwrap();
        clean &= m.leases.is_empty() && m.generation == epoch;
        if m.generation == epoch {
            m.generation += 1;
            m.clean = Some(clean);
        }
        clean
    }
    pub async fn revoke(&self, root: &Scope) -> Outcome {
        let h = self.history(root);
        if h.is_empty() {
            return Outcome::new("revoked", None);
        }
        let clean = join_all(h.iter().map(|a| async move {
            a.inner.lock().unwrap().phase = Phase::Revoked;
            a.signal.cancel();
            self.cleanup(a, true).await
        }))
        .await;
        if clean.into_iter().all(|ok| ok) {
            Outcome::new(
                "revoked",
                Some(
                    "Existing-browser authorization revoked. Request authorization before using this browser again.",
                ),
            )
        } else {
            Outcome::new(
                "unavailable",
                Some(
                    "Browser access is blocked, but cleanup is unconfirmed. Retry revoke; do not reconnect.",
                ),
            )
        }
    }
    pub async fn close(&self) -> bool {
        self.closed.store(true, SeqCst);
        let h = self.history.lock().unwrap().clone();
        join_all(h.iter().map(|a| async move {
            a.inner.lock().unwrap().phase = Phase::Blocked;
            a.signal.cancel();
            self.cleanup(a, true).await
        }))
        .await
        .into_iter()
        .all(|v| v)
    }
}
fn safe_url(v: &Value) -> bool {
    v.as_str()
        .and_then(|s| Url::parse(s).ok())
        .is_some_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
        })
}
pub(crate) fn success_data(r: &CliResult) -> Result<Value, String> {
    if r.code != 0 || r.killed || r.output_truncated {
        return Err("Browser command did not complete.".into());
    }
    let mut response =
        felan_json::parse(&r.stdout).map_err(|_| "Browser response was invalid JSON.")?;
    if response["success"] != true {
        return Err("Browser response was not successful.".into());
    }
    Ok(if response["data"].is_object() {
        response["data"].take()
    } else {
        json!({})
    })
}
