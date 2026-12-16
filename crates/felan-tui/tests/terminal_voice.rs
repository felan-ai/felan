#![cfg(unix)]

use felan_client::{DaemonTarget, SessionClient, SessionClientOptions, transport::Connection};
use felan_protocol::{ClientKind, wire::encode_frame};
use felan_tui::{
    commands::tui_commands,
    controller::{SessionEntry, TuiSessionController},
    interactions::LocalDialogs,
    voice::{TerminalVoice, parse_voice_key, parse_voice_key_for, status_segment},
};
use felan_tui_dialogs::{dialogs::TuiDialogs, keybindings::create_client_keybindings};
use felan_tui_screen::{Terminal, Tui};
use felan_tui_view::theme::{ThemeOptions, default_client_theme};
use felan_voice_protocol::{
    Listener, Subscription, VoiceCommand, VoiceEngineHandle, VoiceResult, VoiceStatus,
};
use felan_voice_runtime::{
    control::{ControlServer, Launcher},
    endpoint::ControlTarget,
    serve_control,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    fs::File,
    future::Future,
    io,
    path::Path,
    pin::Pin,
    rc::Rc,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    sync::{Notify, mpsc, watch},
    task::LocalSet,
};

fn recordings() -> Vec<Value> {
    felan_json::parse(include_str!("terminal-voice-cases.json"))
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn original_terminal_voice_pure_cases() {
    let command = tui_commands(&[])
        .into_iter()
        .find(|command| command.name == "voice")
        .unwrap();
    let complete = command.argument_completions.unwrap();
    let mut matched = 0;
    for case in recordings() {
        let actual = match case["kind"].as_str().unwrap() {
            "key" => {
                let key = case["input"].as_str().unwrap();
                let platform = case["platform"].as_str().unwrap();
                let actual = parse_voice_key_for(key, platform);
                if platform
                    == if cfg!(target_os = "macos") {
                        "darwin"
                    } else {
                        "linux"
                    }
                {
                    assert_eq!(parse_voice_key(key), actual);
                }
                json!(actual)
            }
            "status" => json!(status_segment(
                &serde_json::from_value(case["input"].clone()).unwrap()
            )),
            "completions" => json!(
                complete(case["input"].as_str().unwrap())
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|item| json!({"value":item.value,"label":item.label}))
                    .collect::<Vec<_>>()
            ),
            _ => continue,
        };
        assert_eq!(
            felan_json::to_string(&actual),
            felan_json::to_string(&case["expected"]),
            "{case}"
        );
        matched += 1;
    }
    assert_eq!(matched, 65);
    println!("{matched} original terminal voice key, status and completion cases matched");
}

struct TestTerminal;
impl Terminal for TestTerminal {
    fn start(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn stop(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn write(&mut self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn columns(&self) -> usize {
        100
    }
    fn rows(&self) -> usize {
        40
    }
}

struct Engine {
    status: Mutex<Arc<VoiceStatus>>,
    listeners: Mutex<Vec<Listener<Arc<VoiceStatus>>>>,
    commands: Mutex<Vec<Value>>,
    changed: watch::Sender<usize>,
    closes: AtomicUsize,
}
impl Engine {
    fn new(change: &Value) -> Arc<Self> {
        let mut status =
            json!({"phase":"off","mode":"idle","micMuted":true,"sessions":[],"captions":[]});
        if let Some(change) = change.as_object() {
            for (key, value) in change {
                status[key] = value.clone();
            }
        }
        Arc::new(Self {
            status: Mutex::new(Arc::new(serde_json::from_value(status).unwrap())),
            listeners: Mutex::default(),
            commands: Mutex::default(),
            changed: watch::channel(0).0,
            closes: AtomicUsize::new(0),
        })
    }
    async fn saw(&self, count: usize) {
        let mut changed = self.changed.subscribe();
        changed
            .wait_for(|_| self.commands.lock().unwrap().len() >= count)
            .await
            .unwrap();
    }
}
impl VoiceEngineHandle for Engine {
    fn status(&self) -> Arc<VoiceStatus> {
        self.status.lock().unwrap().clone()
    }
    fn on_status(&self, listener: Listener<Arc<VoiceStatus>>) -> Subscription {
        self.listeners.lock().unwrap().push(listener);
        Subscription::empty()
    }
    fn dispatch(&self, command: VoiceCommand) {
        let mut commands = self.commands.lock().unwrap();
        commands.push(serde_json::to_value(command).unwrap());
        self.changed.send_replace(commands.len());
    }
    fn close<'a, 'b>(&'a self) -> Pin<Box<dyn Future<Output = VoiceResult<()>> + Send + 'b>>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async move {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}
struct NoLaunch(AtomicUsize);
impl Launcher for NoLaunch {
    fn launch<'a, 'b, 'c>(
        &'a self,
        _: &'b Path,
        _: File,
    ) -> Pin<Box<dyn Future<Output = VoiceResult<()>> + Send + 'c>>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(felan_voice_protocol::VoiceError(
                "unexpected launcher".into(),
            ))
        })
    }
}

async fn read(socket: &mut DuplexStream) -> Value {
    let mut bytes = Vec::new();
    loop {
        let byte = socket.read_u8().await.unwrap();
        if byte == b'\n' {
            return felan_json::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
        }
        bytes.push(byte);
    }
}
async fn reply(socket: &mut DuplexStream, request: &Value, result: Value) {
    socket
        .write_all(
            &encode_frame(&json!({"v":1,"re":request["id"],"outcome":"accepted","result":result}))
                .unwrap(),
        )
        .await
        .unwrap();
}

struct Fixture {
    _root: tempfile::TempDir,
    controller: Rc<TuiSessionController>,
    dialogs: LocalDialogs,
    target: ControlTarget,
    calls: Arc<Mutex<Vec<Value>>>,
    daemon: tokio::task::JoinHandle<()>,
}
impl Fixture {
    async fn new(script: &Value) -> Self {
        let root = tempfile::Builder::new()
            .prefix("terminal-voice-")
            .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
            .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::create_dir(root.path().join("agent")).unwrap();
        std::fs::set_permissions(
            root.path().join("agent"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let mut options = SessionClientOptions::new(
            DaemonTarget::isolated(root.path(), "c1-fixture"),
            "fixture",
            ClientKind::Tui,
        );
        let (send, mut receive) = mpsc::unbounded_channel();
        options.connector = Some(Arc::new(move |_| {
            let (client, remote) = tokio::io::duplex(262144);
            send.send(remote).unwrap();
            Box::pin(async move { Ok(Box::new(client) as Box<dyn Connection>) })
        }));
        let client = SessionClient::new(options).unwrap();
        let reference =
            felan_json::parse(include_str!("../../felan-client/recordings/frames.json")).unwrap();
        let mut hello = reference["replies"][0][0]["result"].clone();
        hello["identity"]["agentDir"] = json!(client.target().agent_dir());
        hello["identity"]["rootSet"] = json!(client.target().root_set());
        hello["operations"] = json!(["attach", "detach", "config.get", "config.set"]);
        if script["supported"] != false {
            hello["operations"]
                .as_array_mut()
                .unwrap()
                .push(json!("host.voice.models"));
        }
        let (connected, mut socket) = tokio::join!(client.connect(), async {
            let mut socket = receive.recv().await.unwrap();
            let request = read(&mut socket).await;
            reply(&mut socket, &request, hello).await;
            socket
        });
        connected.unwrap();
        let controller = TuiSessionController::new(client);
        if script["session"] != Value::Null || !script.as_object().unwrap().contains_key("session")
        {
            let mut attached = reference["replies"][3][0]["result"].clone();
            attached["snapshot"]["session"] = json!("session");
            attached["snapshot"]["history"]
                .as_object_mut()
                .unwrap()
                .remove("cursor");
            let (attached_result, ()) = tokio::join!(
                controller.attach("session", SessionEntry::default(), None),
                async {
                    let request = read(&mut socket).await;
                    reply(&mut socket, &request, attached).await;
                }
            );
            attached_result.unwrap();
        }
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let config = script.get("config").cloned().unwrap_or(json!({}));
        let models = script.get("models").cloned().unwrap_or(json!([{"provider":"openai-codex","id":"gpt-live-1.1-codex","label":"GPT-Live","login":"Codex · ChatGPT login","billing":"plan","available":true,"voices":["cove","ash"],"defaultVoice":"cove"}]));
        let daemon = tokio::spawn(async move {
            loop {
                let request = read(&mut socket).await;
                let op = request["op"].as_str().unwrap();
                recorded
                    .lock()
                    .unwrap()
                    .push(json!(["perform", op, request["params"]]));
                let result = match op {
                    "config.get" => json!({"writable":true,"values":{"voice":config}}),
                    "host.voice.models" => json!({"models":models}),
                    "detach" => json!({}),
                    _ => panic!("unexpected request {request}"),
                };
                reply(&mut socket, &request, result).await;
            }
        });
        let theme = Rc::new(
            default_client_theme(ThemeOptions {
                mode: felan_tui_core::colors::TerminalColorMode::Ansi256,
                attributes: false,
            })
            .unwrap(),
        );
        let theme: felan_tui_dialogs::dialogs::ThemeSource = Rc::new(move || theme.clone());
        let dialogs = LocalDialogs {
            tui: Rc::new(RefCell::new(Tui::new(TestTerminal, Default::default()))),
            dialogs: Rc::new(RefCell::new(TuiDialogs::new(theme.clone()))),
            theme,
            keys: Arc::new(RwLock::new(create_client_keybindings(Default::default()))),
            version: "fixture".into(),
            wake: Rc::new(Notify::new()),
        };
        let target = ControlTarget::new(root.path().join("agent"), "terminal-voice-fixture");
        Self {
            _root: root,
            controller,
            dialogs,
            target,
            calls,
            daemon,
        }
    }
    async fn close(self) {
        self.daemon.abort();
        let _ = self.daemon.await;
        self.controller.client.close().await;
    }
}

#[tokio::test]
async fn original_terminal_voice_adapter_start_stop_cleanup() {
    LocalSet::new().run_until(async {
        tokio::time::timeout(Duration::from_secs(30), async {
            let mut matched = 0;
            for case in recordings().into_iter().filter(|case| case["kind"] == "adapter" && (case["input"]["argument"] != "setup" || case["name"] == "unsupported" || case["name"] == "no-models")) {
                let script = &case["input"];
                let fixture = Fixture::new(script).await;
                let engine = Engine::new(&script["connected"]);
                let needs_engine = script["connected"].is_object() || matches!(case["name"].as_str(), Some("start-with-available-model" | "start-with-saved-model"));
                let server: Option<ControlServer> = if needs_engine { Some(serve_control(engine.clone(), &fixture.target).await.unwrap()) } else { None };
                let launcher = Arc::new(NoLaunch(AtomicUsize::new(0)));
                let voice = TerminalVoice::new(fixture.controller.clone(), fixture.target.clone(), launcher.clone(), Rc::new(|| {}));
                tokio::task::yield_now().await;
                assert_eq!(launcher.0.load(Ordering::SeqCst), 0);
                if let Some(server) = &server { assert_eq!(server.clients(), 0, "eager connection"); }
                assert!(fixture.calls.lock().unwrap().is_empty());
                let accepted = voice.submit(fixture.dialogs.clone(), script["argument"].as_str().unwrap()).await;
                assert_eq!(json!(accepted), case["expected"]["accepted"], "{} accepted", case["name"]);
                assert_eq!(json!(voice.status_text()), case["expected"]["statusText"], "{} status", case["name"]);
                let expected_calls = case["expected"]["calls"].as_array().unwrap();
                let notices: Vec<_> = expected_calls.iter().filter(|call| call[0] == "notice").map(|call| call[1].as_str().unwrap().to_owned()).collect();
                fixture.controller.with_transcript(|_, notes, _| {
                    let actual: Vec<_> = notes.iter().map(|note| note.text.clone()).collect();
                    assert_eq!(actual, notices, "{} notices", case["name"]);
                });
                let requests: Vec<_> = expected_calls.iter().filter(|call| call[0] == "perform").cloned().collect();
                assert_eq!(*fixture.calls.lock().unwrap(), requests, "{} requests", case["name"]);
                let commands: Vec<_> = expected_calls.iter().filter(|call| call[0] == "dispatch").map(|call| call[1].clone()).collect();
                if !commands.is_empty() { engine.saw(commands.len()).await; }
                voice.close().await;
                assert_eq!(voice.status_text(), "");
                if let Some(server) = server {
                    let mut clients = server.subscribe_clients();
                    clients.wait_for(|count| *count == 0).await.unwrap();
                    assert_eq!(*engine.commands.lock().unwrap(), commands, "{} dispatch and close", case["name"]);
                    assert_eq!(engine.closes.load(Ordering::SeqCst), 0, "remote close ended the engine");
                    server.close().await.unwrap();
                }
                assert_eq!(launcher.0.load(Ordering::SeqCst), 0);
                fixture.close().await;
                matched += 1;
            }
            assert_eq!(matched, 8);
            println!("{matched} original terminal voice adapter cases matched for acceptance, status, requests, dispatch and cleanup");
        }).await.expect("terminal voice adapter replay timed out");
    }).await;
}

#[tokio::test]
async fn lost_engine_drains_status_and_reconnects() {
    LocalSet::new()
        .run_until(async {
            tokio::time::timeout(Duration::from_secs(30), async {
                let fixture =
                    Fixture::new(&json!({"config":{"model":"openai-codex/gpt-live-1.1-codex"}}))
                        .await;
                let engine = Engine::new(&json!({"phase":"listening","mode":"call"}));
                let server = serve_control(engine.clone(), &fixture.target)
                    .await
                    .unwrap();
                let render = Rc::new(Notify::new());
                let changed = render.clone();
                let voice = TerminalVoice::new(
                    fixture.controller.clone(),
                    fixture.target.clone(),
                    Arc::new(NoLaunch(AtomicUsize::new(0))),
                    Rc::new(move || changed.notify_one()),
                );
                assert!(voice.submit(fixture.dialogs.clone(), "").await);
                assert_eq!(voice.status_text(), "voice · listening");
                render.notified().await;
                engine.saw(2).await;
                server.close().await.unwrap();
                while !voice.status_text().is_empty() {
                    render.notified().await;
                }
                fixture.controller.with_transcript(|_, notes, _| {
                    assert_eq!(
                        notes
                            .iter()
                            .filter(|note| note.text == "The voice engine stopped.")
                            .count(),
                        1
                    );
                });
                let server = serve_control(engine.clone(), &fixture.target)
                    .await
                    .unwrap();
                assert!(
                    voice.submit(fixture.dialogs.clone(), "stop").await,
                    "the lost engine remained cached"
                );
                engine.saw(3).await;
                voice.close().await;
                let mut clients = server.subscribe_clients();
                clients.wait_for(|count| *count == 0).await.unwrap();
                assert_eq!(
                    engine.commands.lock().unwrap().len(),
                    3,
                    "close dispatched another command"
                );
                assert_eq!(engine.closes.load(Ordering::SeqCst), 0);
                server.close().await.unwrap();
                fixture.close().await;
            })
            .await
            .expect("lost engine cleanup did not finish");
        })
        .await;
}
