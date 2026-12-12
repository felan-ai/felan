#![cfg(unix)]

use async_trait::async_trait;
use felan_daemon::{
    ipc::connect_local_ipc,
    lifecycle::{DaemonService, ServiceOptions, start_service},
    provider::{
        CreateContext, Declaration, Instance, ProviderFactory, ProviderHooks, ProviderScope,
        Service, local_installation,
    },
    server::SessionServer,
    target::{DaemonTarget, LaunchArgs},
};
use felan_ext_powerline::PowerlineExtension;
use felan_ext_session_compaction::SessionCompactionExtension;
use felan_extension::services::{ProvidedService, SavingsSummary, USAGE_SERVICE, UsageService};
use felan_runtime::CancellationToken;
use felan_session::{SessionOptions, Sources, SystemSources, Transcript};
use serde_json::{Value, json};
use std::{
    env, fs,
    future::Future,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, ThreadId},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::Notify,
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(60);
const ROOT: &str = "01940000-0000-7000-8000-000000000001";
const CONTROL: &str = "01940000-0000-7000-8000-000000000002";
const POWERLINE: &str = "@felan-ai/ext-powerline";
const COMPACTION: &str = "@felan-ai/ext-session-compaction";
const SAVINGS_PROVIDER: &str = "@felan-ai/felan/providers/savings";
const LATE: f64 = 1234.56;
const SURVIVOR: f64 = 23.45;
const SUCCESSOR: f64 = 34.56;

#[test]
fn pending_powerline_savings_refresh_does_not_escape_eviction() {
    isolated(
        "pending_powerline_savings_refresh_does_not_escape_eviction",
        savings_refresh,
    );
}

#[test]
fn armed_compaction_timer_does_not_outlive_eviction() {
    isolated(
        "armed_compaction_timer_does_not_outlive_eviction",
        compaction_timer,
    );
}

fn isolated<F: Future<Output = ()>>(name: &str, run: impl FnOnce(Fixture, usize) -> F) {
    if let Some(path) = env::var_os("PF3I_SAVINGS_COMPACTION_FIXTURE") {
        let root = PathBuf::from(path);
        assert_eq!(
            root.parent().unwrap(),
            Path::new("/tmp").canonicalize().unwrap()
        );
        assert!(
            root.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("pf3i-sc-")
        );
        assert!(root.symlink_metadata().unwrap().is_dir());
        assert_eq!(env::var_os("HOME").unwrap(), root.join("home"));
        assert_eq!(
            env::var_os("FELAN_AGENT_DIR").unwrap(),
            root.join("rt/agent")
        );
        let threads = env::var("FELAN_DAEMON_THREADS").unwrap().parse().unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                timeout(LIMIT, run(Fixture(root), threads))
                    .await
                    .unwrap_or_else(|_| panic!("{name} timed out with {threads} threads"));
            });
        return;
    }

    for threads in [1, 4] {
        let tmp = tempfile::Builder::new()
            .prefix("pf3i-sc-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for dir in ["home", "rt/agent/sessions", "tmp", "bin", "work"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let child = Command::new(env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env_clear()
            .env("FELAN_DEPENDENCY_INSTALLS", "deny")
            .env("PF3I_SAVINGS_COMPACTION_FIXTURE", &root)
            .env("HOME", root.join("home"))
            .env("FELAN_AGENT_DIR", root.join("rt/agent"))
            .env("TMPDIR", root.join("tmp"))
            .env("PATH", root.join("bin"))
            .env("PI_OFFLINE", "1")
            .env("FELAN_DAEMON_THREADS", threads.to_string())
            .current_dir(root.join("work"))
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        let err = String::from_utf8_lossy(&child.stderr);
        assert!(
            child.status.success() && out.contains("1 passed") && err.is_empty(),
            "{name} with {threads} threads:\n{out}\n{err}"
        );
    }
}

struct Fixture(PathBuf);

impl Fixture {
    fn agent(&self) -> PathBuf {
        self.0.join("rt/agent")
    }

    fn seed(&self, id: &str, cache_time: Option<i64>) -> PathBuf {
        let mut transcript = Transcript::create_with(
            &self.0.join("work"),
            &self.agent().join("sessions"),
            SessionOptions {
                id: Some(id.into()),
                ..Default::default()
            },
            Box::new(SystemSources),
        )
        .unwrap();
        transcript
            .append_model_change("fixture", "fixture")
            .unwrap();
        transcript.append_thinking_level_change("off").unwrap();
        transcript
            .append_message(json!({"role":"user","content":"Fixture history", "timestamp":SystemSources.now_ms()}))
            .unwrap();
        transcript.append_message(assistant(cache_time)).unwrap();
        transcript.session_file().unwrap().to_owned()
    }

    async fn start(
        &self,
        package: &str,
        probe: Option<Arc<SavingsProbe>>,
    ) -> (DaemonService, Peer) {
        let host = self.0.join("host.json");
        let mut services = ["runtime", "session-runtime", "models"]
            .into_iter()
            .map(|id| json!({"id":format!("felan.{id}"),"major":1,"use":format!("@felan-ai/felan/providers/{id}")}))
            .collect::<Vec<_>>();
        let (manager, mut factories) =
            local_installation([package.to_owned()], Default::default()).unwrap();
        if let Some(probe) = probe {
            services.push(json!({"id":"felan.usage","major":1,"use":SAVINGS_PROVIDER}));
            factories.insert(SAVINGS_PROVIDER.into(), Arc::new(SavingsFactory(probe)));
        }
        fs::write(
            &host,
            felan_json::to_string(
                &json!({"version":1,"services":services,"extensions":[{"package":package}]}),
            ),
        )
        .unwrap();
        fs::write(
            self.agent().join("settings.json"),
            br#"{"defaultProvider":"fixture","defaultModel":"fixture"}"#,
        )
        .unwrap();
        fs::write(
            self.agent().join("models.json"),
            br#"{"providers":{"fixture":{"baseUrl":"http://127.0.0.1:1/v1","api":"openai-completions","apiKey":"fixture","models":[{"id":"fixture","contextWindow":1000000}]}}}"#,
        )
        .unwrap();
        let dir = self.0.join("rt");
        let daemon = start_service(
            LaunchArgs {
                target: DaemonTarget {
                    kind: Default::default(),
                    directory: dir.clone(),
                    namespace_id: "test".into(),
                    store_roots: Some(vec![dir]),
                },
                foreground: true,
                host_config: Some(host),
                replacing: None,
                provider_digest: None,
                config_digest: None,
            },
            ServiceOptions::new(manager, factories, self.0.join("coordinator")),
            Arc::new(SessionServer::new(Arc::new(|package| match package {
                POWERLINE => Some(Box::new(PowerlineExtension)),
                COMPACTION => Some(Box::new(SessionCompactionExtension)),
                _ => None,
            }))),
        )
        .await
        .unwrap();
        let mut peer = Peer {
            wire: BufReader::new(connect_local_ipc(daemon.owner.target()).await.unwrap()),
            expected: json!(daemon.owner.identity()),
            frames: Vec::new(),
        };
        peer.call("hello", json!({"clientVersion":"fixture","protocol":1,"kind":"headless","interactionKinds":[],"capabilities":[],"target":daemon.owner.target().protocol_target()}), None).await;
        (daemon, peer)
    }

    fn logs(&self) -> Vec<Value> {
        let path = self.agent().join("storage/agent/logs/felan.jsonl");
        match fs::read_to_string(path) {
            Ok(text) => text
                .lines()
                .map(|line| felan_json::parse(line).unwrap())
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("reading agent logs: {error}"),
        }
    }
}

struct Peer {
    wire: BufReader<UnixStream>,
    expected: Value,
    frames: Vec<Value>,
}

impl Peer {
    async fn next(&mut self) {
        let mut line = String::new();
        assert_ne!(
            self.wire.read_line(&mut line).await.unwrap(),
            0,
            "daemon closed the socket"
        );
        self.frames.push(felan_json::parse(&line).unwrap());
    }

    async fn send(&mut self, op: &str, params: Value, session: Option<&str>) -> String {
        let id = SystemSources.session_id().unwrap();
        let mut request = json!({"v":1,"id":id,"op":op,"params":params});
        if let Some(session) = session {
            request["session"] = session.into();
        }
        let mut wire = felan_json::to_string(&request);
        wire.push('\n');
        self.wire.write_all(wire.as_bytes()).await.unwrap();
        id
    }

    async fn wait(&mut self, predicate: impl Fn(&Value) -> bool) -> &Value {
        let index = loop {
            if let Some(index) = self.frames.iter().position(&predicate) {
                break index;
            }
            self.next().await;
        };
        &self.frames[index]
    }

    async fn reply(&mut self, op: &str, id: &str) -> Value {
        let reply = self.wait(|frame| frame["re"] == id).await;
        assert_eq!(reply["outcome"], "accepted", "{op}: {reply}");
        reply["result"].clone()
    }

    async fn call(&mut self, op: &str, params: Value, session: Option<&str>) -> Value {
        let id = self.send(op, params, session).await;
        self.reply(op, &id).await
    }

    async fn attach(&mut self, session: &str) -> Value {
        self.call("attach", json!({"expected":self.expected}), Some(session))
            .await
    }

    async fn fillers(&mut self, cwd: &Path, count: usize) -> Vec<(String, Value)> {
        let mut fillers = Vec::new();
        for _ in 0..count {
            let created = self.call("sessions.create", json!({"cwd":cwd}), None).await;
            let session = created["sessionId"].as_str().unwrap();
            let attached = self.attach(session).await;
            fillers.push((session.to_owned(), attached["attachmentId"].clone()));
        }
        fillers
    }

    async fn detach(&mut self, session: &str, attachment: &Value) {
        self.call("detach", json!({"attachmentId":attachment}), Some(session))
            .await;
    }

    async fn residency(&mut self, session: &str) -> Value {
        let view = self
            .call("sessions.list", json!({"root":session}), None)
            .await;
        view["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session"] == session)
            .unwrap_or_else(|| panic!("{session} missing from sessions.list: {view}"))["residency"]
            .clone()
    }
}

#[derive(Default)]
struct SavingsProbe {
    opens: AtomicUsize,
    root_thread: Mutex<Option<ThreadId>>,
    control_thread: Mutex<Option<ThreadId>>,
    entered: Notify,
    cancelled: Notify,
    release: Notify,
    returned: Notify,
}

struct SavingsFactory(Arc<SavingsProbe>);

#[async_trait]
impl ProviderFactory for SavingsFactory {
    fn declaration(&self) -> Declaration {
        Declaration {
            scope: ProviderScope::Session,
            provides: vec![USAGE_SERVICE.key().to_string()],
            requires: vec![],
            optional: vec![],
            options: None,
        }
    }

    async fn create(&self, context: CreateContext) -> felan_daemon::Result<Instance> {
        let session = &context.session.as_ref().unwrap().session_id;
        let value = match session.as_str() {
            ROOT if self.0.opens.fetch_add(1, Ordering::SeqCst) == 0 => LATE,
            ROOT => SUCCESSOR,
            CONTROL => SURVIVOR,
            _ => 0.,
        };
        let provider = Arc::new(SavingsSource {
            probe: self.0.clone(),
            value,
        });
        Ok(Instance {
            implementations: [(
                USAGE_SERVICE.key().to_string(),
                Service::Extension(ProvidedService::new(&USAGE_SERVICE, provider)),
            )]
            .into_iter()
            .collect(),
            hooks: Box::new(NoopHooks),
            inline_extensions: vec![],
        })
    }
}

struct NoopHooks;

#[async_trait]
impl ProviderHooks for NoopHooks {
    async fn dispose(&self) -> felan_daemon::Result<()> {
        Ok(())
    }
}

struct SavingsSource {
    probe: Arc<SavingsProbe>,
    value: f64,
}

#[async_trait]
impl UsageService for SavingsSource {
    async fn query_savings(
        &self,
        _: i64,
        _: i64,
        signal: Option<&CancellationToken>,
    ) -> felan_extension::Result<SavingsSummary> {
        if self.value == LATE {
            *self.probe.root_thread.lock().unwrap() = Some(thread::current().id());
            self.probe.entered.notify_one();
            signal.unwrap().cancelled().await;
            self.probe.cancelled.notify_one();
            self.probe.release.notified().await;
            self.probe.returned.notify_one();
        } else if self.value == SURVIVOR {
            *self.probe.control_thread.lock().unwrap() = Some(thread::current().id());
        }
        Ok(SavingsSummary {
            saved_cost_usd: self.value,
            has_unpriced_measurements: false,
        })
    }
}

fn savings(view: &Value) -> Option<Value> {
    if view["hint"]["id"] != "felan.powerline" {
        return None;
    }
    let item = view["items"]
        .as_array()?
        .iter()
        .find(|item| item["id"] == "savings")?;
    felan_json::parse(item["values"]["data"].as_str()?).ok()
}

async fn assert_savings(peer: &mut Peer, id: &str, attach: &Value, cost: f64) {
    let has_total = |view: &Value| {
        savings(view).is_some_and(|s| {
            s["loading"] == false && s["result"]["savedCostUsd"].as_f64() == Some(cost)
        })
    };
    if !attach["snapshot"]["presentation"]
        .as_array()
        .unwrap()
        .iter()
        .any(has_total)
    {
        peer.wait(|frame| frame["session"] == id && has_total(&frame["change"]["presentation"]))
            .await;
    }
}

async fn savings_refresh(fixture: Fixture, threads: usize) {
    fixture.seed(ROOT, None);
    fixture.seed(CONTROL, None);
    let probe = Arc::new(SavingsProbe::default());
    let (daemon, mut peer) = fixture.start(POWERLINE, Some(probe.clone())).await;
    let target = peer.attach(ROOT).await;
    probe.entered.notified().await;
    let survivor = peer.attach(CONTROL).await;
    assert_savings(&mut peer, CONTROL, &survivor, SURVIVOR).await;
    assert_eq!(
        *probe.root_thread.lock().unwrap() == *probe.control_thread.lock().unwrap(),
        threads == 1,
        "the two roots did not use the expected owners"
    );
    let mut fillers = peer.fillers(&fixture.0.join("work"), 8).await;
    peer.detach(ROOT, &target["attachmentId"]).await;
    for (id, attachment) in fillers.drain(..7) {
        peer.detach(&id, &attachment).await;
    }
    assert_eq!(peer.residency(ROOT).await, "warm");
    let (last, attachment) = fillers.pop().unwrap();
    let detach = peer
        .send("detach", json!({"attachmentId":attachment}), Some(&last))
        .await;
    probe.cancelled.notified().await;
    probe.release.notify_one();
    probe.returned.notified().await;
    peer.reply("detach", &detach).await;
    assert_eq!(peer.residency(ROOT).await, "evicted");
    assert_eq!(probe.opens.load(Ordering::SeqCst), 1);

    let reopened = peer.attach(ROOT).await;
    assert_savings(&mut peer, ROOT, &reopened, SUCCESSOR).await;
    assert_eq!(probe.opens.load(Ordering::SeqCst), 2);
    let survivor = peer.attach(CONTROL).await;
    assert_savings(&mut peer, CONTROL, &survivor, SURVIVOR).await;
    for view in peer.frames.iter().flat_map(|frame| {
        frame["result"]["snapshot"]["presentation"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(std::iter::once(&frame["change"]["presentation"]))
    }) {
        assert_ne!(
            savings(view).and_then(|s| s["result"]["savedCostUsd"].as_f64()),
            Some(LATE),
            "{view}"
        );
    }
    stop(&daemon).await;
    let errors: Vec<_> = fixture
        .logs()
        .into_iter()
        .filter(|log| log["level"] == "error")
        .collect();
    assert!(errors.is_empty(), "late savings errors: {errors:?}");
}

fn assistant(cache_time: Option<i64>) -> Value {
    let cached = if cache_time.is_some() { 250_000 } else { 0 };
    json!({
        "role":"assistant","content":[{"type":"text","text":"Fixture reply"}],
        "api":"openai-completions","provider":"fixture","model":"fixture","stopReason":"stop",
        "timestamp":cache_time.unwrap_or_else(|| SystemSources.now_ms()),
        "usage":{"input":1,"output":2,"cacheRead":0,"cacheWrite":cached,"cacheWrite1h":0,"totalTokens":cached+3,
            "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}
    })
}

fn compaction_notice(presentation: &Value) -> bool {
    presentation["kind"] == "notification"
        && presentation["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Prompt cache expires in "))
}

async fn compaction_timer(fixture: Fixture, _: usize) {
    let (daemon, mut peer) = fixture.start(COMPACTION, None).await;
    let cwd = fixture.0.join("work");
    let mut fillers = peer.fillers(&cwd, 5).await;

    // Both roots use the reported five-minute lifetime. The control fires after the old timer was due.
    let deadline = SystemSources.now_ms() + 12_000;
    let cache_time = deadline + 20_000 - 300_000;
    let transcript = fixture.seed(ROOT, Some(cache_time));
    fixture.seed(CONTROL, Some(cache_time + 1_000));
    let target = peer.attach(ROOT).await;
    // Three roots fill the other workers so the live timer runs on the old timer's owner.
    fillers.extend(peer.fillers(&cwd, 3).await);
    peer.attach(CONTROL).await;
    peer.detach(ROOT, &target["attachmentId"]).await;
    for (id, attachment) in fillers {
        peer.detach(&id, &attachment).await;
    }
    assert_eq!(peer.residency(ROOT).await, "evicted");

    // Give the successor a response with no cache activity so only the old timer could fire.
    Transcript::open(&transcript, &fixture.agent())
        .unwrap()
        .append_message(assistant(None))
        .unwrap();
    let reopened = peer.attach(ROOT).await;
    assert_eq!(reopened["snapshot"]["residency"], "warm");
    assert!(
        SystemSources.now_ms() < deadline,
        "eviction and reopen missed the timer deadline"
    );
    let history = fs::read(&transcript).unwrap();

    peer.wait(|frame| {
        frame["session"] == CONTROL && compaction_notice(&frame["change"]["presentation"])
    })
    .await;
    assert_eq!(peer.residency(ROOT).await, "warm");
    assert_eq!(fs::read(transcript).unwrap(), history);
    assert!(!peer.frames.iter().any(|frame| {
        frame["session"] == ROOT && compaction_notice(&frame["change"]["presentation"])
    }));
    stop(&daemon).await;
    let reasons: Vec<_> = fixture
        .logs()
        .into_iter()
        .filter(|log| log["component"] == "session-compaction" && log["sessionId"] == ROOT)
        .map(|log| log["reason"].clone())
        .collect();
    assert_eq!(
        reasons
            .iter()
            .filter(|reason| **reason == "scheduled")
            .count(),
        1,
        "{reasons:?}"
    );
    assert!(
        reasons.iter().any(|reason| reason == "cancelled"),
        "{reasons:?}"
    );
    assert_eq!(
        reasons
            .iter()
            .filter(|reason| **reason == "cache-expiry-unknown")
            .count(),
        1,
        "{reasons:?}"
    );
    assert!(
        reasons.iter().all(|reason| matches!(
            reason.as_str(),
            Some("scheduled" | "cancelled" | "cache-expiry-unknown")
        )),
        "evicted timer ran: {reasons:?}"
    );
}

async fn stop(daemon: &DaemonService) {
    assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
    daemon.lifecycle.stopped().await;
}
