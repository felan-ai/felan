#![cfg(unix)]

use async_trait::async_trait;
use felan_protocol::JsonValue as Value;
use felan_voice_protocol::{
    Listener, Subscription, VoiceCallPhase, VoiceCommand, VoiceEngineHandle, VoiceError,
    VoiceKeyAction, VoiceMode, VoiceResult, VoiceStatus,
    control::{HELLO, command_frame, engine_hello, status_frame},
    limits::MAX_FRAME,
};
use felan_voice_runtime::{
    connect_control,
    control::{ControlServer, Launcher, RemoteVoiceEngine, ensure_engine},
    endpoint::{ControlTarget, VoiceEndpoint, voice_endpoint},
    ownership::ALREADY_RUNNING,
    serve_control,
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, File, Permissions},
    future::Future,
    io::Write,
    os::unix::fs::{FileTypeExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{Barrier, watch},
};

type Effects = Arc<Mutex<Vec<Value>>>;
type StatusListeners = Arc<Mutex<BTreeMap<usize, Listener<Arc<VoiceStatus>>>>>;

async fn bounded<T>(label: &str, future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), future)
        .await
        .unwrap_or_else(|_| panic!("Timed out waiting for {label}"))
}

fn recorded(name: &str) -> Value {
    let data = felan_json::parse(include_str!("cases.json")).unwrap();
    data["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["kind"] == "control" && case["name"] == name)
        .unwrap_or_else(|| panic!("Missing recorded control case {name}"))
        .clone()
}

fn initial() -> VoiceStatus {
    serde_json::from_value(json!({
        "phase": "off", "mode": "idle", "micMuted": true, "sessions": [], "captions": []
    }))
    .unwrap()
}

fn update() -> VoiceStatus {
    serde_json::from_value(recorded("all-commands-and-status")["input"]["status"].clone()).unwrap()
}

fn private_dir(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
}

struct Engine {
    status: Mutex<Arc<VoiceStatus>>,
    listeners: StatusListeners,
    sequence: AtomicUsize,
    commands: Mutex<Vec<VoiceCommand>>,
    command_count: watch::Sender<usize>,
    effects: Effects,
    closes: AtomicUsize,
}

impl Engine {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            status: Mutex::new(Arc::new(initial())),
            listeners: Arc::new(Mutex::new(BTreeMap::new())),
            sequence: AtomicUsize::new(0),
            commands: Mutex::new(Vec::new()),
            command_count: watch::channel(0).0,
            effects: Arc::new(Mutex::new(Vec::new())),
            closes: AtomicUsize::new(0),
        })
    }

    fn effect(&self, effect: Value) {
        self.effects.lock().unwrap().push(effect);
    }

    fn update(&self, status: VoiceStatus) {
        let status = Arc::new(status);
        *self.status.lock().unwrap() = status.clone();
        let listeners: Vec<_> = self.listeners.lock().unwrap().values().cloned().collect();
        for listener in listeners {
            listener(status.clone());
        }
    }

    async fn saw(&self, command: &VoiceCommand) {
        let mut count = self.command_count.subscribe();
        bounded(
            &format!("command {command:?}"),
            count.wait_for(|_| self.commands.lock().unwrap().contains(command)),
        )
        .await
        .unwrap();
    }

    fn assert_recorded(&self, case: &Value) {
        assert_eq!(
            json!({"effects": *self.effects.lock().unwrap()}),
            case["expected"],
            "{}",
            case["name"]
        );
    }
}

#[async_trait]
impl VoiceEngineHandle for Engine {
    fn status(&self) -> Arc<VoiceStatus> {
        self.status.lock().unwrap().clone()
    }

    fn on_status(&self, listener: Listener<Arc<VoiceStatus>>) -> Subscription {
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        self.listeners.lock().unwrap().insert(id, listener);
        let listeners = self.listeners.clone();
        Subscription::new(move || {
            listeners.lock().unwrap().remove(&id);
        })
    }

    fn dispatch(&self, command: VoiceCommand) {
        self.effect(json!(["dispatch", command]));
        let mut commands = self.commands.lock().unwrap();
        commands.push(command);
        self.command_count.send_replace(commands.len());
    }

    async fn close(&self) -> VoiceResult<()> {
        self.closes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    target: ControlTarget,
    endpoint: VoiceEndpoint,
    engine: Arc<Engine>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("vc-")
            .tempdir_in("/tmp")
            .unwrap();
        let target = ControlTarget::new(root.path(), "test-window");
        let endpoint = voice_endpoint(&target.agent_dir).unwrap();
        Self {
            _root: root,
            target,
            endpoint,
            engine: Engine::new(),
        }
    }

    async fn serve(&self) -> ControlServer {
        bounded(
            "control listener",
            serve_control(self.engine.clone(), &self.target),
        )
        .await
        .unwrap()
    }

    async fn connect(&self) -> Arc<RemoteVoiceEngine> {
        bounded("control handshake", connect_control(&self.target))
            .await
            .unwrap()
            .expect("Expected a listening voice engine")
    }

    async fn clients(&self, server: &ControlServer, expected: usize) {
        await_clients(server, expected).await;
        self.engine.effect(json!(["clients", expected]));
    }
}

async fn await_clients(server: &ControlServer, expected: usize) {
    let mut clients = server.subscribe_clients();
    bounded(
        &format!("{expected} control clients, currently {}", server.clients()),
        clients.wait_for(|count| *count == expected),
    )
    .await
    .unwrap();
    assert_eq!(server.clients(), expected);
}

fn observe(client: &RemoteVoiceEngine) -> (watch::Receiver<Arc<VoiceStatus>>, Subscription) {
    let (sender, receiver) = watch::channel(client.status());
    let subscription = client.on_status(Arc::new(move |status| {
        sender.send_replace(status);
    }));
    (receiver, subscription)
}

async fn await_status(statuses: &mut watch::Receiver<Arc<VoiceStatus>>, expected: &VoiceStatus) {
    bounded(
        "updated control status",
        statuses.wait_for(|status| **status == *expected),
    )
    .await
    .unwrap();
}

async fn raw_closed(raw: &mut UnixStream) {
    let result = bounded(
        "raw control connection to close",
        raw.read_to_end(&mut Vec::new()),
    )
    .await;
    if let Err(error) = result {
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
            ),
            "Unexpected raw control read error: {error}"
        );
    }
}

fn marker(label: impl Into<String>) -> VoiceCommand {
    VoiceCommand::Focus {
        session: Some(label.into()),
    }
}

#[tokio::test]
async fn replays_initial_status_updates_and_every_command() {
    let case = recorded("all-commands-and-status");
    let f = Fixture::new();
    f.engine.effect(json!([
        "absent",
        connect_control(&f.target).await.unwrap().is_none()
    ]));
    let server = f.serve().await;
    let client = f.connect().await;
    f.clients(&server, 1).await;
    f.engine.effect(json!(["initial", *client.status()]));
    let (mut statuses, _subscription) = observe(&client);
    let next: VoiceStatus = serde_json::from_value(case["input"]["status"].clone()).unwrap();
    f.engine.update(next.clone());
    await_status(&mut statuses, &next).await;
    assert_eq!(*client.status(), next);
    f.engine.effect(json!(["updated", *client.status()]));
    let commands: Vec<VoiceCommand> =
        serde_json::from_value(case["input"]["commands"].clone()).unwrap();
    for command in &commands {
        client.dispatch(command.clone());
    }
    f.engine.saw(commands.last().unwrap()).await;
    assert_eq!(*f.engine.commands.lock().unwrap(), commands);
    client.close().await.unwrap();
    f.clients(&server, 0).await;
    server.close().await.unwrap();
    assert!(f.engine.listeners.lock().unwrap().is_empty());
    assert_eq!(f.engine.closes.load(Ordering::Relaxed), 0);
    f.engine.assert_recorded(&case);
}

#[tokio::test]
async fn status_unsubscribe_and_client_close_do_not_stop_the_engine() {
    let f = Fixture::new();
    let server = f.serve().await;
    let first = f.connect().await;
    await_clients(&server, 1).await;
    let second = f.connect().await;
    await_clients(&server, 2).await;
    let (mut statuses, subscription) = observe(&second);
    f.engine.update(update());
    await_status(&mut statuses, &update()).await;
    drop(subscription);
    let (mut current, _subscription) = observe(&second);
    first.close().await.unwrap();
    await_clients(&server, 1).await;
    f.engine.update(initial());
    await_status(&mut current, &initial()).await;
    assert_eq!(**statuses.borrow(), update());
    assert_eq!(f.engine.closes.load(Ordering::Relaxed), 0);
    second.close().await.unwrap();
    await_clients(&server, 0).await;
    server.close().await.unwrap();
    assert!(f.engine.listeners.lock().unwrap().is_empty());
    assert_eq!(f.engine.closes.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn replays_aggregate_focus_and_key_release_on_disconnect() {
    let case = recorded("aggregate-focus-and-held-key-disconnect");
    let f = Fixture::new();
    let server = f.serve().await;
    let first = f.connect().await;
    f.clients(&server, 1).await;
    let second = f.connect().await;
    f.clients(&server, 2).await;
    for (index, report) in case["input"]["reports"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let report = report.as_array().unwrap();
        let client = if report[0] == "a" { &first } else { &second };
        for state in &report[1..] {
            client.dispatch(VoiceCommand::Window {
                focused: state.as_bool().unwrap(),
            });
        }
        let marker = marker(format!("barrier-{index}"));
        client.dispatch(marker.clone());
        f.engine.saw(&marker).await;
    }
    let down = VoiceCommand::Key {
        action: VoiceKeyAction::Down,
    };
    first.dispatch(down.clone());
    f.engine.saw(&down).await;
    first.close().await.unwrap();
    f.clients(&server, 1).await;
    second.close().await.unwrap();
    f.clients(&server, 0).await;
    server.close().await.unwrap();
    f.engine.assert_recorded(&case);
}

#[tokio::test]
async fn replays_disconnect_after_key_up_cancel_and_tap() {
    for name in [
        "key-disconnect-down-up",
        "key-disconnect-down-cancel",
        "key-disconnect-tap",
    ] {
        let case = recorded(name);
        let f = Fixture::new();
        let server = f.serve().await;
        let client = f.connect().await;
        f.clients(&server, 1).await;
        for action in case["input"]["actions"].as_array().unwrap() {
            let command: VoiceCommand =
                serde_json::from_value(json!({"type":"key","action":action})).unwrap();
            client.dispatch(command.clone());
            f.engine.saw(&command).await;
        }
        client.close().await.unwrap();
        f.clients(&server, 0).await;
        server.close().await.unwrap();
        f.engine.assert_recorded(&case);
    }
}

#[tokio::test]
async fn malformed_frame_releases_only_that_clients_held_key_once() {
    let f = Fixture::new();
    let server = f.serve().await;
    let other = f.connect().await;
    await_clients(&server, 1).await;
    let mut raw = UnixStream::connect(&f.endpoint.path).await.unwrap();
    raw.write_all(HELLO).await.unwrap();
    await_clients(&server, 2).await;
    let down = VoiceCommand::Key {
        action: VoiceKeyAction::Down,
    };
    raw.write_all(&command_frame(&down).unwrap()).await.unwrap();
    f.engine.saw(&down).await;
    other.close().await.unwrap();
    await_clients(&server, 1).await;
    assert_eq!(*f.engine.commands.lock().unwrap(), vec![down.clone()]);
    raw.write_all(b"{\n").await.unwrap();
    raw_closed(&mut raw).await;
    await_clients(&server, 0).await;
    server.close().await.unwrap();
    assert_eq!(
        *f.engine.commands.lock().unwrap(),
        vec![
            down,
            VoiceCommand::Key {
                action: VoiceKeyAction::Up
            }
        ]
    );
}

#[tokio::test]
async fn coalesced_valid_commands_are_dispatched_before_a_malformed_frame_disconnects() {
    let f = Fixture::new();
    let server = f.serve().await;
    let survivor = f.connect().await;
    await_clients(&server, 1).await;
    let mut raw = UnixStream::connect(&f.endpoint.path).await.unwrap();
    let commands = vec![
        marker("coalesced"),
        VoiceCommand::Key {
            action: VoiceKeyAction::Down,
        },
    ];
    let mut bytes = HELLO.to_vec();
    for command in &commands {
        bytes.extend(command_frame(command).unwrap());
    }
    bytes.extend_from_slice(b"{\n");
    raw.write_all(&bytes).await.unwrap();
    raw_closed(&mut raw).await;
    await_clients(&server, 1).await;
    let mut expected = commands;
    expected.push(VoiceCommand::Key {
        action: VoiceKeyAction::Up,
    });
    assert_eq!(*f.engine.commands.lock().unwrap(), expected);
    let (mut statuses, _subscription) = observe(&survivor);
    f.engine.update(update());
    await_status(&mut statuses, &update()).await;
    survivor.close().await.unwrap();
    server.close().await.unwrap();
}

#[tokio::test]
async fn replays_invalid_clients_without_disconnecting_a_valid_client() {
    for name in [
        "missing-hello",
        "wrong-protocol",
        "invalid-json",
        "invalid-utf8",
        "unknown-command",
        "extra-command-field",
        "invalid-key-action",
        "missing-window-focus",
        "invalid-window-focus",
        "extra-window-field",
        "oversized-unterminated",
    ] {
        let case = recorded(name);
        let f = Fixture::new();
        let server = f.serve().await;
        let survivor = f.connect().await;
        f.clients(&server, 1).await;
        let (mut statuses, _subscription) = observe(&survivor);
        let mut raw = UnixStream::connect(&f.endpoint.path).await.unwrap();
        let hello = case["input"]["hello"].as_bool().unwrap();
        if hello {
            raw.write_all(HELLO).await.unwrap();
            f.clients(&server, 2).await;
        }
        let input = &case["input"];
        let frame = if let Some(text) = input["frame"].as_str() {
            text.as_bytes().to_vec()
        } else if let Some(bytes) = input["frame"].as_array() {
            bytes
                .iter()
                .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
                .collect()
        } else {
            assert_eq!(name, "oversized-unterminated");
            vec![b'x'; MAX_FRAME]
        };
        let write = bounded("invalid client frame write", raw.write_all(&frame)).await;
        if let Err(error) = write {
            assert!(
                matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                ),
                "{name}: {error}"
            );
        }
        raw_closed(&mut raw).await;
        if hello {
            f.clients(&server, 1).await;
        } else {
            await_clients(&server, 1).await;
        }
        f.engine.effect(json!(["raw.destroyed", true]));
        assert!(f.engine.commands.lock().unwrap().is_empty(), "{name}");
        f.engine.update(update());
        await_status(&mut statuses, &update()).await;
        f.engine
            .effect(json!(["survivor.status", *survivor.status()]));
        survivor.close().await.unwrap();
        f.clients(&server, 0).await;
        server.close().await.unwrap();
        f.engine.assert_recorded(&case);
    }
}

#[tokio::test]
async fn replays_a_fragmented_utf8_command_at_the_exact_byte_limit() {
    use sha2::{Digest, Sha256};

    let case = recorded("fragmented-utf8-frame-at-byte-limit");
    let f = Fixture::new();
    let server = f.serve().await;
    let mut raw = UnixStream::connect(&f.endpoint.path).await.unwrap();
    raw.write_all(HELLO).await.unwrap();
    f.clients(&server, 1).await;
    let leading = case["input"]["leading"].as_str().unwrap();
    let empty = command_frame(&marker(leading)).unwrap();
    let session = format!("{leading}{}", "x".repeat(MAX_FRAME - empty.len()));
    let command = marker(session.clone());
    let frame = command_frame(&command).unwrap();
    assert_eq!(frame.len(), MAX_FRAME);
    let split = frame.iter().position(|byte| *byte == 0xc3).unwrap() + 1;
    raw.write_all(&frame[..split]).await.unwrap();
    raw.write_all(&frame[split..split + 1]).await.unwrap();
    raw.write_all(&frame[split + 1..]).await.unwrap();
    f.engine.saw(&command).await;
    assert_eq!(*f.engine.commands.lock().unwrap(), vec![command]);
    *f.engine.effects.lock().unwrap().last_mut().unwrap() = json!([
        "dispatch", {
            "type": "focus", "sessionBytes": session.len(),
            "sessionUtf16": session.encode_utf16().count(),
            "sessionSha256": Sha256::digest(session.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect::<String>()
        }
    ]);
    f.engine.effect(json!(["frame.bytes", frame.len()]));
    drop(raw);
    f.clients(&server, 0).await;
    server.close().await.unwrap();
    f.engine.assert_recorded(&case);
}

#[tokio::test]
async fn replays_engine_loss_and_self_close_without_false_loss() {
    let case = recorded("lost-engine-final-status");
    let f = Fixture::new();
    let server = f.serve().await;
    let kept = f.connect().await;
    f.clients(&server, 1).await;
    let own = f.connect().await;
    f.clients(&server, 2).await;
    let (mut kept_statuses, update_subscription) = observe(&kept);
    let (mut own_statuses, _own_subscription) = observe(&own);
    f.engine.update(update());
    await_status(&mut kept_statuses, &update()).await;
    await_status(&mut own_statuses, &update()).await;
    drop(update_subscription);
    let statuses = Arc::new(Mutex::new(Vec::new()));
    let observed = statuses.clone();
    let _subscription = kept.on_status(Arc::new(move |status| {
        observed.lock().unwrap().push((*status).clone());
    }));
    own.close().await.unwrap();
    f.clients(&server, 1).await;
    server.close().await.unwrap();
    bounded("unexpected engine loss", kept.lost.cancelled()).await;
    f.engine
        .effect(json!(["lost.statuses", *statuses.lock().unwrap()]));
    f.engine.effect(json!(["lost.current", *kept.status()]));
    f.engine
        .effect(json!(["self-close-lost", own.lost.is_cancelled()]));
    assert_eq!(*own.status(), update());
    kept.close().await.unwrap();
    f.engine.assert_recorded(&case);
}

#[tokio::test]
async fn replays_concurrent_owners_preserves_the_winner_and_allows_restart() {
    let case = recorded("concurrent-owners-and-restart");
    let f = Fixture::new();
    let barrier = Arc::new(Barrier::new(2));
    let attempt = || {
        let barrier = barrier.clone();
        let target = f.target.clone();
        let engine = f.engine.clone();
        async move {
            barrier.wait().await;
            serve_control(engine, &target).await
        }
    };
    let (first, second) = bounded("competing listener claims", async {
        tokio::join!(attempt(), attempt())
    })
    .await;
    let mut owners = Vec::new();
    let mut errors = Vec::new();
    for result in [first, second] {
        match result {
            Ok(server) => owners.push(server),
            Err(error) => errors.push(error.0),
        }
    }
    f.engine
        .effect(json!(["race", {"owners": owners.len(), "errors": errors}]));
    assert_eq!(owners.len(), 1);
    let owner = owners.pop().unwrap();
    let client = f.connect().await;
    f.clients(&owner, 1).await;
    f.engine.effect(json!(["winner.status", *client.status()]));
    let error = serve_control(f.engine.clone(), &f.target)
        .await
        .err()
        .expect("A second owner must fail");
    f.engine.effect(json!(["later-owner", {"error": error.0}]));
    assert_eq!(*client.status(), initial());
    client.close().await.unwrap();
    f.clients(&owner, 0).await;
    owner.close().await.unwrap();
    assert!(!f.endpoint.path.exists());
    assert!(!f.endpoint.directory.join("control.lock").exists());
    let restarted = f.serve().await;
    let client = f.connect().await;
    f.clients(&restarted, 1).await;
    f.engine
        .effect(json!(["restarted.status", *client.status()]));
    client.close().await.unwrap();
    f.clients(&restarted, 0).await;
    restarted.close().await.unwrap();
    f.engine.assert_recorded(&case);
}

#[tokio::test]
async fn replays_ordinary_socket_path_file_preservation() {
    let case = recorded("ordinary-file-is-preserved");
    let f = Fixture::new();
    private_dir(&f.endpoint.directory);
    fs::write(&f.endpoint.path, case["input"]["content"].as_str().unwrap()).unwrap();
    let serve = serve_control(f.engine.clone(), &f.target)
        .await
        .err()
        .expect("A regular file must not be replaced");
    let connect = connect_control(&f.target)
        .await
        .err()
        .expect("A regular file must not be connected");
    for (operation, error) in [("serve", serve), ("connect", connect)] {
        f.engine.effect(json!([operation, {"error": error.0.replace(f.target.agent_dir.to_str().unwrap(), "$AGENT")} ]));
    }
    f.engine.effect(json!([
        "content",
        fs::read_to_string(&f.endpoint.path).unwrap()
    ]));
    f.engine.assert_recorded(&case);
}

#[tokio::test]
async fn replays_rejection_of_wrong_server_hello() {
    replay_invalid_server("wrong-server-hello").await;
}

#[tokio::test]
async fn replays_rejection_of_malformed_initial_status() {
    replay_invalid_server("malformed-status").await;
}

async fn replay_invalid_server(name: &str) {
    let case = recorded(name);
    let f = Fixture::new();
    private_dir(&f.endpoint.directory);
    let listener = UnixListener::bind(&f.endpoint.path).unwrap();
    let mut frames = felan_protocol::to_string(&case["input"]["hello"]).into_bytes();
    frames.push(b'\n');
    frames.extend_from_slice(felan_protocol::to_string(&case["input"]["status"]).as_bytes());
    frames.push(b'\n');
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut hello = Vec::new();
        BufReader::new(&mut socket)
            .read_until(b'\n', &mut hello)
            .await
            .unwrap();
        assert_eq!(hello, HELLO);
        socket.write_all(&frames).await.unwrap();
        raw_closed(&mut socket).await;
    });
    let result = bounded("invalid server handshake", connect_control(&f.target)).await;
    let error = result.err().expect("The invalid handshake must fail");
    bounded("fake server connection cleanup", peer)
        .await
        .unwrap();
    f.engine.effect(json!(["connect", {"error": error.0}]));
    f.engine.assert_recorded(&case);
}

#[tokio::test]
async fn recovers_a_stale_socket_and_dead_claim_without_spawning_a_process() {
    let f = Fixture::new();
    private_dir(&f.endpoint.directory);
    let listener = UnixListener::bind(&f.endpoint.path).unwrap();
    drop(listener);
    assert!(
        fs::symlink_metadata(&f.endpoint.path)
            .unwrap()
            .file_type()
            .is_socket()
    );
    let dead_pid = i32::MAX;
    assert_eq!(
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(dead_pid), None),
        Err(nix::errno::Errno::ESRCH)
    );
    let lock = f.endpoint.directory.join("control.lock");
    private_dir(&lock);
    fs::write(lock.join(format!("{dead_pid}-.launch-stale")), "").unwrap();
    assert!(connect_control(&f.target).await.unwrap().is_none());
    let server = f.serve().await;
    let client = f.connect().await;
    await_clients(&server, 1).await;
    assert_eq!(*client.status(), initial());
    client.close().await.unwrap();
    server.close().await.unwrap();
    assert!(!f.endpoint.path.exists());
    assert!(!lock.exists());
}

#[tokio::test]
async fn a_live_listener_without_a_claim_is_never_unlinked() {
    use std::os::unix::fs::MetadataExt;

    let f = Fixture::new();
    private_dir(&f.endpoint.directory);
    let listener = UnixListener::bind(&f.endpoint.path).unwrap();
    let before = fs::symlink_metadata(&f.endpoint.path).unwrap();
    let error = serve_control(f.engine.clone(), &f.target)
        .await
        .err()
        .expect("The live listener must be preserved");
    assert_eq!(error.0, ALREADY_RUNNING);
    let after = fs::symlink_metadata(&f.endpoint.path).unwrap();
    assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
    assert!(!f.endpoint.directory.join("control.lock").exists());
    let mut accepted = bounded("preserved live listener", listener.accept())
        .await
        .unwrap()
        .0;
    raw_closed(&mut accepted).await;
}

#[tokio::test]
async fn rejects_nonprivate_and_symlinked_control_directories() {
    for mode in [0o755, 0o770] {
        let f = Fixture::new();
        private_dir(&f.endpoint.directory);
        fs::set_permissions(&f.endpoint.directory, Permissions::from_mode(mode)).unwrap();
        assert!(serve_control(f.engine.clone(), &f.target).await.is_err());
        assert!(connect_control(&f.target).await.is_err());
        assert!(!f.endpoint.path.exists());
        assert_eq!(
            fs::metadata(&f.endpoint.directory)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            mode
        );
    }
    let f = Fixture::new();
    let destination = f.target.agent_dir.join("preserved");
    private_dir(&destination);
    fs::write(destination.join("keep"), "keep").unwrap();
    symlink(&destination, &f.endpoint.directory).unwrap();
    assert!(serve_control(f.engine.clone(), &f.target).await.is_err());
    assert!(connect_control(&f.target).await.is_err());
    assert!(
        fs::symlink_metadata(&f.endpoint.directory)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(destination.join("keep")).unwrap(),
        "keep"
    );
}

#[tokio::test]
async fn rejects_socket_symlinks_without_touching_the_destination() {
    let f = Fixture::new();
    private_dir(&f.endpoint.directory);
    let destination = f.target.agent_dir.join("destination.sock");
    let listener = UnixListener::bind(&destination).unwrap();
    symlink(&destination, &f.endpoint.path).unwrap();
    assert!(serve_control(f.engine.clone(), &f.target).await.is_err());
    assert!(connect_control(&f.target).await.is_err());
    assert!(
        fs::symlink_metadata(&f.endpoint.path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        fs::symlink_metadata(&destination)
            .unwrap()
            .file_type()
            .is_socket()
    );
    drop(listener);
}

#[tokio::test]
async fn rejects_unsafe_or_live_claims_without_removing_them() {
    for kind in [
        "live",
        "invalid-token",
        "extra-token",
        "nonprivate",
        "symlink",
    ] {
        let f = Fixture::new();
        private_dir(&f.endpoint.directory);
        let lock = f.endpoint.directory.join("control.lock");
        let destination = f.target.agent_dir.join("claim-destination");
        let token = format!("{}-.launch-live", std::process::id());
        if kind == "symlink" {
            private_dir(&destination);
            fs::write(destination.join(&token), "keep").unwrap();
            symlink(&destination, &lock).unwrap();
        } else {
            private_dir(&lock);
            let name = if kind == "invalid-token" {
                "not-a-token"
            } else {
                &token
            };
            fs::write(lock.join(name), "keep").unwrap();
            if kind == "extra-token" {
                fs::write(lock.join("another-token"), "keep").unwrap();
            }
            if kind == "nonprivate" {
                fs::set_permissions(&lock, Permissions::from_mode(0o755)).unwrap();
            }
        }
        assert!(
            serve_control(f.engine.clone(), &f.target).await.is_err(),
            "{kind}"
        );
        assert!(fs::symlink_metadata(&lock).is_ok(), "{kind}");
        let preserved = if kind == "invalid-token" {
            "not-a-token"
        } else {
            &token
        };
        assert_eq!(
            fs::read_to_string(lock.join(preserved)).unwrap(),
            "keep",
            "{kind}"
        );
        assert!(!f.endpoint.path.exists(), "{kind}");
    }
}

#[tokio::test]
async fn private_directory_and_claim_permissions_do_not_depend_on_umask() {
    let f = Fixture::new();
    let server = f.serve().await;
    let directory = fs::symlink_metadata(&f.endpoint.directory).unwrap();
    assert_eq!(directory.permissions().mode() & 0o777, 0o700);
    let lock = f.endpoint.directory.join("control.lock");
    assert_eq!(
        fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let tokens: Vec<_> = fs::read_dir(&lock)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(
        tokens[0].metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    server.close().await.unwrap();
    assert!(!lock.exists());
}

#[test]
fn simultaneous_claims_on_separate_threads_have_exactly_one_owner() {
    let f = Fixture::new();
    private_dir(&f.endpoint.directory);
    let barrier = std::sync::Barrier::new(2);
    let (first, second) = std::thread::scope(|scope| {
        let attempt = || {
            barrier.wait();
            felan_voice_runtime::ownership::claim_unix_listener(&f.endpoint.directory)
        };
        let first = scope.spawn(attempt);
        let second = scope.spawn(attempt);
        (first.join().unwrap(), second.join().unwrap())
    });
    let (owner, error) = match (first, second) {
        (Ok(owner), Err(error)) | (Err(error), Ok(owner)) => (owner, error),
        _ => panic!("Simultaneous claims must produce one owner and one error"),
    };
    assert_eq!(error.0, ALREADY_RUNNING);
    drop(owner);
    assert!(!f.endpoint.directory.join("control.lock").exists());
    assert_eq!(fs::read_dir(&f.endpoint.directory).unwrap().count(), 0);
}

#[tokio::test]
async fn long_agent_paths_use_a_private_hashed_temporary_endpoint() {
    use sha2::{Digest, Sha256};

    struct FallbackDirectory(PathBuf);
    impl Drop for FallbackDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir(&self.0);
        }
    }

    let f = Fixture::new();
    let target = ControlTarget::new(f.target.agent_dir.join("long-".repeat(30)), &f.target.build);
    let endpoint = voice_endpoint(&target.agent_dir).unwrap();
    let hash = Sha256::digest(target.agent_dir.to_str().unwrap().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert_eq!(
        endpoint.directory,
        std::env::temp_dir().join(format!("fv-{}", &hash[..16]))
    );
    assert_eq!(endpoint.path, endpoint.directory.join("c.sock"));
    assert!(
        matches!(fs::symlink_metadata(&endpoint.directory), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    );
    let _fallback = FallbackDirectory(endpoint.directory.clone());
    let server = serve_control(f.engine.clone(), &target).await.unwrap();
    assert_eq!(
        fs::metadata(&endpoint.directory)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let client = bounded("long-path endpoint handshake", connect_control(&target))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(*client.status(), initial());
    client.close().await.unwrap();
    server.close().await.unwrap();
    assert!(!endpoint.path.exists());
}

#[tokio::test]
async fn an_active_older_build_stays_connected_and_suppresses_unsupported_commands() {
    let f = Fixture::new();
    let mut older_target = f.target.clone();
    older_target.build = "older".into();
    let mut active = initial();
    active.phase = VoiceCallPhase::Listening;
    active.mode = VoiceMode::Call;
    active.mic_muted = false;
    f.engine.update(active.clone());
    let server = serve_control(f.engine.clone(), &older_target)
        .await
        .unwrap();
    let client = f.connect().await;
    await_clients(&server, 1).await;
    assert_eq!(client.build.as_deref(), Some("older"));
    assert_eq!(*client.status(), active);
    client.dispatch(VoiceCommand::Window { focused: true });
    client.dispatch(VoiceCommand::Key {
        action: VoiceKeyAction::Cancel,
    });
    let marker = marker("older-session");
    client.dispatch(marker.clone());
    f.engine.saw(&marker).await;
    assert_eq!(*f.engine.commands.lock().unwrap(), vec![marker]);
    client.close().await.unwrap();
    server.close().await.unwrap();
}

#[tokio::test]
async fn an_idle_older_build_receives_shutdown_before_replacement() {
    let f = Fixture::new();
    let mut older_target = f.target.clone();
    older_target.build = "older".into();
    let server = serve_control(f.engine.clone(), &older_target)
        .await
        .unwrap();
    let close_old = async {
        f.engine.saw(&VoiceCommand::Shutdown).await;
        server.close().await.unwrap();
    };
    let (connected, ()) = bounded("idle build replacement", async {
        tokio::join!(connect_control(&f.target), close_old)
    })
    .await;
    assert!(connected.unwrap().is_none());
    assert_eq!(
        *f.engine.commands.lock().unwrap(),
        vec![VoiceCommand::Shutdown]
    );
    let restarted = f.serve().await;
    let client = f.connect().await;
    assert_eq!(client.build.as_deref(), Some(f.target.build.as_str()));
    client.close().await.unwrap();
    restarted.close().await.unwrap();
}

struct FakeLauncher {
    target: ControlTarget,
    engine: Arc<Engine>,
    calls: Mutex<Vec<PathBuf>>,
    server: tokio::sync::Mutex<Option<ControlServer>>,
    fail: bool,
}

impl FakeLauncher {
    fn new(f: &Fixture) -> Self {
        Self {
            target: f.target.clone(),
            engine: f.engine.clone(),
            calls: Mutex::new(Vec::new()),
            server: tokio::sync::Mutex::new(None),
            fail: false,
        }
    }
}

#[async_trait]
impl Launcher for FakeLauncher {
    async fn launch(&self, agent_dir: &Path, mut log: File) -> VoiceResult<()> {
        self.calls.lock().unwrap().push(agent_dir.to_owned());
        writeln!(log, "fake launcher").unwrap();
        if self.fail {
            return Err(VoiceError("fake launch failed".into()));
        }
        let server = serve_control(self.engine.clone(), &self.target).await?;
        *self.server.lock().await = Some(server);
        Ok(())
    }
}

#[tokio::test]
async fn ensure_uses_an_in_process_launcher_appends_logs_and_reuses_the_listener() {
    let f = Fixture::new();
    private_dir(&f.target.agent_dir.join("logs"));
    let log_path = f.target.agent_dir.join("logs/voice.log");
    fs::write(&log_path, "old log\n").unwrap();
    let launcher = FakeLauncher::new(&f);
    let first = bounded(
        "fake launcher readiness",
        ensure_engine(&f.target, &launcher),
    )
    .await
    .unwrap();
    let second = bounded("existing owner reuse", ensure_engine(&f.target, &launcher))
        .await
        .unwrap();
    assert_eq!(
        *launcher.calls.lock().unwrap(),
        vec![f.target.agent_dir.clone()]
    );
    assert_eq!(*first.status(), initial());
    assert_eq!(*second.status(), initial());
    assert_eq!(
        fs::read_to_string(log_path).unwrap(),
        "old log\nfake launcher\n"
    );
    let server = launcher.server.lock().await.take().unwrap();
    await_clients(&server, 2).await;
    first.close().await.unwrap();
    second.close().await.unwrap();
    await_clients(&server, 0).await;
    server.close().await.unwrap();
}

#[tokio::test]
async fn ensure_reports_the_isolated_log_path_when_the_fake_launcher_fails() {
    let f = Fixture::new();
    let mut launcher = FakeLauncher::new(&f);
    launcher.fail = true;
    let error = bounded("fake launcher failure", ensure_engine(&f.target, &launcher))
        .await
        .err()
        .expect("The fake launch must fail");
    assert_eq!(
        error.0,
        format!(
            "Could not start or connect to the voice engine. See {}.",
            f.target.agent_dir.join("logs/voice.log").display()
        )
    );
    assert_eq!(launcher.calls.lock().unwrap().len(), 1);
    assert!(launcher.server.lock().await.is_none());
    assert!(!f.endpoint.path.exists());
}

#[tokio::test]
async fn ensure_never_launches_through_symlinked_or_multiply_linked_logs() {
    for kind in ["file-symlink", "directory-symlink", "hardlink"] {
        let f = Fixture::new();
        let logs = f.target.agent_dir.join("logs");
        let destination = f.target.agent_dir.join("keep");
        if kind == "directory-symlink" {
            private_dir(&destination);
            fs::write(destination.join("voice.log"), "keep").unwrap();
            symlink(&destination, &logs).unwrap();
        } else {
            private_dir(&logs);
            fs::write(&destination, "keep").unwrap();
            if kind == "hardlink" {
                fs::hard_link(&destination, logs.join("voice.log")).unwrap();
            } else {
                symlink(&destination, logs.join("voice.log")).unwrap();
            }
        }
        let launcher = FakeLauncher::new(&f);
        let error = bounded("unsafe log rejection", ensure_engine(&f.target, &launcher))
            .await
            .err()
            .expect("Unsafe logs must fail");
        assert!(
            error.0.contains(logs.join("voice.log").to_str().unwrap()),
            "{kind}: {error}"
        );
        assert!(launcher.calls.lock().unwrap().is_empty(), "{kind}");
        let preserved = if kind == "directory-symlink" {
            destination.join("voice.log")
        } else {
            destination
        };
        assert_eq!(fs::read_to_string(preserved).unwrap(), "keep", "{kind}");
    }
}

#[tokio::test]
async fn malformed_later_status_marks_only_the_remote_handle_lost() {
    let f = Fixture::new();
    private_dir(&f.endpoint.directory);
    let listener = UnixListener::bind(&f.endpoint.path).unwrap();
    let release = Arc::new(Barrier::new(2));
    let ready = release.clone();
    let hello = engine_hello(&f.target.build).unwrap();
    let status = status_frame(&update()).unwrap();
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.write_all(&hello).await.unwrap();
        socket.write_all(&status).await.unwrap();
        ready.wait().await;
        socket
            .write_all(b"{\"type\":\"status\",\"status\":{\"phase\":\"listening\"}}\n")
            .await
            .unwrap();
        raw_closed(&mut socket).await;
    });
    let client = f.connect().await;
    assert_eq!(*client.status(), update());
    release.wait().await;
    bounded("malformed status connection loss", client.lost.cancelled()).await;
    let mut stopped = update();
    stopped.phase = VoiceCallPhase::Off;
    stopped.mode = VoiceMode::Idle;
    stopped.mic_muted = true;
    stopped.error = Some("The voice engine stopped.".into());
    assert_eq!(*client.status(), stopped);
    client.close().await.unwrap();
    bounded("malformed status fake server cleanup", peer)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_events_preserve_every_transition_and_unsubscribe() {
    let f = Fixture::new();
    let server = f.serve().await;
    let counts = Arc::new(Mutex::new(Vec::new()));
    let observed = counts.clone();
    let (events, mut delivered) = watch::channel(0);
    let subscription = server.on_clients(Arc::new(move |count| {
        let mut values = observed.lock().unwrap();
        values.push(count);
        events.send_replace(values.len());
    }));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..16 {
        let target = f.target.clone();
        tasks.spawn(async move {
            let client = bounded("parallel control handshake", connect_control(&target))
                .await
                .unwrap()
                .unwrap();
            client.close().await.unwrap();
        });
    }
    while let Some(result) = tasks.join_next().await {
        result.unwrap();
    }
    bounded(
        "all 32 client events",
        delivered.wait_for(|count| *count == 32),
    )
    .await
    .unwrap();
    {
        let values = counts.lock().unwrap();
        assert_eq!(
            values.len(),
            32,
            "Every ready and disconnect event must be delivered: {values:?}"
        );
        let mut previous: usize = 0;
        for &count in values.iter() {
            assert_eq!(
                count.abs_diff(previous),
                1,
                "Out-of-order client counts: {values:?}"
            );
            previous = count;
        }
        assert_eq!(previous, 0);
    }
    drop(subscription);
    let client = f.connect().await;
    client.close().await.unwrap();
    server.close().await.unwrap();
    assert_eq!(counts.lock().unwrap().len(), 32);
}
