use async_trait::async_trait;
use felan_remote::{
    Result,
    connector::{Connector, Options},
    daemon::{Admission, Daemon},
};
use felan_store::{ControlDatabase, Ownership, Result as StoreResult};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};

fn fixture() -> Value {
    felan_json::parse(include_str!("fixtures/exchange.json")).unwrap()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}
struct Owner {
    root: PathBuf,
    agent: PathBuf,
}
impl Ownership for Owner {
    fn namespace_id(&self) -> &str {
        "remote-test"
    }
    fn agent_dir(&self) -> &Path {
        &self.agent
    }
    fn roots(&self) -> Vec<PathBuf> {
        vec![self.root.clone()]
    }
    fn assert_current(&self) -> StoreResult<()> {
        Ok(())
    }
    fn watch_path(&self, p: &Path) -> StoreResult<Box<dyn Send + Sync>> {
        self.assert_owns_path(p)?;
        Ok(Box::new(()))
    }
    fn canonical_path(&self, p: &Path) -> StoreResult<PathBuf> {
        for a in p.ancestors() {
            if a == p && p.exists() {
                return Ok(p.canonicalize()?);
            }
            if a.exists() {
                return Ok(a.canonicalize()?.join(p.strip_prefix(a).unwrap()));
            }
        }
        Err(felan_store::StoreError::new(
            "invalid_request",
            "Outside fixture",
        ))
    }
    fn assert_owns_path(&self, p: &Path) -> StoreResult<PathBuf> {
        let p = self.canonical_path(p)?;
        if p.starts_with(&self.root) {
            Ok(p)
        } else {
            Err(felan_store::StoreError::new(
                "invalid_request",
                "Outside fixture",
            ))
        }
    }
    fn own_root(&self, p: &Path) -> StoreResult<()> {
        self.assert_owns_path(p)?;
        Ok(())
    }
    #[cfg(windows)]
    fn assert_owned_file(&self, p: &Path, _: &fs::File) -> StoreResult<()> {
        self.own_root(p)
    }
    #[cfg(windows)]
    fn create_store_directory(&self, p: &Path) -> StoreResult<()> {
        fs::create_dir_all(self.assert_owns_path(p)?)?;
        Ok(())
    }
}
struct TestDaemon<'a> {
    f: &'a Value,
    admissions: RefCell<Vec<Value>>,
}
#[async_trait(?Send)]
impl Daemon for TestDaemon<'_> {
    fn sessions(&self) -> Result<Vec<Value>> {
        Ok(vec![self.f["row"].clone()])
    }
    fn snapshot(&self, id: &str) -> Result<Option<Value>> {
        assert_eq!(self.f["session"], id);
        Ok(Some(self.f["snapshot"].clone()))
    }
    fn history(&self, _: &str, _: &str, _: u64) -> Result<Value> {
        panic!("fixture has only one page")
    }
    fn resources(&self, _: &str, _: &str) -> Result<Value> {
        Ok(self.f["resources"].clone())
    }
    fn retained(&self, _: &str) -> Result<bool> {
        Ok(false)
    }
    async fn submit(&self, request: &Value, remote: &Value) -> Result<Admission> {
        self.admissions
            .borrow_mut()
            .push(json!({"request":request,"remote":remote}));
        Ok(Admission {
            response: self.f["submitResponse"].clone(),
            deferred: false,
        })
    }
}
fn options(f: &Value, url: &str, now: &Arc<AtomicI64>) -> Options {
    let mut o = Options::new(
        url.into(),
        text(&f["config"]["name"]).into(),
        text(&f["config"]["daemonVersion"]).into(),
    );
    let time = now.clone();
    o.clock = Arc::new(move || time.load(Ordering::SeqCst));
    o.remote = Some(json!({"share":"all","projects":[]}));
    o
}
fn records(db: &ControlDatabase, kind: &str) -> Value {
    Value::Array(
        db.records(kind)
            .unwrap()
            .into_iter()
            .map(|(id, data)| json!({"id":id,"data":data}))
            .collect(),
    )
}

type Incoming = tokio::sync::mpsc::Receiver<tokio::net::TcpStream>;
async fn replay_platform(f: &Value) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (http, hrx) = tokio::sync::mpsc::channel(16);
    let (ws, wrx) = tokio::sync::mpsc::channel(4);
    let calls = f["http"].as_array().unwrap().len()
        + f["realtime"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v.get("upgrade").is_some())
            .count();
    let http_work = http_server(f, origin.clone(), hrx);
    let ws_work = socket_server(f, wrx);
    let server = tokio::spawn(async move {
        for _ in 0..calls {
            let (tcp, addr) = listener.accept().await.unwrap();
            assert!(addr.ip().is_loopback());
            let mut b = [0];
            tcp.peek(&mut b).await.unwrap();
            match b[0] {
                b'G' => ws.send(tcp).await.unwrap(),
                b'P' => http.send(tcp).await.unwrap(),
                _ => panic!("unexpected method"),
            }
        }
        drop(http);
        drop(ws);
        http_work.await.unwrap();
        ws_work.await.unwrap();
    });
    (origin, server)
}
fn http_server(f: &Value, local: String, mut incoming: Incoming) -> tokio::task::JoinHandle<()> {
    let reference = text(&f["origin"]).to_owned();
    assert_eq!(
        url::Url::parse(&reference).unwrap().host_str(),
        Some("127.0.0.1")
    );
    let mut exchanges = f["http"].as_array().unwrap().clone();
    tokio::spawn(async move {
        for (index, row) in exchanges.iter_mut().enumerate() {
            let socket = incoming.recv().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(
                line.trim(),
                format!("{} {} HTTP/1.1", text(&row["method"]), text(&row["path"])),
                "RPC {index}"
            );
            let mut headers = HashMap::new();
            loop {
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                if line == "\r\n" {
                    break;
                }
                let (k, v) = line.trim().split_once(':').unwrap();
                headers.insert(k.to_lowercase(), v.trim().to_owned());
            }
            for (k, v) in row["headers"].as_object().unwrap() {
                assert!(
                    headers.get(k).is_some_and(|s| s == v.as_str().unwrap()),
                    "RPC {index}, header {k}"
                );
            }
            let n = headers["content-length"].parse().unwrap();
            let mut bytes = vec![0; n];
            reader.read_exact(&mut bytes).await.unwrap();
            assert_eq!(
                std::str::from_utf8(&bytes).unwrap(),
                text(&row["request"]),
                "RPC {index}, request bytes"
            );
            let v = &mut row["response"];
            if let Some(s) = v.get_mut("supabase") {
                assert_eq!(s["url"], reference);
                s["url"] = json!(local);
            }
            for k in ["verificationUri", "verificationUriComplete"] {
                if let Some(s) = v.get_mut(k) {
                    *s = json!(text(s).replacen(&reference, &local, 1));
                }
            }
            let body = felan_json::to_string(v);
            let reply = format!(
                "HTTP/1.1 {} Replay\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                row["status"],
                body.len(),
                body
            );
            reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        }
    })
}
fn isolated_store() -> (tempfile::TempDir, Arc<Owner>, PathBuf) {
    let temp = tempfile::Builder::new()
        .prefix("felan-remote-")
        .tempdir_in(if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        })
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    let agent = root.join("agent");
    fs::create_dir(&agent).unwrap();
    let owner = Arc::new(Owner {
        root: root.clone(),
        agent,
    });
    let path = root.join("control");
    (temp, owner, path)
}
#[tokio::test]
async fn connector_replays_pair_refresh_publish_reconnect_and_command_restart() {
    let f = fixture();
    let (api, server) = replay_platform(&f).await;
    let (_temp, owner, path) = isolated_store();
    let daemon = TestDaemon {
        f: &f,
        admissions: RefCell::default(),
    };
    let now = Arc::new(AtomicI64::new(f["initial"].as_i64().unwrap()));
    let open = || ControlDatabase::open(owner.clone(), &path, None).unwrap();
    let credential;
    {
        let db = open();
        db.transaction(|db|db.put_record("settings","settings",&felan_json::to_string(&json!({"version":1,"settings":{"installId":f["installId"],"share":"on-request","projects":[]}})))).unwrap();
        let mut c = Connector::new(&db, &daemon, options(&f, &api, &now)).unwrap();
        let pairing = c.pairing().unwrap();
        let start = pairing.start().await.unwrap();
        let grant = pairing.wait(&start).await.unwrap();
        credential = text(&grant["credential"]).to_owned();
        assert_eq!(grant["host"], f["host"]);
        c.connect(credential.clone()).await.unwrap();
        assert_eq!(
            json!(db.outbox(text(&f["session"]), None, None).unwrap()),
            f["outbox"][0]
        );
        c.claim().await.unwrap();
        c.publish().await.unwrap();
        c.subscribe().await.unwrap();
        c.claim().await.unwrap();
        assert_eq!(records(&db, "session"), f["published"]);
        assert_eq!(records(&db, "outbox_cursor"), f["cursors"]);
        let hints = f["realtime"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["in"][3] == "broadcast")
            .collect::<Vec<_>>();
        let refresh_at = c.refresh_at().unwrap();
        now.store(refresh_at, Ordering::SeqCst);
        assert_eq!(
            c.next_command().await.unwrap()["payload"],
            hints[0]["in"][4]["payload"]
        );
        c.claim().await.unwrap();
        assert!(
            c.next_command().await.is_err(),
            "server dropped first socket"
        );
        c.reconnect_socket().await.unwrap();
        c.claim().await.unwrap();
        assert_eq!(
            c.next_command().await.unwrap()["payload"],
            hints[1]["in"][4]["payload"]
        );
        assert_eq!(c.claim().await.unwrap_err().code, "retry");
        assert_eq!(records(&db, "command"), f["journal"]);
        c.close().await.unwrap();
    }
    {
        let db = open();
        let mut c = Connector::new(&db, &daemon, options(&f, &api, &now)).unwrap();
        c.connect(credential).await.unwrap();
        c.claim().await.unwrap();
        c.subscribe().await.unwrap();
        c.claim().await.unwrap();
        assert_eq!(records(&db, "command"), json!([]));
        c.close().await.unwrap();
    }
    assert_eq!(
        felan_json::to_string(&json!(*daemon.admissions.borrow())),
        felan_json::to_string(&f["submitted"])
    );
    tokio::time::timeout(Duration::from_secs(30), server)
        .await
        .unwrap()
        .unwrap();
}

fn socket_server(f: &Value, mut incoming: Incoming) -> tokio::task::JoinHandle<()> {
    let server_log = f["realtime"].as_array().unwrap().clone();
    tokio::spawn(async move {
        let mut socket: Option<tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>> = None;
        for action in server_log {
            if let Some(path) = action["upgrade"].as_str() {
                if let Some(mut ws) = socket.take() {
                    let _ = ws.close(None).await;
                }
                let tcp = incoming.recv().await.unwrap();
                socket = Some(
                    accept_hdr_async(tcp, |req: &Request, res: Response| {
                        assert_eq!(req.uri().to_string(), path);
                        Ok(res)
                    })
                    .await
                    .unwrap(),
                );
            } else if let Some(frame) = action.get("out") {
                let msg = socket.as_mut().unwrap().next().await.unwrap().unwrap();
                assert!(
                    msg.to_text().unwrap() == felan_json::to_string(frame),
                    "{} socket {}, outgoing {}",
                    action["phase"],
                    action["n"],
                    frame[3]
                );
            } else if let Some(frame) = action.get("in") {
                socket
                    .as_mut()
                    .unwrap()
                    .send(Message::Text(felan_json::to_string(frame).into()))
                    .await
                    .unwrap();
            }
        }
    })
}

#[test]
fn publication_and_split_stream_secrets_match_reference() {
    use felan_remote::{content, text::TextSanitizer};
    let f = felan_json::parse(include_str!("fixtures/content.json")).unwrap();
    for case in f["streams"].as_array().unwrap() {
        let mut state = TextSanitizer::default();
        let ops = case["ops"].as_array().unwrap();
        for op in ops {
            assert_eq!(json!(state.push(&op["event"]).unwrap()), op["expected"]);
        }
        let event = &ops[0]["event"];
        assert_eq!(
            json!(state.finish(text(&event["session"]), text(&event["stream"]["message"]))),
            case["end"]
        );
    }
    for c in f["changes"].as_array().unwrap() {
        assert_eq!(
            json!(content::publishable_change(&c["input"]).unwrap()),
            c["result"]
        );
    }
    assert_eq!(
        json!(content::published_task_details(&f["tasks"]).unwrap()),
        f["details"]
    );
    assert_eq!(content::published_session(&f["session"]).unwrap(), f["row"]);
}

#[test]
fn outbox_preserves_sequence_order_and_cursor_after_fast_forward() {
    let (_temp, owner, path) = isolated_store();
    let db = ControlDatabase::open(owner, &path, None).unwrap();
    let outbox = felan_remote::outbox::RemoteOutbox::new(&db).unwrap();
    let f = fixture();
    let c = &f["ordering"];
    let id = text(&c["id"]);
    let items = c["items"].as_array().unwrap();
    let check = |i: usize| {
        let stored = json!({"pending":outbox.pending(id).unwrap(),"rows":db.outbox(id,None,None).unwrap(),"cursor":db.record("outbox_cursor",id).unwrap()});
        assert_eq!(stored, c["ordered"][i]);
    };
    outbox.initialize(id, &items[..1]).unwrap();
    outbox.append(id, &items[1..]).unwrap();
    check(0);
    outbox.acknowledge(id, 1).unwrap();
    check(1);
    outbox.fast_forward(id, 100).unwrap();
    check(2);
    outbox.acknowledge(id, 102).unwrap();
    check(3);
    outbox.drop_session(id).unwrap();
    check(4);
}
