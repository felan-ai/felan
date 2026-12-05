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

fn gaps() -> Value {
    felan_json::parse(include_str!("fixtures/gaps.json")).unwrap()
}

#[test]
fn oversized_text_leaves_match_reference_bytes() {
    use sha2::{Digest, Sha256};
    for case in gaps()["fit"].as_array().unwrap() {
        let content: Vec<_> = case["counts"].as_array().unwrap().iter().map(|n| json!({"type":"text","text":text(&case["unit"]).repeat(n.as_u64().unwrap() as usize)})).collect();
        let change = json!({"type":"message.completed","message":{"id":"m","entryId":"entry","role":"assistant","content":content,"timestamp":12}});
        let result = felan_remote::content::publishable_change(&change)
            .unwrap()
            .unwrap();
        let encoded = felan_json::to_string(&result);
        assert_eq!(json!(encoded.len()), case["bytes"]);
        assert_eq!(hex::encode(Sha256::digest(encoded)), case["sha256"]);
        let sizes: Vec<_> = result["message"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|part| text(&part["text"]).len())
            .collect();
        assert_eq!(json!(sizes), case["sizes"]);
    }
}

#[test]
fn quarantines_unreadable_settings_and_sessions() {
    let (_temp, owner, path) = isolated_store();
    let db = ControlDatabase::open(owner, &path, None).unwrap();
    let f = gaps();
    let q = &f["quarantine"];
    let rows = q["corrupt"].as_array().unwrap();
    db.transaction(|db| {
        for row in rows {
            db.put_record(text(&row["kind"]), text(&row["id"]), text(&row["raw"]))?;
        }
        Ok(())
    })
    .unwrap();
    let store = felan_remote::state::RemoteStore::new(&db).unwrap();
    let mut settings = store.settings().unwrap();
    let replacement = settings
        .as_object_mut()
        .unwrap()
        .shift_remove("installId")
        .unwrap();
    assert!(uuid::Uuid::parse_str(text(&replacement)).is_ok());
    assert_eq!(settings, q["replacement"]);
    let sessions: Vec<_> = rows[1..]
        .iter()
        .map(|row| store.session(text(&row["id"])).unwrap())
        .collect();
    assert_eq!(json!(sessions), q["sessions"]);
    assert_eq!(json!(store.sessions().unwrap()), q["remaining"]);
    let quarantined: Vec<_> = db
        .records("quarantine")
        .unwrap()
        .into_iter()
        .map(|(id, data)| {
            let (prefix, nonce) = id.rsplit_once(':').unwrap();
            assert!(uuid::Uuid::parse_str(nonce).is_ok());
            json!({"id":prefix,"data":data})
        })
        .collect();
    assert_eq!(json!(quarantined), q["quarantined"]);
}

struct GapDaemon<'a> {
    rows: &'a [Value],
    snapshot: &'a Value,
    tasks: RefCell<Option<Value>>,
    retained: &'a [Value],
    admissions: RefCell<Vec<Value>>,
    created: &'a str,
    defer: bool,
}
#[async_trait(?Send)]
impl Daemon for GapDaemon<'_> {
    fn sessions(&self) -> Result<Vec<Value>> {
        Ok(self.rows.to_vec())
    }
    fn snapshot(&self, id: &str) -> Result<Option<Value>> {
        Ok(self.rows.iter().find(|row| row["id"] == id).map(|row| {
            let mut s = self.snapshot.clone();
            s.as_object_mut()
                .unwrap()
                .extend(row.as_object().unwrap().clone());
            s
        }))
    }
    fn history(&self, _: &str, _: &str, _: u64) -> Result<Value> {
        panic!("fixture has only one page")
    }
    fn resources(&self, _: &str, root: &str) -> Result<Value> {
        let mut r = json!({"skills":[],"processes":[]});
        if self.rows.get(1).is_some_and(|row| row["root"] == root)
            && let Some(tasks) = self.tasks.borrow().as_ref()
        {
            r["tasks"] = tasks.clone();
        }
        Ok(r)
    }
    fn retained(&self, id: &str) -> Result<bool> {
        Ok(self.retained.iter().any(|entry| entry == id))
    }
    async fn submit(&self, request: &Value, remote: &Value) -> Result<Admission> {
        self.admissions
            .borrow_mut()
            .push(json!({"request":request,"remote":remote}));
        let defer = self.defer && request["op"] == "prompt";
        let response = if remote["requireRetained"] == true
            && !self.retained(text(&request["id"]))?
        {
            json!({"v":1,"re":request["id"],"outcome":"indeterminate","error":{"code":"indeterminate","message":"Not retained.","retryable":false}})
        } else if defer {
            json!({"v":1,"re":request["id"],"outcome":"rejected","error":{"code":"busy","message":"Deferred.","retryable":true}})
        } else {
            let result = if request["op"] == "sessions.create" {
                json!({"sessionId": self.created})
            } else {
                json!({})
            };
            json!({"v":1,"re":request["id"],"outcome":"accepted","result":result})
        };
        Ok(Admission {
            response,
            deferred: defer,
        })
    }
}

#[tokio::test]
async fn create_with_prompt_replays_recorded_crash_points() {
    use felan_remote::{
        commands::{self, CommandContext, Sharing},
        journal::Journal,
    };
    #[derive(Default)]
    struct Shares(Vec<String>);
    impl Sharing for Shares {
        fn is_shared(&self, _: &str) -> Result<bool> {
            Ok(true)
        }
        fn mark_web_created(&mut self, id: &str) -> Result<()> {
            self.0.push(id.into());
            Ok(())
        }
    }
    let f = gaps();
    let c = &f["commands"];
    let base = fixture();
    let id = text(&c["command"]["id"]);
    let project = std::slice::from_ref(&c["project"]);
    for case in c["cases"].as_array().unwrap() {
        let name = text(&case["name"]);
        let (_temp, owner, path) = isolated_store();
        let mut db = ControlDatabase::open(owner.clone(), &path, None).unwrap();
        if !case["entry"].is_null() {
            Journal::new(&db).unwrap().write(&case["entry"]).unwrap();
        }
        db.close();
        let db = ControlDatabase::open(owner, &path, None).unwrap();
        let mut journal = Journal::new(&db).unwrap();
        let daemon = GapDaemon {
            rows: &[],
            snapshot: &Value::Null,
            tasks: RefCell::default(),
            retained: case["retained"].as_array().unwrap(),
            admissions: RefCell::default(),
            created: text(&base["session"]),
            defer: case["defer"] == true,
        };
        let mut shares = Shares::default();
        let now = base["initial"].as_i64().unwrap();
        let mut ctx = CommandContext {
            daemon: &daemon,
            sharing: &mut shares,
            owner: base["host"]["userId"].as_str(),
            capabilities: &c["capabilities"],
            projects: project,
            started_at: now,
            received_at: now,
            unrecorded_is_indeterminate: false,
        };
        let outcome = commands::execute(&mut journal, &c["command"], &mut ctx)
            .await
            .unwrap();
        assert_eq!(json!(outcome), case["outcome"], "{name}");
        assert_eq!(
            json!(*daemon.admissions.borrow()),
            case["admissions"],
            "{name}"
        );
        assert_eq!(json!(shares.0), case["shared"], "{name}");
        assert_eq!(
            db.record("command", id).unwrap().unwrap(),
            felan_json::to_string(&case["journal"]),
            "{name}"
        );
    }
}

fn http_rows(base: &Value, suffix: &str) -> Vec<Value> {
    base["http"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| text(&row["path"]).ends_with(suffix))
        .cloned()
        .collect()
}

fn recorded_rpc(op: &str, body: &Value, reply: &Value, headers: &Value) -> Value {
    json!({"method":"POST","path":format!("/rest/v1/rpc/{op}"),"headers":headers,"request":felan_json::to_string(body),"status":reply["status"],"response":reply["body"]})
}

#[tokio::test]
async fn publication_403_task_retries_and_host_default_match_reference() {
    let base = fixture();
    let f = gaps();
    let p = &f["publication"];
    let transition = &p["transition"];
    let rows = p["rows"].as_array().unwrap();
    let denied = text(&rows[0]["id"]);
    let healthy = text(&rows[1]["id"]);
    let tokens = http_rows(&base, "/token");
    let registers = http_rows(&base, "/host_register");
    let mut http = vec![tokens[0].clone(), registers[0].clone()];
    for item in p["requests"].as_array().unwrap() {
        let index = usize::from(item["phase"] != "start");
        if http.len() == 3 {
            http.push(tokens[1].clone());
        }
        let mut headers = registers[0]["headers"].clone();
        headers["authorization"] = json!(format!(
            "Bearer {}",
            text(&tokens[index]["response"]["token"])
        ));
        http.push(recorded_rpc(
            text(&item["op"]),
            &item["body"],
            &item["reply"],
            &headers,
        ));
    }
    http.extend([tokens[0].clone(), registers[0].clone()]);
    for call in transition["switched"].as_array().unwrap() {
        http.push(recorded_rpc(
            "publish_session_events",
            &json!({"p_session":call["row"],"p_events":call["events"]}),
            &json!({"status":200,"body":4}),
            &registers[0]["headers"],
        ));
    }
    for call in transition["switchDetails"].as_array().unwrap() {
        http.push(recorded_rpc(
            "publish_session_tasks",
            call,
            &json!({"status":200,"body":null}),
            &registers[0]["headers"],
        ));
    }
    let replay = json!({"origin":base["origin"],"http":http,"realtime":[]});
    let (api, server) = replay_platform(&replay).await;
    let (_temp, owner, path) = isolated_store();
    let db = ControlDatabase::open(owner, &path, None).unwrap();
    db.transaction(|db| {
        db.put_record(
            "settings",
            "settings",
            &felan_json::to_string(&json!({"version":1,"settings":p["settings"]})),
        )
    })
    .unwrap();
    let daemon = GapDaemon {
        rows,
        snapshot: &base["snapshot"],
        tasks: RefCell::new(Some(json!([p["task"]]))),
        retained: &[],
        admissions: RefCell::default(),
        created: "",
        defer: false,
    };
    let now = Arc::new(AtomicI64::new(base["initial"].as_i64().unwrap()));
    let credential = text(&http_rows(&base, "/poll")[0]["response"]["credential"]).to_owned();
    let mut connector = Connector::new(&db, &daemon, options(&base, &api, &now)).unwrap();
    connector.connect(credential.clone()).await.unwrap();
    for check in p["checks"].as_array().unwrap() {
        let phase = text(&check["phase"]);
        now.store(check["now"].as_i64().unwrap(), Ordering::SeqCst);
        if phase != "exchange" {
            if phase == "changed" {
                daemon.tasks.borrow_mut().as_mut().unwrap()[0]["notes"] = json!("changed");
            }
            connector
                .observe(
                    &json!({"v":1,"session":healthy,"rev":8,"change":{"type":"tasks.updated"}}),
                )
                .await
                .unwrap();
        }
        connector.publish().await.unwrap();
        let issue = connector.publisher.issues().get(denied).unwrap();
        let mut issues = vec![format!("{denied}: {issue}")];
        issues.extend(
            connector
                .publisher
                .task_detail_issues()
                .map(|(id, issue)| format!("{id}: {issue}")),
        );
        assert_eq!(
            format!("{} session issue(s). {}", issues.len(), issues.join("; ")),
            check["message"],
            "{phase}"
        );
        assert_eq!(
            json!(connector.publisher.outbox.pending(denied).unwrap().len()),
            check["pending"],
            "{phase}"
        );
        assert!(
            connector
                .publisher
                .outbox
                .pending(healthy)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(records(&db, "session"), p["published"]);
    assert_eq!(
        connector.publisher.store.settings().unwrap(),
        transition["before"]
    );
    connector.close().await.unwrap();
    let mut opts = options(&base, &api, &now);
    opts.remote = Some(json!({"share":"on-request","projects":[]}));
    let mut connector = Connector::new(&db, &daemon, opts).unwrap();
    let mut r = connector.publisher.store.session(healthy).unwrap().unwrap();
    r["explicit"] = json!(true);
    connector.publisher.store.set_session(healthy, &r).unwrap();
    let err = connector
        .configure_sharing(&json!({"action":"share","share":"all"}))
        .await
        .unwrap_err();
    assert_eq!(
        json!({"code":err.code,"message":err.message}),
        transition["denied"]
    );
    connector.connect(credential).await.unwrap();
    assert_eq!(records(&db, "session"), transition["recordsBeforePublish"]);
    connector.publish().await.unwrap();
    assert_eq!(records(&db, "session"), transition["records"]);
    assert_eq!(
        connector.publisher.store.settings().unwrap(),
        transition["after"]
    );
    connector.close().await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), server)
        .await
        .unwrap()
        .unwrap();
}

async fn read_rpc(listener: &TcpListener, expected_path: &str) -> (tokio::net::TcpStream, Value) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    r.read_line(&mut line).await.unwrap();
    assert_eq!(line.trim(), format!("POST {expected_path} HTTP/1.1"));
    let mut len = None;
    loop {
        line.clear();
        r.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        if key.eq_ignore_ascii_case("content-length") {
            len = Some(value.trim().parse().unwrap());
        }
    }
    let mut buf = vec![0; len.unwrap()];
    r.read_exact(&mut buf).await.unwrap();
    (
        r.into_inner(),
        felan_json::parse(std::str::from_utf8(&buf).unwrap()).unwrap(),
    )
}

async fn reply_rpc(mut stream: tokio::net::TcpStream, value: &Value) {
    let response = felan_json::to_string(value);
    stream.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{response}", response.len()).as_bytes()).await.unwrap();
}

#[tokio::test]
async fn concurrent_project_change_reregisters_latest_configuration() {
    let base = fixture();
    let f = gaps();
    let projects = &f["projects"];
    let (_temp, owner, path) = isolated_store();
    let project_path = owner.root.join("project");
    fs::create_dir(&project_path).unwrap();
    let db = ControlDatabase::open(owner, &path, None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = format!("http://{}", listener.local_addr().unwrap());
    let mut token = http_rows(&base, "/token").remove(0)["response"].clone();
    token["supabase"]["url"] = json!(local);
    let daemon = GapDaemon {
        rows: &[],
        snapshot: &Value::Null,
        tasks: RefCell::default(),
        retained: &[],
        admissions: RefCell::default(),
        created: "",
        defer: false,
    };
    let now = Arc::new(AtomicI64::new(base["initial"].as_i64().unwrap()));
    let mut opts = options(&base, &local, &now);
    opts.remote = None;
    let credential = text(&http_rows(&base, "/poll")[0]["response"]["credential"]).to_owned();
    let registry = felan_remote::state::RemoteStore::new(&db).unwrap();
    let mut connector = Connector::new(&db, &daemon, opts).unwrap();
    let serve = async {
        let (tcp, _) = read_rpc(&listener, "/api/v1/hosts/token").await;
        reply_rpc(tcp, &token).await;
        let (tcp, registration) = read_rpc(&listener, "/rest/v1/rpc/host_register").await;
        assert_eq!(
            registration["p_registration"]["projects"],
            projects["calls"][0]
        );
        let opened = registry
            .add_project(&project_path, projects["opened"]["name"].as_str())
            .unwrap();
        assert!(uuid::Uuid::parse_str(text(&opened["id"])).is_ok());
        assert_eq!(opened["path"], json!(project_path));
        reply_rpc(tcp, &Value::Null).await;
        let expected = |index: usize| {
            let mut calls = projects["calls"][index].clone();
            for project in calls.as_array_mut().unwrap() {
                assert_eq!(project["id"], projects["opened"]["id"]);
                assert_eq!(project["path"], projects["opened"]["path"]);
                project["id"] = opened["id"].clone();
                project["path"] = opened["path"].clone();
            }
            calls
        };
        for i in 1..4 {
            let (tcp, registration) = read_rpc(&listener, "/rest/v1/rpc/host_register").await;
            assert_eq!(registration["p_registration"]["projects"], expected(i));
            reply_rpc(tcp, &Value::Null).await;
        }
    };
    let work = async {
        connector.connect(credential).await.unwrap();
        connector
            .configure_sharing(
                &json!({"action":"open_project","path":project_path,"name":"ignored"}),
            )
            .await
            .unwrap();
        let repeated = connector.projects().unwrap();
        assert_eq!(repeated[0]["name"], projects["repeated"][0]["name"]);
        let error = connector
            .configure_sharing(
                &json!({"action":"open_project","path":project_path.join("missing")}),
            )
            .await
            .unwrap_err();
        assert_eq!(
            json!({"code":error.code,"message":error.message}),
            projects["missing"]
        );
        connector
            .configure_sharing(&json!({"action":"close_project","id":repeated[0]["id"]}))
            .await
            .unwrap();
        assert_eq!(connector.projects().unwrap(), json!([]));
        connector.close().await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(25), async {
        tokio::join!(serve, work);
    })
    .await
    .unwrap();
}

#[test]
fn backfill_preserves_the_message_time_instead_of_the_publication_clock() {
    let (_temp, owner, path) = isolated_store();
    let db = ControlDatabase::open(owner, &path, None).unwrap();
    let mut f = fixture();
    let message_time = 1641179046000_i64;
    f["snapshot"]["history"]["entries"] = json!([{
        "id":"ab12bc34","entryId":"ab12bc34","role":"user","timestamp":message_time,
        "content":[{"type":"text","text":"What color was the bicycle?"}]
    }]);
    let daemon = TestDaemon {
        f: &f,
        admissions: RefCell::default(),
    };
    let mut publisher =
        felan_remote::publication::Publisher::new(&db, &daemon, Some("all")).unwrap();
    let now = f["initial"].as_i64().unwrap();
    publisher.configure(now).unwrap();
    let entries = publisher.outbox.pending(text(&f["session"])).unwrap();
    assert_eq!(entries[0]["change"]["type"], "message.completed");
    assert_eq!(entries[0]["occurredAt"], message_time);
    assert_eq!(entries[1]["change"]["type"], "model.updated");
    assert_eq!(entries[1]["occurredAt"], now);
}
