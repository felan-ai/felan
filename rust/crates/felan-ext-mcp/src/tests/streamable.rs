use super::*;
use std::collections::HashSet;
use tokio::{sync::mpsc, task::JoinSet};

const PATH: &str = "/mcp?fixture=1";
const HEADERS: &[&str] = &[
    "accept",
    "authorization",
    "content-type",
    "mcp-protocol-version",
    "mcp-session-id",
    "last-event-id",
];

fn event(message: Value, id: Option<&str>) -> String {
    let prefix = id.map_or_else(String::new, |id| format!("id: {id}\n"));
    format!("{prefix}data: {}\n\n", felan_json::to_string(&message))
}

fn notification(method: &str, params: Option<Value>) -> Value {
    let mut value = json!({"jsonrpc": "2.0", "method": method});
    if let Some(params) = params {
        value["params"] = params;
    }
    value
}

fn result() -> Value {
    json!({"content": [{"type": "text", "text": "fixture result"}]})
}

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

enum Frame {
    Data(String),
    End(String),
    Disconnect,
}

#[derive(Default)]
struct Captured {
    posts: Vec<Value>,
    gets: Vec<Value>,
    streams: HashMap<usize, mpsc::UnboundedSender<Frame>>,
    priming: Option<mpsc::UnboundedSender<Frame>>,
    closed: HashSet<usize>,
    initialized: usize,
    tool_changed: bool,
    interrupted_id: Value,
}

#[derive(Default)]
struct WireTrace {
    data: Mutex<Captured>,
    changed: Notify,
    tool_called: Notify,
}

impl WireTrace {
    async fn wait(&self, stage: &str, condition: impl Fn(&Captured) -> bool) {
        timeout(Duration::from_secs(5), async {
            while !condition(&self.data.lock().unwrap()) {
                self.changed.notified().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Streamable HTTP fixture did not reach {stage}"));
    }

    fn send(&self, get: usize, frame: Frame) {
        self.data.lock().unwrap().streams[&get].send(frame).unwrap();
    }
}

struct Peer {
    url: String,
    trace: Arc<WireTrace>,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Peer {
    async fn start(case: &'static str) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}{PATH}", server.local_addr().unwrap());
        let trace = Arc::new(WireTrace::default());
        let stop = CancellationToken::new();
        let task = tokio::spawn({
            let trace = trace.clone();
            let stop = stop.clone();
            async move {
                let mut connections = JoinSet::new();
                loop {
                    tokio::select! {
                        _ = stop.cancelled() => break,
                        accepted = server.accept() => {
                            let (stream, _) = accepted.unwrap();
                            let trace = trace.clone();
                            connections.spawn(async move { serve(case, stream, &trace).await });
                        }
                        Some(done) = connections.join_next() => done.unwrap().unwrap(),
                    }
                }
                connections.shutdown().await;
            }
        });
        Self {
            url,
            trace,
            stop,
            task,
        }
    }
}

async fn serve(case: &str, stream: TcpStream, trace: &WireTrace) -> std::io::Result<()> {
    let mut io = BufReader::new(stream);
    let mut line = String::new();
    if io.read_line(&mut line).await? == 0 {
        return Ok(());
    }
    let mut start = line.split_whitespace();
    let method = start.next().unwrap().to_owned();
    let path = start.next().unwrap().to_owned();
    let mut headers = HashMap::new();
    loop {
        line.clear();
        let n = io.read_line(&mut line).await?;
        if line == "\r\n" || n == 0 {
            break;
        }
        let (key, value) = line.trim_end().split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim_start().to_owned());
    }
    let len = headers
        .get("content-length")
        .map_or(0, |v| v.parse().unwrap());
    let mut body = vec![0; len];
    io.read_exact(&mut body).await?;
    let body = if body.is_empty() {
        Value::Null
    } else {
        let raw = std::str::from_utf8(&body).unwrap();
        let body = felan_json::parse(raw).unwrap();
        assert_eq!(raw, felan_json::to_string(&body));
        body
    };
    let headers: serde_json::Map<String, Value> = HEADERS
        .iter()
        .filter_map(|&key| Some((key.to_owned(), json!(headers.get(key)?))))
        .collect();
    let request = json!({"method": method, "path": path, "headers": headers, "body": body});
    if method == "GET" {
        return serve_get(case, &mut io, trace, request).await;
    }
    assert_eq!(method, "POST");
    trace.data.lock().unwrap().posts.push(request);
    trace.changed.notify_one();
    let mut response_headers = String::new();
    let mut response_body = String::new();
    let status = match body["method"].as_str() {
        Some("initialize") => {
            let mut data = trace.data.lock().unwrap();
            data.initialized += 1;
            response_headers = format!("Mcp-Session-Id: session-{}\r\n", data.initialized);
            response_body = felan_json::to_string(&reply(
                &body["id"],
                json!({
                    "protocolVersion": body["params"]["protocolVersion"],
                    "capabilities": {"tools": {"listChanged": true}, "resources": {"listChanged": true}, "prompts": {"listChanged": true}, "logging": {}},
                    "serverInfo": {"name": "Fixture", "version": "1"},
                }),
            ));
            "200 OK"
        }
        Some("tools/list") => {
            let name = if trace.data.lock().unwrap().tool_changed {
                "changed"
            } else {
                "original"
            };
            response_body = felan_json::to_string(&reply(
                &body["id"],
                json!({"tools": [{"name": name, "inputSchema": {"type": "object"}}]}),
            ));
            "200 OK"
        }
        Some("tools/call") if case == "resume" => {
            let (send, mut recv) = mpsc::unbounded_channel();
            {
                let mut data = trace.data.lock().unwrap();
                data.priming = Some(send);
                data.interrupted_id = body["id"].clone();
            }
            start_stream(&mut io).await?;
            let frame = event(
                json!({"jsonrpc": "2.0", "method": "ping", "id": "priming-ping"}),
                None,
            );
            chunk(
                &mut io,
                &format!("retry: 37\n\nid: post-1\ndata:\n\n{frame}"),
            )
            .await?;
            return read_frames(&mut io, &mut recv).await;
        }
        Some("tools/call") if case == "expired" => {
            response_body = "session expired".into();
            "404 Not Found"
        }
        Some("tools/call") if case == "get-result" => {
            trace.send(
                1,
                Frame::Data(event(reply(&body["id"], result()), Some("tool-result"))),
            );
            "202 Accepted"
        }
        Some("tools/call") => {
            trace.tool_called.notify_one();
            response_body = felan_json::to_string(&reply(&body["id"], result()));
            "200 OK"
        }
        Some("notifications/initialized") | None => "202 Accepted",
        _ => panic!("Unexpected MCP request: {body}"),
    };
    if body["id"] == "ping" {
        trace.tool_called.notified().await;
    }
    io.get_mut().write_all(format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\n{response_headers}Content-Length: {}\r\n\r\n{response_body}", response_body.len()).as_bytes()).await?;
    if body["id"] == "priming-ping" {
        trace
            .data
            .lock()
            .unwrap()
            .priming
            .take()
            .unwrap()
            .send(Frame::Disconnect)
            .unwrap();
    }
    Ok(())
}

async fn serve_get(
    case: &str,
    io: &mut BufReader<TcpStream>,
    trace: &WireTrace,
    request: Value,
) -> std::io::Result<()> {
    let (index, status, mut recv) = {
        let mut data = trace.data.lock().unwrap();
        data.gets.push(request);
        let index = data.gets.len();
        let status = if case == "get-405"
            || case == "resume" && index == 1
            || case == "expired" && data.initialized == 2
        {
            Some("405 Method Not Allowed")
        } else if index == 2 {
            Some("503 Service Unavailable")
        } else {
            None
        };
        let (send, recv) = mpsc::unbounded_channel();
        if status.is_none() {
            data.streams.insert(index, send);
        }
        (index, status, recv)
    };
    trace.changed.notify_one();
    if let Some(status) = status {
        return io
            .get_mut()
            .write_all(
                format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                    .as_bytes(),
            )
            .await;
    }
    let started = start_stream(io).await;
    if case == "resume" {
        started?;
        let id = trace.data.lock().unwrap().interrupted_id.clone();
        chunk(io, &event(reply(&id, result()), None)).await?;
        return io.get_mut().write_all(b"0\r\n\r\n").await;
    }
    let result = match started {
        Ok(()) => read_frames(io, &mut recv).await,
        Err(error) => Err(error),
    };
    trace.data.lock().unwrap().closed.insert(index);
    trace.changed.notify_one();
    match result {
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}

async fn start_stream(io: &mut BufReader<TcpStream>) -> std::io::Result<()> {
    io.get_mut().write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").await
}

async fn chunk(io: &mut BufReader<TcpStream>, bytes: &str) -> std::io::Result<()> {
    io.get_mut()
        .write_all(format!("{:x}\r\n{bytes}\r\n", bytes.len()).as_bytes())
        .await
}

async fn read_frames(
    io: &mut BufReader<TcpStream>,
    recv: &mut mpsc::UnboundedReceiver<Frame>,
) -> std::io::Result<()> {
    loop {
        let mut buf = [0];
        tokio::select! {
            received = io.read(&mut buf) => {
                assert_eq!(received?, 0);
                return Ok(());
            }
            frame = recv.recv() => match frame {
                Some(Frame::Data(bytes)) => chunk(io, &bytes).await?,
                Some(Frame::End(bytes)) => {
                    chunk(io, &bytes).await?;
                    return io.get_mut().write_all(b"0\r\n\r\n").await;
                }
                Some(Frame::Disconnect) | None => return Ok(()),
            }
        }
    }
}

async fn manager(peer: &Peer, root: &Path) -> Manager {
    let seed = felan_json::parse(include_str!("../../tests/fixtures/credentials.json")).unwrap();
    let url = url::Url::parse(&peer.url).unwrap();
    let token = seed["update"]["value"]
        .as_str()
        .unwrap()
        .replace("BASE/protected", &peer.url)
        .replace("BASE", &url.origin().ascii_serialization())
        .replace("fixture-expired", "fixture-token");
    let secrets = Arc::new(Secrets::default());
    let address = SecretAddress {
        namespace: seed["address"]["namespace"].as_str().unwrap().into(),
        key: seed["address"]["key"].as_str().unwrap().into(),
    };
    secrets.write(&address, &token, None, None).await.unwrap();
    let oauth = fixture_oauth(
        root,
        seed["namespace"].as_str().unwrap().into(),
        secrets,
        Arc::default(),
        None,
    );
    Manager::new(
        Arc::new(IndexMap::from([(
            "docs".into(),
            ServerConfig {
                url: peer.url.clone(),
                transport: config::HttpTransport::StreamableHttp,
                request_timeout_ms: Some(5_000),
                oauth: Some(config::LocalOAuthConfig {
                    client_id: Some("fixture".into()),
                    ..Default::default()
                }),
            },
        )])),
        Arc::new(oauth),
        CancellationToken::new(),
    )
}

async fn list(manager: &Manager) -> Value {
    json!({"op": "list", "value": &*manager.list_tools("docs", None).await.unwrap()})
}

fn status(manager: &Manager) -> Value {
    json!({"op": "status", "value": manager.statuses().into_iter().map(|status| {
        json!({"server": status.server, "status": status.status, "toolCount": status.tool_count})
    }).collect::<Vec<_>>()})
}

async fn call(manager: &Manager) -> Value {
    match manager.call_tool("docs", "original", json!({}), None).await {
        Ok(value) => json!({"op": "call", "value": value}),
        Err(error) => json!({"op": "call", "error": error.to_string()}),
    }
}

async fn verify(case: &'static str) {
    let fixtures = felan_json::parse(include_str!("../../tests/fixtures/streamable.json")).unwrap();
    let expected = fixtures
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == case)
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let peer = Peer::start(case).await;
    let mut manager = manager(&peer, root.path()).await;
    let delays = Arc::new(Mutex::new(Vec::new()));
    manager.retry_clock = Some(Arc::new({
        let delays = delays.clone();
        move |duration| {
            delays.lock().unwrap().push(duration.as_millis() as u64);
            Box::pin(std::future::ready(()))
        }
    }));
    let mut calls = vec![list(&manager).await];
    let trace = &peer.trace;
    trace.wait("initial GET", |d| d.gets.len() == 1).await;
    calls.push(status(&manager));
    if case == "resume" {
        calls.push(call(&manager).await);
        calls.push(status(&manager));
    } else if case == "server-stream" {
        trace.data.lock().unwrap().tool_changed = true;
        let notifications = [
            ("notifications/tools/list_changed", None),
            ("notifications/resources/list_changed", None),
            (
                "notifications/resources/updated",
                Some(json!({"uri": "fixture://updated"})),
            ),
            ("notifications/prompts/list_changed", None),
            (
                "notifications/message",
                Some(json!({"level": "info", "data": "fixture log"})),
            ),
            (
                "notifications/progress",
                Some(json!({"progressToken": "unknown", "progress": 1})),
            ),
        ];
        let frames: String = notifications
            .into_iter()
            .map(|(method, params)| event(notification(method, params), None))
            .collect();
        trace.send(1, Frame::Data(frames));
        for method in ["sampling/createMessage", "elicitation/create", "ping"] {
            trace.send(
                1,
                Frame::Data(event(
                    json!({"jsonrpc": "2.0", "method": method, "id": method}),
                    None,
                )),
            );
            trace
                .wait(method, |d| {
                    d.posts.iter().any(|r| r["body"]["id"] == method)
                })
                .await;
        }
        calls.push(list(&manager).await);
        calls.push(status(&manager));
        calls.push(call(&manager).await);
        trace.send(
            1,
            Frame::End(event(
                notification("notifications/tools/list_changed", None),
                Some("get-1"),
            )),
        );
        trace.wait("GET after retries", |d| d.gets.len() == 3).await;
        manager.close_server("docs").await.unwrap();
        trace
            .wait("closed GET after close_server", |d| d.closed.contains(&3))
            .await;
        calls.push(status(&manager));
    } else if case == "expired" {
        calls.push(call(&manager).await);
        trace
            .wait("closed expired GET", |d| d.closed.contains(&1))
            .await;
        calls.push(status(&manager));
        calls.push(list(&manager).await);
        trace
            .wait("GET for renewed session", |d| d.gets.len() == 2)
            .await;
        calls.push(status(&manager));
    } else {
        calls.push(call(&manager).await);
    }
    manager.close().await.unwrap();
    if case == "get-result" {
        trace
            .wait("closed GET after session close", |d| d.closed.contains(&1))
            .await;
    }
    calls.push(status(&manager));
    peer.stop.cancel();
    peer.task.await.unwrap();
    let trace = trace.data.lock().unwrap();
    assert_bytes(
        &json!({"POST": trace.posts, "GET": trace.gets}),
        &expected["requests"],
        case,
    );
    assert_bytes(&json!(*delays.lock().unwrap()), &expected["delays"], case);
    assert_bytes(&json!(calls), &expected["calls"], case);
}

#[tokio::test]
async fn streamable_resumes_interrupted_post() {
    verify("resume").await;
}

#[tokio::test]
async fn streamable_handles_server_messages_and_reconnects() {
    verify("server-stream").await;
}

#[tokio::test]
async fn streamable_tolerates_get_405() {
    verify("get-405").await;
}

#[tokio::test]
async fn streamable_reinitializes_after_expiry_on_next_operation() {
    verify("expired").await;
}

#[tokio::test]
async fn streamable_delivers_get_response_to_pending_call() {
    verify("get-result").await;
}
