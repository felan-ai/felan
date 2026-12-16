use std::result::Result;

use super::*;
use crate::{BrowserLiveViewService, InvocationCache, attachment::*, tool::State};
use felan_extension::ExtensionContext;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use tokio::sync::oneshot;

#[derive(Default)]
struct Ticket {
    signal: CancellationToken,
    closed: AtomicUsize,
    fail: AtomicUsize,
    gate: Mutex<Option<Arc<Gate>>>,
}
#[async_trait]
impl Lease for Ticket {
    fn signal(&self) -> CancellationToken {
        self.signal.clone()
    }
    async fn close(&self) -> Result<(), String> {
        self.closed.fetch_add(1, SeqCst);
        let gate = self.gate.lock().unwrap().take();
        if let Some(g) = gate {
            g.pause().await;
        }
        if self.fail.swap(0, SeqCst) > 0 {
            return Err("failed close".into());
        }
        self.signal.cancel();
        Ok(())
    }
}
struct Host(tokio::sync::mpsc::UnboundedSender<(Request, oneshot::Sender<HostOutcome>)>);
#[async_trait]
impl BrowserAuthorizationService for Host {
    async fn authorize(&self, r: Request) -> Result<HostOutcome, String> {
        let (s, rx) = oneshot::channel();
        self.0.send((r, s)).map_err(|_| "tester gone")?;
        rx.await.map_err(|_| "denied".into())
    }
}
fn connection() -> Connection {
    Connection {
        port: 9222,
        web_socket_path: "/devtools/browser/test".into(),
    }
}
fn fake() -> Arc<Fake> {
    fake_with_open(|| {})
}
fn fake_with_open(on_open: impl Fn() + Send + Sync + 'static) -> Arc<Fake> {
    let active = Mutex::new(BTreeMap::new());
    Arc::new(Fake::new(move |_, c, a, _| {
        if c == "ldd" {
            return Ok(ok("glibc"));
        }
        assert_eq!(c, "agent-browser");
        let cmd = a[0].as_str();
        if cmd == "--version" {
            return Ok(ok("agent-browser 0.45.1"));
        }
        let scope = &a[a.iter().position(|v| v == "--session").unwrap() + 1];
        let mut map = active.lock().unwrap();
        let value = match cmd {
            "open" => {
                on_open();
                map.insert(scope.clone(), true);
                json!({})
            }
            "close" => {
                map.insert(scope.clone(), false);
                json!({})
            }
            "session" => {
                if map.get(scope).copied().unwrap_or(false) {
                    json!({"active":true,"pid":33,"runtime":{"backgroundPid":33,"browserLaunched":true}})
                } else {
                    json!({"active":false,"pid":null,"runtime":null})
                }
            }
            "get" if a[1] == "cdp-url" => {
                json!({"cdpUrl":"ws://127.0.0.1:9222/devtools/browser/test"})
            }
            "get" => json!({"url":"https://example.com"}),
            "tab" => {
                json!({"tabs":[{"active":true,"targetId":"target","url":"https://example.com"}]})
            }
            "stream" => json!({"port":1234}),
            _ => json!({}),
        };
        Ok(ok(&felan_json::to_string(
            &json!({"success":true,"data":value}),
        )))
    }))
}
type Inbox = tokio::sync::mpsc::UnboundedReceiver<(Request, oneshot::Sender<HostOutcome>)>;
fn state(rt: Arc<Fake>, live: Option<Arc<dyn BrowserLiveViewService>>) -> (Arc<State>, Inbox) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (
        Arc::new(State::new(
            Arc::new(InvocationCache {
                runtime: rt,
                host: Some(Arc::new(Host(tx))),
                invocation: Default::default(),
                dependencies: None,
            }),
            "ask",
            live,
        )),
        rx,
    )
}
fn call(s: &Arc<State>, op: &str, sig: &CancellationToken) -> tokio::task::JoinHandle<String> {
    call_for(s, op, sig, "")
}
fn call_for(
    s: &Arc<State>,
    op: &str,
    sig: &CancellationToken,
    id: &str,
) -> tokio::task::JoinHandle<String> {
    let state = s.clone();
    let signal = sig.clone();
    let id = id.to_owned();
    let args =
        json!({"operation":op,"reason":"Read the signed-in page.","origin":"https://example.com"});
    tokio::spawn(async move {
        let ctx = ExtensionContext {
            session_id: id,
            ..Default::default()
        };
        state.authorize(args, &ctx, &signal, &|_| {}).await.unwrap()["details"]["state"]
            .as_str()
            .unwrap()
            .to_string()
    })
}

fn run(
    s: &Arc<State>,
    cmd: &str,
    sig: &CancellationToken,
) -> tokio::task::JoinHandle<Result<(), String>> {
    let s = s.clone();
    let sig = sig.clone();
    let cmd = cmd.to_string();
    tokio::spawn(async move {
        s.browser(
            json!({"operation":"run","args":[cmd]}),
            &ExtensionContext::default(),
            &sig,
            &|_| {},
        )
        .await
        .map(|_| ())
    })
}
fn block(rt: &Fake, key: &str) -> Arc<Gate> {
    let gate = Arc::new(Gate::default());
    *rt.gate.lock().unwrap() = Some((key.into(), gate.clone()));
    gate
}
fn count(rt: &Fake, op: &str) -> usize {
    rt.calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, a)| a[0] == op)
        .count()
}
#[tokio::test]
async fn joined_authorizations_and_independent_grant() {
    for cancel in [false, true] {
        let rt = fake();
        let (s, mut inbox) = state(rt.clone(), None);
        let main = CancellationToken::new();
        let first = call(&s, "authorize", &main);
        let (req, answer) = inbox.recv().await.unwrap();
        let joiner = CancellationToken::new();
        let second = call(&s, "authorize", &joiner);
        tokio::task::yield_now().await;
        if cancel {
            joiner.cancel();
        }
        let ticket = Arc::new(Ticket::default());
        assert!((req.attach)(connection(), Some(ticket.clone())).await.ready);
        answer.send(HostOutcome::Authorized).ok().unwrap();
        assert_eq!(first.await.unwrap(), "authorized");
        assert_eq!(
            second.await.unwrap(),
            if cancel { "cancelled" } else { "authorized" }
        );
        main.cancel();
        assert!(!req.signal.is_cancelled());
        assert_eq!(
            call(&s, "status", &CancellationToken::new()).await.unwrap(),
            "authorized"
        );
        assert_eq!(count(&rt, "open"), 1);
        let (a, b) = tokio::join!(
            call(&s, "revoke", &CancellationToken::new()),
            call(&s, "revoke", &CancellationToken::new())
        );
        assert_eq!(a.unwrap(), "revoked");
        assert_eq!(b.unwrap(), "revoked");
        assert_eq!(ticket.closed.load(SeqCst), 1);
        assert_eq!(count(&rt, "close"), 1);
    }
}
#[tokio::test]
async fn foreign_runtime_attachment_runs_on_the_requesting_session_runtime() {
    use std::time::Duration;
    use tokio::{runtime::Handle, time::timeout};

    let owner = Handle::current().id();
    let (observed, running_on) = std::sync::mpsc::channel();
    let rt = fake_with_open(move || observed.send(Handle::current().id()).unwrap());
    let (owner_state, mut owner_inbox) = state(rt, None);
    let (send_request, request) = oneshot::channel::<(Request, oneshot::Sender<HostOutcome>)>();
    let (send_control, control) = oneshot::channel();
    let foreign = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                timeout(Duration::from_secs(15), async {
                    assert_ne!(Handle::current().id(), owner);
                    let (req, answer) = request.await.unwrap();
                    let (state, mut inbox) = state(fake(), None);
                    let local = call_for(&state, "authorize", &CancellationToken::new(), "foreign");
                    let (local_req, local_answer) = inbox.recv().await.unwrap();
                    let attach = |req: Request| async move {
                        (req.attach)(connection(), Some(Arc::new(Ticket::default()))).await
                    };
                    let (remote, baseline) = tokio::join!(attach(req), attach(local_req));
                    assert!(remote.ready && baseline.ready);
                    answer.send(HostOutcome::Authorized).ok().unwrap();
                    local_answer.send(HostOutcome::Authorized).ok().unwrap();
                    let local = local.await.unwrap();
                    let _ = call_for(&state, "revoke", &CancellationToken::new(), "foreign").await;
                    send_control.send(local).unwrap();
                })
                .await
                .expect("the host must complete both authorization callbacks")
            });
    });
    timeout(Duration::from_secs(15), async {
        let pending = call_for(
            &owner_state,
            "authorize",
            &CancellationToken::new(),
            "owner",
        );
        let request = owner_inbox.recv().await.unwrap();
        send_request.send(request).ok().unwrap();
        assert_eq!(pending.await.unwrap(), control.await.unwrap());
        call_for(&owner_state, "revoke", &CancellationToken::new(), "owner")
            .await
            .unwrap();
    })
    .await
    .unwrap();
    foreign.join().unwrap();
    assert_eq!(running_on.try_recv().unwrap(), owner);
}

#[tokio::test]
async fn foreign_runtime_attachment_releases_a_lease_after_the_owner_runtime_stops() {
    use std::time::Duration;
    use tokio::time::timeout;

    let rt = fake();
    let (state, mut inbox) = state(rt.clone(), None);
    let (send_request, request) = oneshot::channel();
    let cap = Duration::from_secs(15);
    let owner = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let _call = call_for(&state, "authorize", &CancellationToken::new(), "owner");
                let (req, _answer) = timeout(cap, inbox.recv()).await.unwrap().unwrap();
                send_request.send(req).ok().unwrap();
            });
    });
    let req = timeout(cap, request).await.unwrap().unwrap();
    owner.join().unwrap();
    let lease = Arc::new(Ticket::default());
    let result = timeout(cap, (req.attach)(connection(), Some(lease.clone())))
        .await
        .unwrap();
    assert!(!result.ready);
    assert!(lease.signal.is_cancelled());
    assert_eq!(lease.closed.load(SeqCst), 1);
    assert_eq!(count(&rt, "open"), 0);
}

#[tokio::test]
async fn cancellation_during_host_discovery_or_native_open() {
    for stage in ["host", "--version", "open"] {
        for action in ["cancel", "revoke", "shutdown"] {
            let rt = fake();
            let (s, mut inbox) = state(rt.clone(), None);
            let signal = CancellationToken::new();
            let pending = call(&s, "authorize", &signal);
            let (req, answer) = inbox.recv().await.unwrap();
            let ticket = Arc::new(Ticket::default());
            let gate = block(&rt, stage);
            let mut attaching = None;
            if stage != "host" {
                let cb = req.attach.clone();
                let l = ticket.clone();
                attaching = Some(tokio::spawn(async move { cb(connection(), Some(l)).await }));
                gate.entered.cancelled().await;
            }
            let shutdown = if action == "shutdown" {
                let s = s.clone();
                Some(tokio::spawn(async move { s.shutdown().await.unwrap() }))
            } else {
                None
            };
            let revoked = if action == "revoke" {
                Some(call(&s, "revoke", &CancellationToken::new()))
            } else {
                None
            };
            if action == "cancel" {
                signal.cancel();
            }
            req.signal.cancelled().await;
            if stage != "host" {
                assert!(gate.signal.lock().unwrap().as_ref().unwrap().is_cancelled());
            }
            assert_eq!(count(&rt, "close"), 0);
            gate.release.cancel();
            if let Some(t) = attaching {
                assert!(!t.await.unwrap().ready)
            } else {
                assert!(!(req.attach)(connection(), Some(ticket.clone())).await.ready);
            }
            let _ = answer.send(HostOutcome::Authorized);
            assert_eq!(pending.await.unwrap(), "cancelled");
            if let Some(t) = revoked {
                assert_eq!(t.await.unwrap(), "revoked");
            }
            if let Some(t) = shutdown {
                t.await.unwrap();
            }
            assert!(ticket.signal.is_cancelled());
            assert_eq!(count(&rt, "open"), usize::from(stage == "open"));
            assert_eq!(count(&rt, "close"), usize::from(stage == "open"));
            assert_ne!(
                call(&s, "status", &CancellationToken::new()).await.unwrap(),
                "authorized"
            );
            s.shutdown().await.unwrap();
        }
    }
}
#[tokio::test]
async fn duplicate_and_late_leases() {
    for extra in [false, true] {
        let rt = fake();
        let (s, mut inbox) = state(rt.clone(), None);
        let pending = call(&s, "authorize", &CancellationToken::new());
        let (req, answer) = inbox.recv().await.unwrap();
        let gate = block(&rt, "--version");
        let ticket = Arc::new(Ticket::default());
        let dupe = if extra {
            Arc::new(Ticket::default())
        } else {
            ticket.clone()
        };
        let cb = req.attach.clone();
        let l = ticket.clone();
        let first = tokio::spawn(async move { cb(connection(), Some(l)).await });
        gate.entered.cancelled().await;
        assert!(!(req.attach)(connection(), Some(dupe.clone())).await.ready);
        gate.release.cancel();
        assert_ne!(first.await.unwrap().ready, extra);
        let _ = answer.send(HostOutcome::Authorized);
        assert_eq!(
            pending.await.unwrap(),
            if extra { "unavailable" } else { "authorized" }
        );
        assert_eq!(count(&rt, "open"), usize::from(!extra));
        s.shutdown().await.unwrap();
        assert_eq!(ticket.closed.load(SeqCst), 1);
        assert_eq!(dupe.closed.load(SeqCst), 1);
    }
}
#[tokio::test]
async fn old_generation_cannot_clean_or_activate_new_grant() {
    let rt = fake();
    let (s, mut inbox) = state(rt.clone(), None);
    let sig = CancellationToken::new();
    let first = call(&s, "authorize", &sig);
    let (old, answer) = inbox.recv().await.unwrap();
    assert_eq!(call(&s, "revoke", &sig).await.unwrap(), "revoked");
    let next = call(&s, "authorize", &sig);
    let (new, new_answer) = inbox.recv().await.unwrap();
    let probe = block(&rt, "--version");
    let l = Arc::new(Ticket::default());
    let native = tokio::spawn(async move { (new.attach)(connection(), Some(l)).await });
    probe.entered.cancelled().await;
    let extra = Arc::new(Ticket::default());
    let held = Arc::new(Gate::default());
    *extra.gate.lock().unwrap() = Some(held.clone());
    let late = tokio::spawn(async move { (old.attach)(connection(), Some(extra)).await });
    held.entered.cancelled().await;
    probe.release.cancel();
    assert!(!native.await.unwrap().ready);
    let _ = new_answer.send(HostOutcome::Authorized);
    assert_eq!(next.await.unwrap(), "unavailable");
    held.release.cancel();
    assert!(!late.await.unwrap().ready);
    let _ = answer.send(HostOutcome::Authorized);
    assert_eq!(first.await.unwrap(), "cancelled");
    assert_eq!(count(&rt, "open"), 0);
    s.shutdown().await.unwrap();
}
#[tokio::test]
async fn retained_lease_and_shared_cleanup_retry() {
    let rt = fake();
    let (s, mut inbox) = state(rt.clone(), None);
    let sig = CancellationToken::new();
    let pending = call(&s, "authorize", &sig);
    let (req, answer) = inbox.recv().await.unwrap();
    let ticket = Arc::new(Ticket::default());
    assert!((req.attach)(connection(), Some(ticket.clone())).await.ready);
    let extra = Arc::new(Ticket::default());
    extra.fail.store(1, SeqCst);
    assert!(!(req.attach)(connection(), Some(extra.clone())).await.ready);
    let _ = answer.send(HostOutcome::Authorized);
    assert_eq!(pending.await.unwrap(), "unavailable");
    let gate = block(&rt, "close");
    let a = call(&s, "revoke", &sig);
    gate.entered.cancelled().await;
    let b = call(&s, "revoke", &sig);
    tokio::task::yield_now().await;
    gate.release.cancel();
    assert_eq!(a.await.unwrap(), "revoked");
    assert_eq!(b.await.unwrap(), "revoked");
    assert_eq!(extra.closed.load(SeqCst), 2);
    assert!(extra.signal.is_cancelled());
    assert_eq!(count(&rt, "close"), 2);
}
#[derive(Default)]
struct View {
    report: Arc<Gate>,
    withdraw: Arc<Gate>,
    events: Mutex<Vec<String>>,
    withdrawals: AtomicUsize,
    twice: CancellationToken,
}
#[async_trait]
impl BrowserLiveViewService for View {
    async fn report(&self, _: &str, _: u16) -> Result<(), String> {
        self.report.pause().await;
        self.events.lock().unwrap().push("report".into());
        Ok(())
    }
    async fn withdraw(&self, _: &str) -> Result<(), String> {
        self.withdraw.pause().await;
        self.events.lock().unwrap().push("withdraw".into());
        if self.withdrawals.fetch_add(1, SeqCst) == 1 {
            self.twice.cancel();
        }
        Ok(())
    }
}
#[tokio::test(start_paused = true)]
async fn live_view_orders_shutdown_and_repairs_a_late_report() {
    for late in [false, true] {
        let rt = fake();
        let view = Arc::new(View::default());
        let (s, _) = state(rt.clone(), Some(view.clone()));
        let browsing = run(&s, "snapshot", &CancellationToken::new());
        view.report.entered.cancelled().await;
        let shutdown = {
            let s = s.clone();
            tokio::spawn(async move { s.shutdown().await })
        };
        if late {
            tokio::time::advance(std::time::Duration::from_secs(5)).await;
        } else {
            view.report.release.cancel();
        }
        view.withdraw.entered.cancelled().await;
        assert_eq!(count(&rt, "close"), 1);
        view.withdraw.release.cancel();
        shutdown.await.unwrap().unwrap();
        browsing.await.unwrap().unwrap();
        if late {
            view.report.release.cancel();
            view.twice.cancelled().await;
            assert_eq!(
                *view.events.lock().unwrap(),
                ["withdraw", "report", "withdraw"]
            );
        } else {
            assert_eq!(*view.events.lock().unwrap(), ["report", "withdraw"]);
        }
    }
}
#[tokio::test]
async fn shutdown_waits_for_stream_and_closes_without_reporting() {
    let rt = fake();
    let view = Arc::new(View::default());
    let (s, _) = state(rt.clone(), Some(view.clone()));
    let gate = block(&rt, "stream");
    let browsing = run(&s, "snapshot", &CancellationToken::new());
    gate.entered.cancelled().await;
    let shutdown = {
        let s = s.clone();
        tokio::spawn(async move { s.shutdown().await })
    };
    tokio::task::yield_now().await;
    assert_eq!(count(&rt, "close"), 0);
    gate.release.cancel();
    shutdown.await.unwrap().unwrap();
    browsing.await.unwrap().unwrap();
    assert_eq!(count(&rt, "close"), 1);
    assert!(view.events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn delayed_host_result_cannot_close_a_new_grant() {
    for id in ["", "other"] {
        let rt = fake();
        let (s, mut inbox) = state(rt.clone(), None);
        let sig = CancellationToken::new();
        let first = call(&s, "authorize", &sig);
        let (req, answer) = inbox.recv().await.unwrap();
        let l = Arc::new(Ticket::default());
        assert!((req.attach)(connection(), Some(l.clone())).await.ready);
        assert_eq!(call(&s, "revoke", &sig).await.unwrap(), "revoked");
        let next = call_for(&s, "authorize", &sig, id);
        let (req, new_answer) = inbox.recv().await.unwrap();
        let second = Arc::new(Ticket::default());
        assert!((req.attach)(connection(), Some(second.clone())).await.ready);
        new_answer.send(HostOutcome::Authorized).ok().unwrap();
        assert_eq!(next.await.unwrap(), "authorized");
        let _ = answer.send(HostOutcome::Authorized);
        assert_eq!(first.await.unwrap(), "cancelled");
        assert_eq!(
            call_for(&s, "status", &sig, id).await.unwrap(),
            "authorized"
        );
        assert_eq!(count(&rt, "close"), 1);
        assert_eq!(l.closed.load(SeqCst), 1);
        assert_eq!(second.closed.load(SeqCst), 0);
        s.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn batch_cancellation_stops_before_later_steps() {
    for attached in [false, true] {
        let rt = fake();
        let (s, mut inbox) = state(rt.clone(), None);
        let signal = CancellationToken::new();
        let ticket = Arc::new(Ticket::default());
        if attached {
            let pending = call(&s, "authorize", &signal);
            let (req, answer) = inbox.recv().await.unwrap();
            assert!((req.attach)(connection(), Some(ticket.clone())).await.ready);
            assert!(answer.send(HostOutcome::Authorized).is_ok());
            assert_eq!(pending.await.unwrap(), "authorized");
        }
        let gate = block(&rt, "snapshot");
        let state = s.clone();
        let token = signal.clone();
        let pending = tokio::spawn(async move {
            state
                .browser(
                    json!({"operation":"batch","commands":[["snapshot"],["eval","42"]]}),
                    &ExtensionContext::default(),
                    &token,
                    &|_| {},
                )
                .await
        });
        gate.entered.cancelled().await;
        if attached {
            ticket.signal.cancel();
        } else {
            signal.cancel();
        }
        let command_signal = gate.signal.lock().unwrap().as_ref().unwrap().clone();
        command_signal.cancelled().await;
        gate.release.cancel();
        let error = pending.await.unwrap().unwrap_err();
        assert!(
            error.contains("aborted") || error.contains("authorization"),
            "{error}"
        );
        assert_eq!(count(&rt, "snapshot"), 1);
        assert_eq!(count(&rt, "eval"), 0);
        s.shutdown().await.unwrap();
    }
}
