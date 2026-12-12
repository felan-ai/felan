#![cfg(unix)]

use async_trait::async_trait;
use felan_daemon::{
    ipc::connect_local_ipc,
    lifecycle::{DaemonService, ServiceOptions, start_service},
    provider::{
        CreateContext, Declaration, Instance, ProviderFactory, ProviderHooks, ProviderScope,
        Service, local_installation,
    },
    registry::Extensions,
    server::SessionServer,
    target::{DaemonTarget, LaunchArgs},
};
use felan_ext_browser::{
    BROWSER_AUTHORIZATION_SERVICE, BrowserAuthorizationService, BrowserExtension,
    attachment::{Connection, HostOutcome, Lease, Request},
};
use felan_ext_mcp::{
    MCP_OAUTH_CALLBACK_SERVICE, McpOAuthCallbackService, OAuthCallbackReservation,
};
use felan_extension::{
    Extension, Init,
    hooks::{SessionShutdown, SessionStart},
    services::{ProvidedService, Requirements},
};
use serde_json::{Value, json};
use std::{
    env, fs,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread::{self, ThreadId},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, UnixStream},
    runtime::Handle,
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

// The provider keeps its pre-bound listener injection private to tests.
mod mcp_callback {
    impl Factory {
        pub(super) fn set_listener(&self, listener: TcpListener) {
            *self.registry.listener.lock().unwrap() = Some(Arc::new(listener));
        }
    }

    include!("../src/mcp_callback.rs");
}

const PROBE: &str = "@felan-ai/callback-test-probe";
const BROWSER: &str = "@felan-ai/ext-browser";
const BROWSER_PROVIDER: &str = "@felan-ai/felan/providers/browser-authorization";
const RESULT: &str = "CALLBACK_OBSERVATION=";

fn compare_threads(name: &str) -> Option<(PathBuf, bool)> {
    if let Some(root) = env::var_os("PF3I_CALLBACK_FIXTURE") {
        let root = PathBuf::from(root);
        assert_eq!(
            root.parent().unwrap(),
            Path::new("/tmp").canonicalize().unwrap()
        );
        assert!(
            root.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("pf3i-cb-")
        );
        assert_eq!(env::var_os("HOME").unwrap(), root.join("home"));
        assert_eq!(
            env::var_os("FELAN_AGENT_DIR").unwrap(),
            root.join("r/agent")
        );
        return Some((root, env::var("FELAN_DAEMON_THREADS").unwrap() == "4"));
    }
    let run = |threads| {
        let dir = tempfile::Builder::new()
            .prefix("pf3i-cb-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        for path in [
            root.join("home"),
            root.join("tmp"),
            root.join("r"),
            root.join("r/agent"),
        ] {
            fs::create_dir(&path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let child = Command::new(env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .current_dir(&root)
            .env_clear()
            .env("FELAN_DEPENDENCY_INSTALLS", "deny")
            .env("HOME", root.join("home"))
            .env("TMPDIR", root.join("tmp"))
            .env("FELAN_AGENT_DIR", root.join("r/agent"))
            .env("PF3I_CALLBACK_FIXTURE", &root)
            .env("PI_OFFLINE", "1")
            .env("FELAN_DAEMON_THREADS", threads)
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        let err = String::from_utf8_lossy(&child.stderr);
        assert!(
            child.status.success(),
            "{threads} daemon threads:\n{out}\n{err}"
        );
        let result = out
            .lines()
            .find_map(|line| line.split_once(RESULT).map(|(_, result)| result))
            .unwrap_or_else(|| panic!("No observation for {threads} threads:\n{out}\n{err}"));
        felan_json::parse(result).unwrap()
    };
    assert_eq!(run("1"), run("4"));
    None
}

struct Peer {
    reader: BufReader<UnixStream>,
    identity: Value,
    cwd: PathBuf,
}

impl Peer {
    async fn next(&mut self) -> Value {
        let mut line = String::new();
        assert!(self.reader.read_line(&mut line).await.unwrap() > 0);
        felan_json::parse(&line).unwrap()
    }

    async fn call(&mut self, op: &str, params: Value, session: Option<&str>) -> Value {
        let id = felan_session::Sources::session_id(&mut felan_session::SystemSources).unwrap();
        let mut request = json!({"v":1,"id":id,"op":op,"params":params});
        if let Some(session) = session {
            request["session"] = json!(session);
        }
        let wire = format!("{}\n", felan_json::to_string(&request));
        self.reader.write_all(wire.as_bytes()).await.unwrap();
        loop {
            let reply = self.next().await;
            if reply["re"] == id {
                assert_eq!(reply["outcome"], "accepted", "{op}: {reply}");
                return reply["result"].clone();
            }
        }
    }

    async fn create(&mut self) -> String {
        self.call("sessions.create", json!({"cwd": self.cwd}), None)
            .await["sessionId"]
            .as_str()
            .unwrap()
            .into()
    }

    async fn attach(&mut self, root: &str) -> Value {
        self.call("attach", json!({"expected": self.identity}), Some(root))
            .await["attachmentId"]
            .clone()
    }

    async fn detach(&mut self, root: &str, attachment: Value) {
        self.call("detach", json!({"attachmentId": attachment}), Some(root))
            .await;
    }

    async fn exceed_detached_limit(&mut self) {
        for _ in 0..7 {
            self.create().await;
        }
        let last = self.create().await;
        let attachment = self.attach(&last).await;
        self.detach(&last, attachment).await;
    }

    async fn residency(&mut self, root: &str) -> Value {
        self.call("sessions.list", json!({"root": root}), None)
            .await["entries"][0]["residency"]
            .clone()
    }
}

async fn start(
    root: &Path,
    model: SocketAddr,
    packages: &[&str],
    extensions: Extensions,
    (id, spec, identity, provider): (&str, &str, &str, Arc<dyn ProviderFactory>),
) -> (DaemonService, Peer) {
    let directory = root.join("r");
    let target = DaemonTarget {
        kind: Default::default(),
        namespace_id: "callbacks".into(),
        store_roots: Some(vec![directory.clone()]),
        directory,
    };
    let agent = target.directory.join("agent");
    fs::write(
        agent.join("settings.json"),
        br#"{"defaultProvider":"fixture","defaultModel":"fixture"}"#,
    )
    .unwrap();
    fs::write(agent.join("models.json"), felan_json::to_string(&json!({"providers":{"fixture":{"baseUrl":format!("http://{model}/v1"),"api":"openai-completions","apiKey":"fixture","models":[{"id":"fixture"}]}}}))).unwrap();
    for name in ["settings.json", "models.json"] {
        fs::set_permissions(agent.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let host = root.join("host.json");
    let mut services = ["runtime", "session-runtime", "models"].map(|id| json!({"id":format!("felan.{id}"),"major":1,"use":format!("@felan-ai/felan/providers/{id}")})).to_vec();
    services.push(json!({"id": id, "major": 1, "use": spec}));
    let listed = packages
        .iter()
        .map(|name| json!({"package":name}))
        .collect::<Vec<_>>();
    fs::write(
        &host,
        felan_json::to_string(&json!({"version":1,"services":services,"extensions":listed})),
    )
    .unwrap();
    let (mut manager, mut factories) = local_installation(
        packages.iter().map(|name| (*name).to_owned()),
        Default::default(),
    )
    .unwrap();
    manager.exports.insert(spec.into(), identity.into());
    factories.insert(spec.into(), provider);
    let daemon = start_service(
        LaunchArgs {
            target,
            foreground: true,
            host_config: Some(host),
            replacing: None,
            provider_digest: None,
            config_digest: None,
        },
        ServiceOptions::new(manager, factories, root.join("coordinator")),
        Arc::new(SessionServer::new(extensions)),
    )
    .await
    .unwrap();
    let mut peer = Peer {
        reader: BufReader::new(connect_local_ipc(daemon.owner.target()).await.unwrap()),
        identity: json!(daemon.owner.identity()),
        cwd: root.to_owned(),
    };
    peer.call("hello", json!({"clientVersion":"fixture","protocol":1,"kind":"headless","interactionKinds":[],"capabilities":[],"target":daemon.owner.target().protocol_target()}), None).await;
    (daemon, peer)
}

type Shutdown = (String, ThreadId);

#[derive(Clone)]
struct Probe {
    started: mpsc::UnboundedSender<Opened>,
    stopped: mpsc::UnboundedSender<Shutdown>,
}

struct Opened {
    id: String,
    handle: Handle,
    thread: ThreadId,
    mcp: Option<Arc<dyn McpOAuthCallbackService>>,
}

#[async_trait]
impl Extension for Probe {
    fn name(&self) -> &str {
        PROBE
    }

    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![MCP_OAUTH_CALLBACK_SERVICE.key()],
            ..Default::default()
        }
    }

    async fn register(&self, init: &mut Init<'_>) -> felan_extension::Result<()> {
        let mcp = init.api.services.get(&MCP_OAUTH_CALLBACK_SERVICE)?;
        let started = self.started.clone();
        init.api
            .registration
            .on::<SessionStart>(move |_, context| {
                let _ = started.send(Opened {
                    id: context.session_id.clone(),
                    handle: Handle::current(),
                    thread: thread::current().id(),
                    mcp: mcp.clone(),
                });
                Box::pin(async { Ok(None) })
            })?;
        let stopped = self.stopped.clone();
        init.api
            .registration
            .on::<SessionShutdown>(move |_, context| {
                let _ = stopped.send((context.session_id.clone(), thread::current().id()));
                Box::pin(async { Ok(None) })
            })?;
        Ok(())
    }
}

fn observe_sessions() -> (
    Extensions,
    mpsc::UnboundedReceiver<Opened>,
    mpsc::UnboundedReceiver<Shutdown>,
) {
    let (start_tx, started) = mpsc::unbounded_channel();
    let (stop_tx, stopped) = mpsc::unbounded_channel();
    let probe = Probe {
        started: start_tx,
        stopped: stop_tx,
    };
    (
        Arc::new(move |name| match name {
            PROBE => Some(Box::new(probe.clone()) as Box<dyn Extension>),
            BROWSER => Some(Box::new(BrowserExtension)),
            _ => None,
        }),
        started,
        stopped,
    )
}

async fn next_opened(started: &mut mpsc::UnboundedReceiver<Opened>, root: &str) -> Opened {
    loop {
        let event = started.recv().await.unwrap();
        if event.id == root {
            return event;
        }
    }
}

async fn reserve(
    root: &Opened,
    base: &str,
    state: &'static str,
) -> Arc<dyn OAuthCallbackReservation> {
    let callback = root.mcp.clone().unwrap();
    let base = base.to_owned();
    root.handle
        .spawn(async move {
            callback
                .reserve(&base, state, &CancellationToken::new(), None)
                .await
                .unwrap()
        })
        .await
        .unwrap()
}

async fn callback_reply(addr: SocketAddr, query: &str) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(format!("GET /callback?{query} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers.contains("\r\ncache-control: no-store\r\n"));
    json!({"status":headers.lines().next(),"body":body})
}

#[tokio::test]
async fn shared_mcp_listener_answers_two_roots_after_the_opener_is_evicted() {
    let Some((root, multiple)) =
        compare_threads("shared_mcp_listener_answers_two_roots_after_the_opener_is_evicted")
    else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        const OPENER: &str = "fixture-opener-00000000000000000000";
        const FIRST: &str = "fixture-first-000000000000000000000";
        const SECOND: &str = "fixture-second-00000000000000000000";
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/callback");
        let provider = Arc::new(mcp_callback::Factory::new(true));
        let (extensions, mut started, mut stopped) = observe_sessions();
        let (daemon, mut peer) = start(
            &root,
            addr,
            &[PROBE],
            extensions,
            (
                "felan.mcp.oauth-callback",
                mcp_callback::SPEC,
                mcp_callback::IDENTITY,
                provider.clone(),
            ),
        )
        .await;
        let opener_id = peer.create().await;
        let opener_attachment = peer.attach(&opener_id).await;
        let opener = next_opened(&mut started, &opener_id).await;
        opener
            .handle
            .spawn(async move {
                provider.set_listener(TcpListener::from_std(listener).unwrap());
            })
            .await
            .unwrap();
        let retired = reserve(&opener, &base, OPENER).await;
        let first = peer.create().await;
        peer.attach(&first).await;
        let first = next_opened(&mut started, &first).await;
        let one = reserve(&first, &base, FIRST).await;
        let second = peer.create().await;
        peer.attach(&second).await;
        let second = next_opened(&mut started, &second).await;
        let two = reserve(&second, &base, SECOND).await;
        assert_eq!(opener.thread != first.thread, multiple);
        assert_eq!(opener.thread != second.thread, multiple);
        assert_eq!(first.thread != second.thread, multiple);

        peer.detach(&opener_id, opener_attachment).await;
        peer.exceed_detached_limit().await;
        assert_eq!(stopped.try_recv().unwrap(), (opener_id, opener.thread));
        assert!(
            retired.wait().await.is_err(),
            "Eviction must release the opener's own reservation"
        );
        let accept = format!("state={FIRST}&code=fake-code&iss=fake-issuer");
        let deny = format!("state={SECOND}&error=access_denied&error_description=Fixture");
        let (accepted, denied) =
            tokio::join!(callback_reply(addr, &accept), callback_reply(addr, &deny));
        let first_result = first
            .handle
            .spawn(async move { one.wait().await })
            .await
            .unwrap()
            .unwrap();
        let second_error = second
            .handle
            .spawn(async move { two.wait().await })
            .await
            .unwrap()
            .err()
            .expect("A denied callback must not contain a code");
        assert!(
            accepted["status"]
                .as_str()
                .unwrap()
                .starts_with("HTTP/1.1 200")
        );
        assert!(
            denied["status"]
                .as_str()
                .unwrap()
                .starts_with("HTTP/1.1 400")
        );
        assert_eq!(first_result.code, "fake-code");
        assert_eq!(first_result.issuer.as_deref(), Some("fake-issuer"));
        assert_eq!(second_error.code.as_deref(), Some("access_denied"));
        assert_eq!(second_error.message, "Fixture");
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        daemon.lifecycle.stopped().await;
        println!(
            "{RESULT}{}",
            felan_json::to_string(&json!([accepted, denied]))
        );
    })
    .await
    .expect("MCP callback listener case did not settle");
}

type BrowserTicket = (Request, oneshot::Sender<HostOutcome>);

struct BrowserHost {
    calls: mpsc::UnboundedSender<BrowserTicket>,
    executions: Mutex<Vec<ThreadId>>,
}

#[async_trait]
impl BrowserAuthorizationService for BrowserHost {
    async fn check_execution(&self) -> Result<(), String> {
        self.executions.lock().unwrap().push(thread::current().id());
        Err("This test does not run Chrome or agent-browser".into())
    }

    async fn authorize(&self, request: Request) -> Result<HostOutcome, String> {
        let (answer, result) = oneshot::channel();
        self.calls
            .send((request, answer))
            .map_err(|_| "Test dropped the authorization request")?;
        result
            .await
            .map_err(|_| "Test dropped the authorization answer".into())
    }
}

struct BrowserFactory(Arc<BrowserHost>);

struct NoHooks;

#[async_trait]
impl ProviderHooks for NoHooks {
    async fn dispose(&self) -> felan_daemon::Result<()> {
        Ok(())
    }
}

#[async_trait]
impl ProviderFactory for BrowserFactory {
    fn declaration(&self) -> Declaration {
        Declaration {
            scope: ProviderScope::Session,
            provides: vec![BROWSER_AUTHORIZATION_SERVICE.key().to_string()],
            requires: vec![],
            optional: vec![],
            options: None,
        }
    }

    async fn create(&self, _: CreateContext) -> felan_daemon::Result<Instance> {
        let service = ProvidedService::new(&BROWSER_AUTHORIZATION_SERVICE, self.0.clone());
        Ok(Instance {
            implementations: [(service.key.to_string(), Service::Extension(service))].into(),
            hooks: Box::new(NoHooks),
            inline_extensions: vec![],
        })
    }
}

#[derive(Default)]
struct BrowserLease {
    signal: CancellationToken,
    closes: Mutex<Vec<ThreadId>>,
}

#[async_trait]
impl Lease for BrowserLease {
    fn signal(&self) -> CancellationToken {
        self.signal.clone()
    }

    async fn close(&self) -> Result<(), String> {
        self.closes.lock().unwrap().push(thread::current().id());
        self.signal.cancel();
        Ok(())
    }
}

async fn reject_attachment(ticket: BrowserTicket, owner: ThreadId) -> Value {
    let (request, answer) = ticket;
    assert!(request.signal.is_cancelled());
    let lease = Arc::new(BrowserLease::default());
    let connection = Connection {
        port: 9222,
        web_socket_path: "/devtools/browser/fixture".into(),
    };
    let result = (request.attach)(connection, Some(lease.clone())).await;
    assert!(!result.ready);
    assert!(lease.signal.is_cancelled());
    assert_eq!(*lease.closes.lock().unwrap(), [owner]);
    assert!(answer.send(HostOutcome::Cancelled).is_ok());
    json!(result)
}

async fn script_model(listener: &TcpListener, reply: Value, finish: &str) {
    let (socket, _) = listener.accept().await.unwrap();
    let mut socket = BufReader::new(socket);
    let mut length = None;
    loop {
        let mut line = String::new();
        assert!(socket.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse().unwrap());
        }
    }
    let mut request = vec![0; length.unwrap()];
    socket.read_exact(&mut request).await.unwrap();
    let chunk = |delta: Value, stop| json!({"id":"fixture","object":"chat.completion.chunk","created":1,"model":"fixture","choices":[{"index":0,"delta":delta,"finish_reason":stop}]});
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        felan_json::to_string(&chunk(reply, Value::Null)),
        felan_json::to_string(&chunk(json!({}), json!(finish)))
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await.unwrap();
}

async fn prompt_browser(peer: &mut Peer, listener: &TcpListener, root: &str, operation: &str) {
    let run = peer
        .call(
            "prompt",
            json!({"text": format!("Browser authorization {operation}")}),
            Some(root),
        )
        .await;
    let call_id = format!("call_{}", run["runId"].as_str().unwrap());
    let arguments = felan_json::to_string(
        &json!({"operation":operation,"origin":"https://example.test","reason":"Fixture"}),
    );
    script_model(listener, json!({"role":"assistant","tool_calls":[{"index":0,"id":call_id,"type":"function","function":{"name":"browser_authorize","arguments":arguments}}]}), "tool_calls").await;
}

#[tokio::test]
async fn late_browser_attachment_is_rejected_after_eviction_and_after_reload() {
    let Some((root, multiple)) =
        compare_threads("late_browser_attachment_is_rejected_after_eviction_and_after_reload")
    else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        let model = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (calls, mut browser) = mpsc::unbounded_channel();
        let browser_host = Arc::new(BrowserHost {
            calls,
            executions: Default::default(),
        });
        let (extensions, mut started, mut stopped) = observe_sessions();
        let (daemon, mut peer) = start(
            &root,
            model.local_addr().unwrap(),
            &[BROWSER, PROBE],
            extensions,
            (
                "felan.browser.authorization",
                BROWSER_PROVIDER,
                "browser-fixture/v1",
                Arc::new(BrowserFactory(browser_host.clone())),
            ),
        )
        .await;
        let id = peer.create().await;
        let attachment = peer.attach(&id).await;
        let original = next_opened(&mut started, &id).await;
        let mut requests = Vec::new();
        for _ in 0..2 {
            prompt_browser(&mut peer, &model, &id, "authorize").await;
            let ticket = browser.recv().await.unwrap();
            assert_eq!(ticket.0.context.session_id, id);
            peer.call("cancel", json!({}), Some(&id)).await;
            requests.push(ticket);
        }
        let [after_eviction, after_reload] = requests.try_into().ok().unwrap();
        peer.detach(&id, attachment).await;
        peer.exceed_detached_limit().await;
        assert_eq!(stopped.try_recv().unwrap(), (id.clone(), original.thread));
        assert_eq!(peer.residency(&id).await, "evicted");
        let evicted = reject_attachment(after_eviction, original.thread).await;
        assert_eq!(peer.residency(&id).await, "evicted");

        // The detached sessions now occupy each worker equally. Load one more on the
        // old worker so the reopened root runs on a different worker.
        let keeper = peer.create().await;
        peer.attach(&keeper).await;
        assert_eq!(
            next_opened(&mut started, &keeper).await.thread,
            original.thread
        );
        peer.attach(&id).await;
        let reloaded = next_opened(&mut started, &id).await;
        assert_eq!(reloaded.thread != original.thread, multiple);
        let reloaded = reject_attachment(after_reload, original.thread).await;
        assert_eq!(peer.residency(&id).await, "warm");
        assert!(browser_host.executions.lock().unwrap().is_empty());

        prompt_browser(&mut peer, &model, &id, "status").await;
        script_model(&model, json!({"role":"assistant","content":"Done"}), "stop").await;
        let client_status = loop {
            let frame = peer.next().await;
            let message = &frame["change"]["message"];
            if frame["session"] == id
                && frame["change"]["type"] == "message.completed"
                && message["role"] == "tool"
                && message["details"]["operation"] == "status"
            {
                break json!({
                    "operation": message["details"]["operation"],
                    "state": message["details"]["state"],
                });
            }
        };
        assert_eq!(client_status["state"], "idle");
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        daemon.lifecycle.stopped().await;
        println!(
            "{RESULT}{}",
            felan_json::to_string(&json!([evicted, reloaded, client_status]))
        );
    })
    .await
    .expect("Browser attachment case did not settle");
}
