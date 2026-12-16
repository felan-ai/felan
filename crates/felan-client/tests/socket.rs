#![cfg(unix)]

#[path = "../../felan-cli/tests/daemon_guard/mod.rs"]
mod daemon_guard;

use daemon_guard::DetachedDaemon;
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use felan_client::{
    AttachOptions, ControlOperation, DaemonTarget, LaunchCommand, ProcessExit, RequestOptions,
    ResolvedDaemonTarget, SessionClient, SessionClientOptions, launch_daemon,
};
use felan_protocol::{
    ClientKind, ControlResponseOutcome, HostMode, JsonLineDecoder, Operation, wire,
};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
    time::timeout,
};

fn fixture() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("c1-test-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(Path::new("/tmp").canonicalize().unwrap())
        .unwrap()
}

fn options(directory: &Path) -> SessionClientOptions {
    let mut target = DaemonTarget::isolated(directory, "c1-fixture");
    target.store_roots = Some(vec![directory.into()]);
    let mut options = SessionClientOptions::new(target, "c1-recording", ClientKind::Headless);
    options.request_timeout = Duration::from_secs(2);
    options.retries = 0;
    options.reconnect_attempts = Some(0);
    options
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn recorded_client_requests_match_byte_for_byte() {
    let fixture = fixture();
    let root = fixture.path();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("record.mjs");
    let output = Command::new("node")
        .arg(script)
        .arg(root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("TMPDIR", root)
        .env("FELAN_AGENT_DIR", root.join("r/agent"))
        .env("FELAN_DEPENDENCY_INSTALLS", "deny")
        .output();
    let output = match output {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("Skipping client recording replay. Node 22 is not installed.");
            return;
        }
        result => result.unwrap(),
    };
    if output.status.code() == Some(77) {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let recording = felan_json::parse(std::str::from_utf8(&output.stdout).unwrap().trim()).unwrap();
    let baseline = felan_json::parse(include_str!("../recordings/frames.json")).unwrap();
    assert_eq!(recording["operations"], baseline["operations"]);
    let directory = Path::new(recording["directory"].as_str().unwrap());
    let runtime = directory.join("runtime");
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    let endpoint = runtime.join("ipc.sock");
    let listener = UnixListener::bind(&endpoint).unwrap();
    fs::set_permissions(&endpoint, fs::Permissions::from_mode(0o600)).unwrap();
    let mut config = options(directory);
    config.expected = Some(serde_json::from_value(recording["identity"].clone()).unwrap());
    let client = SessionClient::new(config).unwrap();
    let operations = recording["operations"].as_array().unwrap().clone();
    let expected = recording["expected"].as_array().unwrap().clone();
    let replies = recording["replies"].as_array().unwrap().clone();
    let server = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 8192];
        let mut decoder = JsonLineDecoder::new();
        let mut seen = 0;
        while seen < expected.len() {
            let len = socket.read(&mut buffer).await.unwrap();
            assert_ne!(len, 0, "client closed before request {seen}");
            for mut actual in decoder.push(&buffer[..len]).unwrap() {
                let expected = &expected[seen];
                let id = actual["id"].clone();
                if expected["id"] == "<generated>" {
                    actual["id"] = json!("<generated>");
                }
                assert_eq!(
                    felan_json::to_string(&actual),
                    felan_json::to_string(expected),
                    "request {seen}"
                );
                for mut reply in replies[seen].as_array().unwrap().clone() {
                    if reply.get("re").is_some() {
                        reply["re"] = id.clone();
                    }
                    socket
                        .write_all(&wire::encode_frame(&reply).unwrap())
                        .await
                        .unwrap();
                }
                seen += 1;
            }
        }
        assert_eq!(
            socket.read(&mut buffer).await.unwrap(),
            0,
            "the client emitted an unexpected extra request"
        );
        seen
    };
    let script = async {
        client.connect().await.unwrap();
        for operation in operations.iter().skip(1) {
            let params = operation["params"].clone();
            let op = Operation::from_wire(operation["op"].as_str().unwrap()).unwrap();
            let session = operation["session"].as_str();
            let id = operation["id"].as_str();
            let options = RequestOptions {
                session: session.map(str::to_owned),
                id: id.map(str::to_owned),
            };
            let response = match op {
                Operation::Attach => {
                    client
                        .attach(session.unwrap(), AttachOptions::default())
                        .await
                }
                Operation::Detach => client.detach(session.unwrap()).await,
                _ => client.request(op, params.clone(), options.clone()).await,
            }
            .unwrap();
            assert_eq!(
                response["outcome"],
                "accepted",
                "{}",
                felan_json::to_string(&response)
            );
            if let Some(id) = id {
                let uppercase = RequestOptions {
                    id: Some(id.to_ascii_uppercase()),
                    ..options.clone()
                };
                assert_eq!(
                    client.request(op, params.clone(), uppercase).await.unwrap(),
                    response
                );
                let mut changed = params;
                changed["text"] = json!("different");
                assert_eq!(
                    client.request(op, changed, options).await.unwrap()["error"]["code"],
                    "request_conflict"
                );
            }
        }
        client.close().await;
    };
    let (seen, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(server, script)
    })
    .await
    .expect("recording exchange deadline");
    eprintln!("{seen} TypeScript request frames match.");
}

#[tokio::test]
async fn launches_rust_daemon_creates_session_and_stops() {
    let Some(executable) = std::env::var_os("FELAN_TEST_RUST_DAEMON").map(PathBuf::from) else {
        eprintln!(
            "Skipping detached Rust daemon check. Set FELAN_TEST_RUST_DAEMON to the release daemon executable."
        );
        return;
    };
    exercise_daemon(LaunchCommand::new(executable)).await;
}

#[tokio::test]
async fn launches_typescript_daemon_creates_session_and_stops() {
    let Some(node) = std::env::var_os("FELAN_TEST_TS_NODE").map(PathBuf::from) else {
        eprintln!(
            "Skipping detached TypeScript daemon check. Set FELAN_TEST_TS_NODE to the Node 22 executable."
        );
        return;
    };
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if !crate_dir
        .join("../../original/apps/felan/dist/daemon-host.js")
        .is_file()
    {
        eprintln!(
            "Skipping detached TypeScript daemon check. The built TypeScript daemon is absent."
        );
        return;
    }
    let mut command = LaunchCommand::new(node);
    command
        .args
        .push(crate_dir.join("tests/ts-daemon.mjs").into_os_string());
    exercise_daemon(command).await;
}

fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
async fn exercise_daemon(mut command: LaunchCommand) {
    let fixture = fixture();
    let root = fixture.path();
    let directory = root.join("r");
    let home = root.join("h");
    let tmp = root.join("t");
    let work = root.join("w");
    let agent = directory.join("agent");
    for dir in [&directory, &agent, &home, &tmp, &work] {
        fs::create_dir(dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(agent.join("models.json"), felan_json::to_string(&json!({"providers": {"fixture": {
        "baseUrl": "http://127.0.0.1:1/v1", "api": "openai-completions", "apiKey": "local-fixture",
        "models": [{"id": "script", "name": "Script", "reasoning": false, "input": ["text"], "contextWindow": 128000,
            "maxTokens": 4096, "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}}]
    }}}))).unwrap();
    fs::write(
        agent.join("settings.json"),
        felan_json::to_string(&json!({"defaultProvider": "fixture", "defaultModel": "script"})),
    )
    .unwrap();
    for name in ["models.json", "settings.json"] {
        fs::set_permissions(agent.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let host = root.join("host.json");
    fs::write(
        &host,
        repository_text("migration/session-cases/host.m1.json"),
    )
    .unwrap();
    fs::set_permissions(&host, fs::Permissions::from_mode(0o600)).unwrap();
    command.inherit_env = false;
    command.host_config_path = Some(host);
    command.env.extend([
        ("HOME".into(), home.into_os_string()),
        ("TMPDIR".into(), tmp.into_os_string()),
        (
            "FELAN_AGENT_DIR".into(),
            directory.join("agent").into_os_string(),
        ),
        ("FELAN_DAEMON_FIXTURE_HOST_IO".into(), "1".into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("PI_OFFLINE".into(), "1".into()),
        ("FELAN_SKIP_VERSION_CHECK".into(), "1".into()),
    ]);
    let mut config = options(&directory);
    let target = ResolvedDaemonTarget::resolve(config.target.clone()).unwrap();
    let _daemon = DetachedDaemon::new(&directory, &command.program, &command.args);
    let mut receipt = launch_daemon(&target, &command).await.unwrap();
    config.expected = Some(receipt.identity.clone());
    let client = SessionClient::new(config).unwrap();
    let result = timeout(Duration::from_secs(10), async {
        let hello = client.connect().await?;
        let created = client
            .request(
                Operation::SessionsCreate,
                json!({"cwd": work}),
                RequestOptions::default(),
            )
            .await?;
        let attached = match created["result"]["sessionId"].as_str() {
            Some(id) => Some(client.attach(id, AttachOptions::default()).await?),
            None => None,
        };
        Ok::<_, felan_client::Error>((hello, created, attached))
    })
    .await;
    let mut stop = client
        .control(ControlOperation::Stop(HostMode::Drain))
        .await;
    if !stop
        .as_ref()
        .is_ok_and(|r| r.outcome == ControlResponseOutcome::Accepted)
    {
        stop = client
            .control(ControlOperation::Stop(HostMode::Force))
            .await;
    }
    client.close().await;
    let exit = timeout(Duration::from_secs(20), receipt.wait_for_exit()).await;
    assert_eq!(stop.unwrap().outcome, ControlResponseOutcome::Accepted);
    assert_eq!(exit.unwrap().unwrap(), ProcessExit::Code(0));
    let (hello, created, attached) = result.unwrap().unwrap();
    assert_eq!(hello.identity, receipt.identity);
    assert_eq!(
        created["outcome"],
        "accepted",
        "{}",
        felan_json::to_string(&created)
    );
    let attached = attached.expect("session create returned its ID");
    assert_eq!(
        attached["outcome"],
        "accepted",
        "{}",
        felan_json::to_string(&attached)
    );
}

fn mock_client(
    directory: &Path,
    reconnect_attempts: u64,
) -> (
    SessionClient,
    tokio::sync::mpsc::UnboundedReceiver<tokio::io::DuplexStream>,
    serde_json::Value,
) {
    use std::sync::Arc;
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut config = options(directory);
    config.reconnect_attempts = Some(reconnect_attempts);
    config.retries = 2;
    config.reconnect_delay = Duration::ZERO;
    config.connector = Some(Arc::new(move |_| {
        let (client, remote) = tokio::io::duplex(262144);
        let result = sender.send(remote);
        Box::pin(async move {
            result.map_err(|_| felan_client::Error::new("unavailable", "Fixture closed"))?;
            Ok(Box::new(client) as Box<dyn felan_client::transport::Connection>)
        })
    }));
    let recording = felan_json::parse(include_str!("../recordings/frames.json")).unwrap();
    let client = SessionClient::new(config).unwrap();
    (client, receiver, recording)
}

async fn read_frame(socket: &mut tokio::io::DuplexStream) -> serde_json::Value {
    let mut bytes = Vec::new();
    loop {
        let byte = socket.read_u8().await.unwrap();
        if byte == b'\n' {
            return felan_json::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
        }
        bytes.push(byte);
    }
}

async fn write_reply(
    socket: &mut tokio::io::DuplexStream,
    request: &serde_json::Value,
    mut reply: serde_json::Value,
) {
    reply["re"] = request["id"].clone();
    socket
        .write_all(&wire::encode_frame(&reply).unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn reconnects_reattaches_and_retries_pending_mutation_with_original_id() {
    let fixture = fixture();
    let (client, mut incoming, recording) = mock_client(fixture.path(), 1);
    let mut hello = recording["replies"][0][0].clone();
    hello["result"]["identity"]["agentDir"] = json!(client.target().agent_dir());
    hello["result"]["identity"]["rootSet"] = json!([client.target().directory()]);
    let attach = recording["replies"][3][0].clone();
    let session = attach["result"]["snapshot"]["session"].as_str().unwrap();
    let server = async {
        let mut first = incoming.recv().await.unwrap();
        let request = read_frame(&mut first).await;
        assert_eq!(request["op"], "hello");
        write_reply(&mut first, &request, hello.clone()).await;
        let request = read_frame(&mut first).await;
        assert_eq!(request["op"], "attach");
        write_reply(&mut first, &request, attach.clone()).await;
        let mutation = read_frame(&mut first).await;
        assert_eq!(mutation["op"], "prompt");
        drop(first);
        let mut second = incoming.recv().await.unwrap();
        let request = read_frame(&mut second).await;
        assert_eq!(request["op"], "hello");
        write_reply(&mut second, &request, hello).await;
        let request = read_frame(&mut second).await;
        assert_eq!(request["op"], "attach");
        write_reply(&mut second, &request, attach.clone()).await;
        let request = read_frame(&mut second).await;
        assert_eq!(request, mutation);
        let reply = recording["replies"][4]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        write_reply(&mut second, &request, reply).await;
        assert_eq!(second.read(&mut [0]).await.unwrap(), 0);
    };
    let script = async {
        client.connect().await.unwrap();
        client
            .attach(session, AttachOptions::default())
            .await
            .unwrap();
        let initial = client.with_attachment(session, |a| a.unwrap().id.clone());
        let response = client
            .request(
                Operation::Prompt,
                json!({"text": "fixture"}),
                RequestOptions {
                    session: Some(session.into()),
                    id: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(response["outcome"], "accepted");
        assert_eq!(
            client
                .get_request(response["re"].as_str().unwrap())
                .unwrap()
                .attempts,
            2
        );
        assert_eq!(
            client.with_attachment(session, |a| a.unwrap().id.clone()),
            initial
        );
        client.close().await;
    };
    timeout(Duration::from_secs(8), async {
        tokio::join!(server, script);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn invalid_bound_update_recovers_without_reconnecting() {
    let fixture = fixture();
    let (client, mut incoming, recording) = mock_client(fixture.path(), 0);
    let mut hello = recording["replies"][0][0].clone();
    hello["result"]["identity"]["agentDir"] = json!(client.target().agent_dir());
    let attach = recording["replies"][3][0].clone();
    let session = attach["result"]["snapshot"]["session"].as_str().unwrap();
    let server = async {
        let mut socket = incoming.recv().await.unwrap();
        let request = read_frame(&mut socket).await;
        write_reply(&mut socket, &request, hello).await;
        let request = read_frame(&mut socket).await;
        write_reply(&mut socket, &request, attach.clone()).await;
        let rev = attach["result"]["snapshot"]["revision"].as_u64().unwrap() + 1;
        socket.write_all(&wire::encode_frame(&json!({"v": 1, "session": session, "rev": rev, "change": {"type": "run.updated"}})).unwrap()).await.unwrap();
        let request = read_frame(&mut socket).await;
        assert_eq!(request["op"], "attach");
        let mut repaired = attach.clone();
        repaired["result"]["snapshot"]["revision"] = json!(rev);
        repaired["result"]["snapshot"]["history"]["revision"] = json!(rev);
        write_reply(&mut socket, &request, repaired).await;
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
    };
    let script = async {
        use felan_client::{
            ConnectionStatus,
            reducer::{RecoveryCause, SessionStatus},
        };
        client.connect().await.unwrap();
        let mut changed = client.subscribe();
        client
            .attach(session, AttachOptions::default())
            .await
            .unwrap();
        loop {
            let ready = client.with_attachment(session, |a| {
                a.is_some_and(|a| {
                    a.state.status == SessionStatus::Live && a.state.recovery_attempts == 1
                })
            });
            if ready {
                break;
            }
            changed.changed().await.unwrap();
        }
        assert_eq!(client.status(), ConnectionStatus::Ready);
        assert_eq!(
            client.with_attachment(session, |a| a.unwrap().state.recovery_cause),
            Some(RecoveryCause::InvalidUpdate)
        );
        client.close().await;
    };
    timeout(Duration::from_secs(8), async {
        tokio::join!(server, script);
    })
    .await
    .unwrap();
}
