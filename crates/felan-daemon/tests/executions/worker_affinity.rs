use super::SessionServer;
use crate::{
    executions::{command_error, residency_tests::respond_to_model},
    ipc::connect_local_ipc,
    lifecycle::{DaemonService, ServiceOptions, start_service},
    provider::local::local_installation,
    target::LaunchArgs,
    test_support::{Fixture, isolated_with_env},
};
use async_trait::async_trait;
use felan_extension::{
    Extension, Init,
    hooks::{AgentStart, SessionShutdown, SessionStart},
    services::ExecutionInput,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    thread::{self, ThreadId},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, UnixStream},
    sync::oneshot,
    time::timeout,
};

static HOOKS: Mutex<Vec<(String, &'static str, ThreadId)>> = Mutex::new(Vec::new());

struct ObserveThread;
#[async_trait]
impl Extension for ObserveThread {
    fn name(&self) -> &str {
        "test-thread"
    }

    async fn register(&self, init: &mut Init<'_>) -> felan_extension::Result<()> {
        init.api.registration.on::<SessionStart>(|_, context| {
            Box::pin(async move {
                HOOKS.lock().unwrap().push((
                    context.session_id.clone(),
                    "open",
                    thread::current().id(),
                ));
                Ok(None)
            })
        })?;
        init.api.registration.on::<AgentStart>(|_, context| {
            Box::pin(async move {
                HOOKS.lock().unwrap().push((
                    context.session_id.clone(),
                    "run",
                    thread::current().id(),
                ));
                Ok(None)
            })
        })?;
        init.api.registration.on::<SessionShutdown>(|_, context| {
            Box::pin(async move {
                HOOKS.lock().unwrap().push((
                    context.session_id.clone(),
                    "shutdown",
                    thread::current().id(),
                ));
                Ok(None)
            })
        })?;
        Ok(())
    }
}

type ShutdownGate = (oneshot::Sender<()>, oneshot::Receiver<()>);
static SHUTDOWN_GATE: Mutex<Option<ShutdownGate>> = Mutex::new(None);

struct GateShutdown;
#[async_trait]
impl Extension for GateShutdown {
    fn name(&self) -> &str {
        "gate-shutdown"
    }

    async fn register(&self, init: &mut Init<'_>) -> felan_extension::Result<()> {
        init.api.registration.on::<SessionShutdown>(|_, _| {
            let gate = SHUTDOWN_GATE.lock().unwrap().take();
            Box::pin(async move {
                if let Some((entered, release)) = gate {
                    entered.send(()).unwrap();
                    let _ = release.await;
                }
                Ok(None)
            })
        })?;
        Ok(())
    }
}

struct ShutdownPresentation {
    log: bool,
}
#[async_trait]
impl Extension for ShutdownPresentation {
    fn name(&self) -> &str {
        "shutdown-presentation"
    }

    async fn register(&self, init: &mut Init<'_>) -> felan_extension::Result<()> {
        let logger = self
            .log
            .then(|| init.api.runtime.logger().child(Default::default()));
        init.api
            .registration
            .on::<SessionShutdown>(move |_, context| {
                let gate = SHUTDOWN_GATE.lock().unwrap().take();
                let logger = logger.clone();
                Box::pin(async move {
                    context.set_status("shutdown", None)?;
                    if let Some(logger) = logger {
                        logger.debug(Default::default(), Some("fixture shutdown log"));
                    }
                    if let Some((entered, release)) = gate {
                        entered.send(()).unwrap();
                        release.await.unwrap();
                    }
                    Ok(None)
                })
            })?;
        Ok(())
    }
}

struct Peer {
    reader: BufReader<UnixStream>,
    frames: Vec<Value>,
}

impl Peer {
    async fn next(&mut self) -> Value {
        let mut line = String::new();
        assert_ne!(self.reader.read_line(&mut line).await.unwrap(), 0);
        let value = felan_json::parse(&line).unwrap();
        self.frames.push(value.clone());
        value
    }

    async fn call(&mut self, op: &str, params: Value, session: Option<&str>) -> (String, Value) {
        let id = felan_session::Sources::session_id(&mut felan_session::SystemSources).unwrap();
        let mut request = json!({"v":1,"id":id,"op":op,"params":params});
        if let Some(session) = session {
            request["session"] = session.into();
        }
        self.reader
            .write_all(&felan_protocol::encode_frame(&request).unwrap())
            .await
            .unwrap();
        loop {
            let reply = self.next().await;
            if reply["re"] == id {
                assert_eq!(reply["outcome"], "accepted", "{op}: {reply}");
                return (id, reply["result"].clone());
            }
        }
    }
}

async fn start_fixture(
    fixture: &Fixture,
    base_url: &str,
    server: Arc<SessionServer>,
) -> (DaemonService, Peer) {
    let target = fixture.input();
    let host = fixture.0.join("host.json");
    let services = ["runtime", "session-runtime", "models"].map(|id|
        json!({"id":format!("felan.{id}"),"major":1,"use":format!("@felan-ai/felan/providers/{id}")})
    );
    std::fs::write(
        &host,
        felan_json::to_string(&json!({"version":1,"services":services,"extensions":[]})),
    )
    .unwrap();
    let agent = target.directory.join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("settings.json"),
        br#"{"defaultProvider":"fixture","defaultModel":"fixture"}"#,
    )
    .unwrap();
    std::fs::write(agent.join("models.json"), felan_json::to_string(&json!({"providers":{"fixture":{"baseUrl":base_url,"api":"openai-completions","apiKey":"fixture","models":[{"id":"fixture"}]}}}))).unwrap();
    let (manager, factories) = local_installation([], Default::default()).unwrap();
    let daemon = start_service(
        LaunchArgs {
            target,
            foreground: true,
            host_config: Some(host),
            replacing: None,
            provider_digest: None,
            config_digest: None,
        },
        ServiceOptions::new(manager, factories, fixture.coord()),
        server,
    )
    .await
    .unwrap();
    let mut peer = Peer {
        reader: BufReader::new(connect_local_ipc(daemon.owner.target()).await.unwrap()),
        frames: Vec::new(),
    };
    peer.call("hello", json!({"clientVersion":"fixture","protocol":1,"kind":"headless","interactionKinds":[],"capabilities":[],"target":daemon.owner.target().protocol_target()}), None).await;
    (daemon, peer)
}

#[tokio::test]
async fn eviction_and_stop_dispose_sessions_on_their_owners() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::eviction_and_stop_dispose_sessions_on_their_owners",
        &[("FELAN_DAEMON_THREADS", "2")],
    ) else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        let server = Arc::new(
            SessionServer::new(Arc::new(|_| None))
                .with_session_extension(|_| Ok(Some(Box::new(ObserveThread)))),
        );
        let (daemon, mut peer) =
            start_fixture(&fixture, "http://127.0.0.1:1/v1", server.clone()).await;
        let (_, evicted) = peer
            .call("sessions.create", json!({"cwd":fixture.0}), None)
            .await;
        let (_, stopped) = peer
            .call("sessions.create", json!({"cwd":fixture.0}), None)
            .await;
        let evicted = evicted["sessionId"].as_str().unwrap();
        let stopped = stopped["sessionId"].as_str().unwrap();
        peer.call(
            "attach",
            json!({"expected":daemon.owner.identity()}),
            Some(stopped),
        )
        .await;

        let (entered, ready) = tokio::sync::oneshot::channel();
        let (release, gate) = std::sync::mpsc::channel();
        let owner = server.reg().session_owner(evicted).unwrap().unwrap();
        let blocked = owner.runtime().spawn(async move {
            entered.send(()).unwrap();
            let _ = gate.recv();
        });
        ready.await.unwrap();
        let mut sweep = std::pin::pin!(server.reg().evict_idle_at(|| u64::MAX));
        assert!(futures::poll!(&mut sweep).is_pending());
        {
            let hooks = HOOKS.lock().unwrap();
            assert!(
                !hooks
                    .iter()
                    .any(|(id, event, _)| id == evicted && *event == "shutdown")
            );
        }
        release.send(()).unwrap();
        blocked.await.unwrap();
        sweep.await.unwrap();
        assert!(server.reg().entry(evicted).is_err());
        assert!(server.reg().entry(stopped).is_ok());

        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        daemon.lifecycle.stopped().await;
        let hooks = HOOKS.lock().unwrap();
        for id in [evicted, stopped] {
            let (_, _, owner) = hooks
                .iter()
                .find(|(seen, event, _)| seen == id && *event == "open")
                .unwrap();
            assert!(hooks.iter().any(|(seen, event, thread)| seen == id
                && *event == "shutdown"
                && thread == owner));
        }
    })
    .await
    .expect("the idle sweep or stop did not settle");
}

#[tokio::test]
async fn restore_waits_until_reload_has_removed_the_old_entry() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::restore_waits_until_reload_has_removed_the_old_entry",
        &[("FELAN_DAEMON_THREADS", "2")],
    ) else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        let (entered, closed) = oneshot::channel();
        let (release, gate) = oneshot::channel();
        *SHUTDOWN_GATE.lock().unwrap() = Some((entered, gate));
        let server = Arc::new(
            SessionServer::new(Arc::new(|_| None))
                .with_session_extension(|_| Ok(Some(Box::new(GateShutdown)))),
        );
        let (daemon, mut peer) =
            start_fixture(&fixture, "http://127.0.0.1:1/v1", server.clone()).await;
        let (_, root) = peer
            .call("sessions.create", json!({"cwd":fixture.0}), None)
            .await;
        let id = root["sessionId"].as_str().unwrap();
        let registry = server.reg();
        let old = registry.entry(id).unwrap();
        let worker = registry.session_owner(id).unwrap().unwrap().runtime();
        let reload = worker.spawn({
            let registry = registry.clone();
            let id = id.to_owned();
            async move { registry.close_for_reload(&id).await }
        });
        closed.await.unwrap();
        let (polled, waiting) = oneshot::channel();
        let restore = worker.spawn({
            let registry = registry.clone();
            let id = id.to_owned();
            async move {
                let mut restore = std::pin::pin!(registry.restore(&id));
                match futures::poll!(&mut restore) {
                    std::task::Poll::Ready(result) => {
                        polled.send(false).unwrap();
                        result
                    }
                    std::task::Poll::Pending => {
                        polled.send(true).unwrap();
                        restore.await
                    }
                }
            }
        });
        assert!(waiting.await.unwrap());
        release.send(()).unwrap();
        reload.await.unwrap().unwrap();
        assert!(!Arc::ptr_eq(&old, &restore.await.unwrap().unwrap()));
        drop(peer);
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        daemon.lifecycle.stopped().await;
    })
    .await
    .expect("reload and restore did not settle");
}

#[tokio::test]
async fn stop_writes_final_frames_when_shutdown_submitted_an_agent_log() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::stop_writes_final_frames_when_shutdown_submitted_an_agent_log",
        &[("FELAN_DAEMON_THREADS", "4")],
    ) else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        let frames = shutdown_frames(&fixture, true).await;
        let changes: Vec<_> = frames
            .iter()
            .map(|frame| frame["change"]["type"].as_str().unwrap())
            .collect();
        assert_eq!(changes, ["presentation.removed", "metadata.updated"]);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stop_drops_final_frames_when_only_owner_cleanup_waits() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::stop_drops_final_frames_when_only_owner_cleanup_waits",
        &[("FELAN_DAEMON_THREADS", "4")],
    ) else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        assert!(shutdown_frames(&fixture, false).await.is_empty());
    })
    .await
    .unwrap();
}

async fn shutdown_frames(fixture: &Fixture, log: bool) -> Vec<Value> {
    let (entered, waiting) = oneshot::channel();
    let (release, gate) = oneshot::channel();
    *SHUTDOWN_GATE.lock().unwrap() = Some((entered, gate));
    let extension: super::SessionExtensionFactory = if log {
        |_| Ok(Some(Box::new(ShutdownPresentation { log: true })))
    } else {
        |_| Ok(Some(Box::new(ShutdownPresentation { log: false })))
    };
    let server = Arc::new(SessionServer::new(Arc::new(|_| None)).with_session_extension(extension));
    let (daemon, mut peer) = start_fixture(fixture, "http://127.0.0.1:1/v1", server.clone()).await;
    let (_, root) = peer
        .call("sessions.create", json!({"cwd":fixture.0}), None)
        .await;
    let root = root["sessionId"].as_str().unwrap();
    peer.call(
        "attach",
        json!({"expected":daemon.owner.identity()}),
        Some(root),
    )
    .await;
    let (_, stop) = peer
        .call(
            "host.stop",
            json!({"expected":daemon.owner.identity(),"mode":"drain"}),
            None,
        )
        .await;
    assert_eq!(stop["state"], "draining");
    waiting.await.unwrap();
    if log {
        // The worker is still disposing the session when the log write finishes.
        server.reg().agent_logs.close().await;
        let file = fixture
            .input()
            .directory
            .join("agent/storage/agent/logs/felan.jsonl");
        assert!(
            std::fs::read_to_string(file)
                .unwrap()
                .contains("fixture shutdown log")
        );
    }
    release.send(()).unwrap();
    daemon.lifecycle.stopped().await;
    let mut frames = Vec::new();
    let mut line = String::new();
    while peer.reader.read_line(&mut line).await.unwrap() != 0 {
        frames.push(felan_json::parse(&line).unwrap());
        line.clear();
    }
    frames
}

#[tokio::test]
async fn shell_presentation_precedes_its_reply_on_the_worker() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::shell_presentation_precedes_its_reply_on_the_worker",
        &[("FELAN_DAEMON_THREADS", "2")],
    ) else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        let server = Arc::new(SessionServer::new(Arc::new(|_| None)));
        let (daemon, mut peer) = start_fixture(&fixture, "http://127.0.0.1:1/v1", server).await;
        let (_, root) = peer
            .call("sessions.create", json!({"cwd":fixture.0}), None)
            .await;
        let root = root["sessionId"].as_str().unwrap();
        peer.call(
            "attach",
            json!({"expected":daemon.owner.identity()}),
            Some(root),
        )
        .await;
        let (_, result) = peer
            .call(
                "shell.execute",
                json!({"command":"printf violet","includeInContext":false}),
                Some(root),
            )
            .await;
        // The worker has no await between staging the initial presentation and queuing the reply.
        // The pump cannot run there; the initial presentation must already be on the connection.
        assert!(peer.frames.iter().any(|frame| {
            let change = &frame["change"];
            change["type"] == "presentation.updated"
                && change["presentation"]["id"] == result["resourceId"]
                && change["presentation"]["revision"] == 1
        }));
        drop(peer);
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        daemon.lifecycle.stopped().await;
    })
    .await
    .expect("the shell did not settle and drain");
}

#[tokio::test]
async fn two_trees_run_on_their_owners_and_one_client_receives_each_stream_in_order() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::two_trees_run_on_their_owners_and_one_client_receives_each_stream_in_order",
        &[("FELAN_DAEMON_THREADS", "2")],
    ) else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let model = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut socket, _) = listener.accept().await.unwrap();
                respond_to_model(&mut socket, "Fixture reply.").await;
            }
        });
        let server = Arc::new(
            SessionServer::new(Arc::new(|_| None))
                .with_session_extension(|_| Ok(Some(Box::new(ObserveThread)))),
        );
        let (daemon, mut peer) = start_fixture(&fixture, &base_url, server.clone()).await;
        let mut trees = Vec::new();
        for _ in 0..2 {
            let (_, root) = peer
                .call("sessions.create", json!({"cwd":fixture.0}), None)
                .await;
            let root = root["sessionId"].as_str().unwrap().to_owned();
            peer.call(
                "attach",
                json!({"expected":daemon.owner.identity()}),
                Some(&root),
            )
            .await;
            let child = server
                .reg()
                .create_execution(
                    &root,
                    ExecutionInput {
                        prompt: "Work.".into(),
                        description: "Child work".into(),
                        append_system_prompt: None,
                        model: None,
                        thinking: None,
                        max_turns: None,
                        timeout_ms: None,
                        label: None,
                        allow_children: None,
                        excluded_tools: None,
                        notify_on_completion: Some(false),
                    },
                    None,
                )
                .await
                .map_err(command_error)
                .unwrap();
            trees.push((root, child.id));
        }
        let mut prompts = Vec::new();
        for (root, _) in &trees {
            prompts.push(
                peer.call("prompt", json!({"text":"Work."}), Some(root))
                    .await,
            );
        }
        for (root, child) in &trees {
            let entry = server.reg().entry(child).unwrap();
            entry
                .run_done
                .subscribe()
                .wait_for(|done| *done)
                .await
                .unwrap();
            let child_result = server
                .reg()
                .input
                .store
                .lock()
                .unwrap()
                .session_metadata(child)
                .unwrap();
            assert_eq!(child_result["execution"]["outcome"], "completed");
            assert_eq!(&child_result["root"], root);
        }
        model.await.unwrap();
        for ((root, _), (reply, result)) in trees.iter().zip(&prompts) {
            let is_idle = |frame: &Value| {
                frame["session"] == *root
                    && frame["change"]["run"]["id"] == result["runId"]
                    && frame["change"]["run"]["state"] == "idle"
            };
            while !peer.frames.iter().any(is_idle) {
                peer.next().await;
            }
            let reply_at = peer.frames.iter().position(|f| f["re"] == *reply).unwrap();
            let stop_at = peer.frames.iter().position(is_idle).unwrap();
            let mut text = String::new();
            let mut last_revision = None;
            for (position, frame) in peer
                .frames
                .iter()
                .enumerate()
                .filter(|(_, f)| f["session"] == *root)
            {
                if let Some(revision) = frame["rev"].as_i64() {
                    assert!(last_revision.is_none_or(|last| revision > last));
                    last_revision = Some(revision);
                }
                if frame["stream"]["kind"] == "assistant" {
                    assert!((reply_at + 1..stop_at).contains(&position));
                    assert_eq!(
                        frame["stream"]["offset"].as_u64().unwrap(),
                        text.chars().count() as u64
                    );
                    text.push_str(frame["text"].as_str().unwrap());
                }
            }
            assert_eq!(text, "Fixture reply.");
        }
        {
            let hooks = HOOKS.lock().unwrap();
            let mut owners = Vec::new();
            for (root, child) in &trees {
                let thread = hooks
                    .iter()
                    .find(|(id, event, _)| id == root && *event == "open")
                    .unwrap()
                    .2;
                assert_ne!(thread, thread::current().id());
                for id in [root, child] {
                    for event in ["open", "run"] {
                        assert!(hooks.contains(&(id.clone(), event, thread)));
                    }
                    assert!(
                        hooks
                            .iter()
                            .filter(|(seen, _, _)| seen == id)
                            .all(|(_, _, seen_thread)| *seen_thread == thread)
                    );
                }
                owners.push(thread);
            }
            assert_ne!(owners[0], owners[1]);
        }
        drop(peer);
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        daemon.lifecycle.stopped().await;
    })
    .await
    .expect("the two trees did not settle and drain");
}

#[tokio::test]
async fn connector_snapshot_and_history_wait_for_the_resident_owner() {
    use crate::remote::ViewRead;

    let Some(fixture) = isolated_with_env(
        "server::thread_tests::connector_snapshot_and_history_wait_for_the_resident_owner",
        &[("FELAN_DAEMON_THREADS", "4")],
    ) else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        let server = Arc::new(SessionServer::new(Arc::new(|_| None)));
        let (daemon, mut peer) =
            start_fixture(&fixture, "http://127.0.0.1:1/v1", server.clone()).await;
        let (_, created) = peer
            .call("sessions.create", json!({"cwd":fixture.0}), None)
            .await;
        let root = created["sessionId"].as_str().unwrap();
        let owner = server.reg().session_owner(root).unwrap().unwrap();
        let (entered, ready) = oneshot::channel();
        let (release, gate) = std::sync::mpsc::channel();
        let blocked = owner.runtime().spawn(async move {
            entered.send(()).unwrap();
            let _ = gate.recv();
        });
        ready.await.unwrap();

        let mut snapshot =
            std::pin::pin!(ViewRead::Snapshot.on_owner(server.reg().clone(), root.into()));
        let mut history = std::pin::pin!(
            ViewRead::History {
                cursor: "".into(),
                revision: 1,
            }
            .on_owner(server.reg().clone(), root.into())
        );
        assert!(futures::poll!(&mut snapshot).is_pending());
        assert!(futures::poll!(&mut history).is_pending());

        release.send(()).unwrap();
        blocked.await.unwrap();
        let snapshot = snapshot.await.unwrap().unwrap();
        let history = history.await.unwrap().unwrap();
        assert_eq!(snapshot["session"], root);
        assert_eq!(history["entries"], snapshot["history"]["entries"]);
        assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
        daemon.lifecycle.stopped().await;
    })
    .await
    .unwrap();
}

#[path = "shutdown_questions.rs"]
mod shutdown_questions;
