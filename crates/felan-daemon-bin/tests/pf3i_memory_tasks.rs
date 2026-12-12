#![cfg(unix)]

use felan_session::{SessionOptions, Sources, SystemSources, Transcript};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, UnixStream},
    process::{Child, Command},
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(60);
const STEP_LIMIT: Duration = Duration::from_secs(15);
const FIRST: &str = "01940000-0000-7000-8000-000000000001";
const SECOND: &str = "01940000-0000-7000-8000-000000000002";
const SUMMARY: &str = "# Memory summary\n\nThe fixture uses the blue notebook.\n";
const MODEL: &str = "gpt-5.4-mini";

struct Fixture {
    daemon: Child,
    directory: PathBuf,
    fillers: Vec<String>,
    _temp: tempfile::TempDir,
}

impl Fixture {
    async fn start(threads: usize, extension: &str, model_url: &str) -> (Self, Peer) {
        let tmp = tempfile::Builder::new()
            .prefix("pf3i-mt-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let directory = root.join("rt");
        let agent = directory.join("agent");
        let work = root.join("work");
        let filler_work = root.join("fillers");
        for dir in [
            &directory,
            &agent,
            &work,
            &filler_work,
            &root.join("home"),
            &root.join("bin"),
        ] {
            fs::create_dir(dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let sessions = agent.join("sessions");
        fs::create_dir(&sessions).unwrap();
        seed_session(&work, &sessions, FIRST, "First fixture root");
        seed_session(&work, &sessions, SECOND, "Second fixture root");
        let fillers: Vec<_> = (16..25)
            .map(|n| {
                let id = format!("01940000-0000-7000-8000-{n:012x}");
                seed_session(&filler_work, &sessions, &id, "Eviction pressure");
                id
            })
            .collect();

        write_json(
            &agent.join("models.json"),
            &json!({"providers":{"fixture":{"baseUrl":model_url,"api":"openai-completions",
                "apiKey":"fixture","models":[{"id":MODEL,"name":"Fixture Mini","contextWindow":128000}]}}}),
        );
        write_json(
            &agent.join("settings.json"),
            &json!({"defaultProvider":"fixture","defaultModel":MODEL}),
        );
        let mut host = felan_json::parse(include_str!("../src/host.json")).unwrap();
        host["extensions"] = json!([{"package":extension}]);
        if extension != "@felan-ai/ext-memory" {
            host["services"]
                .as_array_mut()
                .unwrap()
                .retain(|s| s["id"] != "felan.memory.scheduler");
        }
        let host_path = root.join("host.json");
        write_json(&host_path, &host);

        let target = json!({"kind":"isolated","directory":directory,"namespaceId":"test","storeRoots":[directory]});
        let mut daemon = Command::new(env!("CARGO_BIN_EXE_felan-daemon"))
            .arg(felan_json::to_string(&target))
            .arg("--foreground")
            .arg("--host-config")
            .arg(host_path)
            .env_clear()
            .env("FELAN_DEPENDENCY_INSTALLS", "deny")
            .env("HOME", root.join("home"))
            .env("PATH", root.join("bin"))
            .env("TMPDIR", &root)
            .env("FELAN_AGENT_DIR", agent)
            .env("PI_OFFLINE", "1")
            .env("FELAN_DAEMON_FIXTURE_HOST_IO", "1")
            .env("FELAN_DAEMON_THREADS", threads.to_string())
            .current_dir(&work)
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut ready = String::new();
        timeout(
            STEP_LIMIT,
            BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut ready),
        )
        .await
        .expect("daemon readiness timed out")
        .unwrap();
        assert!(
            ready.ends_with(": ready\n"),
            "daemon did not start: {ready:?}; diagnostics: {:?}",
            fs::read_to_string(directory.join("runtime/stderr.log"))
        );
        let runtime = directory.join("runtime");
        let mut peer = Peer {
            stream: BufReader::new(UnixStream::connect(runtime.join("ipc.sock")).await.unwrap()),
            identity: Value::Null,
            frames: Vec::new(),
        };
        let hello = peer
            .call(
                "hello",
                None,
                json!({
                    "clientVersion":"fixture","protocol":1,"kind":"tui","interactionKinds":[],
                    "capabilities":["ui.view","ui.document","ui.action"],
                    "target":{"kind":"isolated","runtimeDir":runtime,"fixtureRoot":directory},
                }),
            )
            .await;
        peer.identity = hello["identity"].clone();
        (
            Self {
                daemon,
                directory,
                fillers,
                _temp: tmp,
            },
            peer,
        )
    }

    async fn apply_eviction_pressure(&self, peer: &mut Peer) {
        for id in &self.fillers {
            let attached = peer.attach(id).await;
            peer.detach(id, &attached).await;
        }
    }

    fn memory_project(&self, cwd: &Value) -> PathBuf {
        fs::read_dir(self.directory.join("agent/memory/v1/projects"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| read_json(&path.join("project.json"))["canonicalRoot"] == *cwd)
            .expect("the two roots' shared memory project")
    }

    async fn stop(mut self) {
        self.daemon.kill().await.unwrap();
    }
}

fn seed_session(cwd: &Path, sessions: &Path, id: &str, name: &str) {
    let mut transcript = Transcript::create_with(
        cwd,
        sessions,
        SessionOptions {
            id: Some(id.into()),
            ..Default::default()
        },
        Box::new(SystemSources),
    )
    .unwrap();
    transcript.append_model_change("fixture", MODEL).unwrap();
    transcript.append_thinking_level_change("off").unwrap();
    transcript.append_session_info(name).unwrap();
    transcript
        .append_message(json!({"role":"user","content":name,"timestamp":SystemSources.now_ms()}))
        .unwrap();
    assert!(transcript.session_file().unwrap().is_file());
}

fn read_json(path: &Path) -> Value {
    felan_json::parse(
        &fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .unwrap()
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, felan_json::to_string(value)).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

struct Peer {
    stream: BufReader<UnixStream>,
    identity: Value,
    frames: Vec<Value>,
}

impl Peer {
    async fn wait(
        &mut self,
        since: usize,
        label: &str,
        predicate: impl Fn(&Value) -> bool,
    ) -> Value {
        let mut index = since;
        loop {
            if let Some(frame) = self.frames[index..].iter().find(|frame| predicate(frame)) {
                return frame.clone();
            }
            index = self.frames.len();
            let mut line = String::new();
            assert_ne!(
                timeout(STEP_LIMIT, self.stream.read_line(&mut line))
                    .await
                    .unwrap_or_else(|_| {
                        let recent: Vec<_> = self.frames[since..]
                            .iter()
                            .rev()
                            .take(6)
                            .map(|f| {
                                (
                                    &f["session"],
                                    &f["change"]["type"],
                                    &f["change"]["run"],
                                    &f["change"]["presentation"]["title"],
                                )
                            })
                            .collect();
                        panic!("timed out waiting for {label}; recent frames: {recent:?}")
                    })
                    .unwrap(),
                0,
                "daemon closed the socket"
            );
            self.frames.push(felan_json::parse(&line).unwrap());
        }
    }

    async fn call(&mut self, op: &str, session: Option<&str>, params: Value) -> Value {
        let id = SystemSources.session_id().unwrap();
        let mut request = json!({"v":1,"id":id,"op":op,"params":params});
        if let Some(session) = session {
            request["session"] = session.into();
        }
        let wire = felan_json::to_string(&request) + "\n";
        self.stream.write_all(wire.as_bytes()).await.unwrap();
        let reply = self.wait(self.frames.len(), op, |f| f["re"] == id).await;
        assert_eq!(reply["outcome"], "accepted", "{op}: {reply}");
        reply["result"].clone()
    }

    async fn attach(&mut self, session: &str) -> Value {
        self.call("attach", Some(session), json!({"expected":self.identity}))
            .await
    }

    async fn detach(&mut self, session: &str, attachment: &Value) {
        self.call(
            "detach",
            Some(session),
            json!({"attachmentId":attachment["attachmentId"]}),
        )
        .await;
    }

    async fn row(&mut self, session: &str) -> Value {
        let listed = self
            .call("sessions.list", None, json!({"root":session}))
            .await;
        listed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session"] == session)
            .unwrap_or_else(|| panic!("session {session} missing from {listed}"))
            .clone()
    }

    async fn command(&mut self, session: &str, name: &str) -> Value {
        self.call(
            "command.invoke",
            Some(session),
            json!({"name":name,"arguments":""}),
        )
        .await["runId"]
            .clone()
    }

    async fn idle(&mut self, since: usize, session: &str, run: &Value) {
        self.wait(since, "run to settle", |frame| {
            frame["session"] == session
                && frame["change"]["type"] == "run.updated"
                && frame["change"]["run"]["id"] == *run
                && frame["change"]["run"]["state"] == "idle"
        })
        .await;
    }

    async fn action(&mut self, element: &Value, id: &str, values: Value) {
        let outcome = if id == "close" { "cancel" } else { "submit" };
        self.call(
            "ui.action",
            Some(FIRST),
            json!({"elementId":element["id"],"revision":element["revision"],
            "actionId":id,"outcome":outcome,"values":values}),
        )
        .await;
    }

    async fn task_view(&mut self, since: usize, matches: impl Fn(&Value) -> bool) -> Value {
        let frame = self
            .wait(since, "task presentation", |frame| {
                is_task_frame(frame) && matches(&frame["change"]["presentation"])
            })
            .await;
        frame["change"]["presentation"].clone()
    }

    async fn open_tasks(&mut self) -> (Value, Value) {
        let since = self.frames.len();
        let run = self.command(FIRST, "tasks").await;
        let view = self.task_view(since, |view| view["kind"] == "view").await;
        (run, view)
    }
}

fn is_task_frame(frame: &Value) -> bool {
    frame["session"] == FIRST
        && frame["change"]["type"] == "presentation.updated"
        && frame["change"]["presentation"]["hint"]["id"] == "felan.tasks"
}

fn assert_tasks(view: &Value, graph_revision: u64, titles: &[&str]) {
    let suffix = format!("(r{graph_revision})");
    assert!(view["title"].as_str().unwrap().ends_with(&suffix), "{view}");
    let mut actual: Vec<_> = view["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["values"]["title"].as_str().unwrap())
        .collect();
    actual.sort_unstable();
    assert_eq!(actual, titles);
}

#[tokio::test]
async fn task_view_blocks_idle_eviction_and_reopened_subscription_keeps_revisions() {
    for threads in [1, 4] {
        timeout(LIMIT, task_view_across_eviction(threads))
            .await
            .unwrap_or_else(|_| panic!("task view case timed out with {threads} threads"));
    }
}

async fn task_view_across_eviction(threads: usize) {
    let (fixture, mut peer) =
        Fixture::start(threads, "@felan-ai/ext-tasks", "http://127.0.0.1:1/v1").await;
    let attached = peer.attach(FIRST).await;
    let (old_run, empty) = peer.open_tasks().await;
    assert_tasks(&empty, 0, &[]);
    let since = peer.frames.len();
    peer.action(&empty, "create", json!({"title":"Original task"}))
        .await;
    let detail = peer
        .task_view(since, |view| view["kind"] == "document")
        .await;
    assert!(
        detail["fallback"]
            .as_str()
            .unwrap()
            .contains("graph revision 1"),
        "{detail}"
    );

    peer.detach(FIRST, &attached).await;
    fixture.apply_eviction_pressure(&mut peer).await;
    assert_eq!(peer.row(&fixture.fillers[0]).await["residency"], "evicted");
    let held = peer.row(FIRST).await;
    assert_eq!(held["residency"], "warm", "{held}");
    assert_eq!(held["run"]["id"], old_run);
    assert_eq!(held["run"]["state"], "waiting", "{held}");
    let held_attachment = peer.attach(FIRST).await;
    assert!(
        held_attachment["snapshot"]["presentation"]
            .as_array()
            .unwrap()
            .contains(&detail)
    );

    let since = peer.frames.len();
    peer.action(&detail, "close", json!({})).await;
    peer.idle(since, FIRST, &old_run).await;
    peer.detach(FIRST, &held_attachment).await;
    fixture.apply_eviction_pressure(&mut peer).await;
    let evicted = peer.row(FIRST).await;
    assert_eq!(evicted["residency"], "evicted", "{evicted}");

    let restored = peer.attach(FIRST).await;
    let snap = &restored["snapshot"];
    assert_eq!(snap["residency"], "warm");
    assert!(
        snap["presentation"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["hint"]["id"] != "felan.tasks")
    );
    let since_restore = peer.frames.len();
    let (monitor_run, initial) = peer.open_tasks().await;
    assert_tasks(&initial, 1, &["Original task"]);
    let (_, mut editor) = peer.open_tasks().await;
    assert_ne!(editor["id"], initial["id"]);
    let mut monitor = initial.clone();
    for (revision, title, titles) in [
        (2, "Added task", &["Added task", "Original task"][..]),
        (
            3,
            "Last task",
            &["Added task", "Last task", "Original task"][..],
        ),
    ] {
        let since = peer.frames.len();
        peer.action(&editor, "create", json!({"title":title})).await;
        let detail = peer
            .task_view(since, |view| view["kind"] == "document")
            .await;
        monitor = peer
            .task_view(since, |view| view["id"] == monitor["id"])
            .await;
        assert_tasks(&monitor, revision, titles);
        let since = peer.frames.len();
        peer.action(&detail, "back", json!({})).await;
        editor = peer
            .task_view(since, |view| {
                view["kind"] == "view" && view["id"] != monitor["id"]
            })
            .await;
    }
    peer.action(&editor, "close", json!({})).await;
    let since = peer.frames.len();
    peer.action(&monitor, "close", json!({})).await;
    peer.idle(since, FIRST, &monitor_run).await;

    let view_revisions: Vec<_> = peer.frames[since_restore..]
        .iter()
        .filter(|frame| is_task_frame(frame))
        .map(|frame| &frame["change"]["presentation"])
        .filter(|view| view["id"] == initial["id"])
        .map(|view| view["revision"].as_u64().unwrap())
        .collect();
    let start = initial["revision"].as_u64().unwrap();
    assert_eq!(
        view_revisions,
        [start, start + 1, start + 2],
        "{threads} threads"
    );
    let mut last = snap["revision"].as_u64().unwrap();
    for frame in peer.frames[since_restore..]
        .iter()
        .filter(|frame| frame["session"] == FIRST)
    {
        if let Some(rev) = frame["rev"].as_u64() {
            assert!(rev > last, "session revision {rev} after {last}: {frame}");
            last = rev;
        }
    }
    fixture.stop().await;
}

struct ModelRequest {
    socket: BufReader<TcpStream>,
    body: Value,
}

impl ModelRequest {
    async fn accept(listener: &TcpListener) -> Self {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        assert_eq!(line, "POST /v1/chat/completions HTTP/1.1\r\n");
        let mut length: Option<usize> = None;
        loop {
            line.clear();
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = Some(value.trim().parse().unwrap());
            }
        }
        let mut body = vec![0; length.unwrap()];
        socket.read_exact(&mut body).await.unwrap();
        let body = felan_json::parse(std::str::from_utf8(&body).unwrap()).unwrap();
        Self { socket, body }
    }

    fn has_message(&self, role: &str, text: &str) -> bool {
        self.body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == role && felan_json::to_string(&message["content"]).contains(text)
            })
    }

    async fn answer(mut self, delta: Value, finish: &str) {
        let chunk = |delta, finish| {
            json!({"id":"fixture","object":"chat.completion.chunk","created":1,
            "model":MODEL,"choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
        };
        let body = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            felan_json::to_string(&chunk(delta, Value::Null)),
            felan_json::to_string(&chunk(json!({}), json!(finish))),
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        self.socket
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn same_project_memory_run_finishes_during_other_roots_eviction() {
    let one = timeout(LIMIT, memory_run_across_eviction(1))
        .await
        .expect("memory case timed out with one thread");
    let four = timeout(LIMIT, memory_run_across_eviction(4))
        .await
        .expect("memory case timed out with four threads");
    assert_eq!(one, four);
}

async fn memory_run_across_eviction(threads: usize) -> Value {
    let models = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", models.local_addr().unwrap());
    let (fixture, mut peer) = Fixture::start(threads, "@felan-ai/ext-memory", &url).await;
    // These are the first two loaded roots. The second takes an unused worker when there are four.
    let first = peer.attach(FIRST).await;
    let second = peer.attach(SECOND).await;
    assert_eq!(first["snapshot"]["cwd"], second["snapshot"]["cwd"]);

    for (i, root) in [FIRST, SECOND, SECOND, SECOND, SECOND]
        .into_iter()
        .enumerate()
    {
        let since = peer.frames.len();
        let text = format!("Checkpoint {i} for the blue notebook");
        let prompt = peer.call("prompt", Some(root), json!({"text":text})).await;
        let request = ModelRequest::accept(&models).await;
        assert!(
            request.has_message("user", &text),
            "unexpected request: {}",
            request.body
        );
        request
            .answer(
                json!({"role":"assistant","content":"The fixture uses the blue notebook."}),
                "stop",
            )
            .await;
        peer.idle(since, root, &prompt["runId"]).await;
    }

    let request = ModelRequest::accept(&models).await;
    assert!(
        request.has_message("user", "Process the staged memory input now."),
        "unexpected request: {}",
        request.body
    );
    let project = fixture.memory_project(&first["snapshot"]["cwd"]);
    let run_path = fs::read_dir(project.join("runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("manifest.json");
    let started = read_json(&run_path);
    assert_eq!(started["status"], "started");
    assert!(
        started["checkpoints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|checkpoint| checkpoint["sessionId"] == FIRST),
        "{started}"
    );
    let siblings = peer
        .call("sessions.list", None, json!({"root": SECOND}))
        .await;
    assert!(
        siblings["entries"].as_array().unwrap().iter().any(|entry| {
            entry["session"] == started["sessionId"]
                && entry["parent"] == SECOND
                && entry["residency"] == "warm"
        }),
        "dream worker is not under the surviving root: {siblings}"
    );
    assert!(
        started["checkpoints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|checkpoint| checkpoint["sessionId"] == SECOND),
        "{started}"
    );

    peer.detach(FIRST, &first).await;
    fixture.apply_eviction_pressure(&mut peer).await;
    assert_eq!(peer.row(FIRST).await["residency"], "evicted");
    let survivor = peer.row(SECOND).await;
    assert_eq!(survivor["residency"], "warm");
    assert_eq!(survivor["run"]["state"], "idle");
    assert_eq!(read_json(&run_path)["status"], "started");

    let processing = peer
        .wait(0, "survivor memory processing status", |frame| {
            frame["session"] == SECOND
                && frame["change"]["presentation"]["key"] == "memory"
                && frame["change"]["presentation"]["fallback"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Memory: processing"))
        })
        .await;
    let status_id = &processing["change"]["presentation"]["id"];
    let since = peer.frames.len();
    let args = felan_json::to_string(&json!({"path":".memory/summary.md","content":SUMMARY}));
    request.answer(json!({"role":"assistant","tool_calls":[{"index":0,"id":"call_summary","type":"function",
        "function":{"name":"write","arguments":args}}]}), "tool_calls").await;
    ModelRequest::accept(&models)
        .await
        .answer(
            json!({"role":"assistant","content":"Memory updated."}),
            "stop",
        )
        .await;

    peer.wait(since, "survivor memory status to clear", |frame| {
        frame["session"] == SECOND
            && frame["change"]["type"] == "presentation.removed"
            && frame["change"]["id"] == *status_id
    })
    .await;
    let finished = read_json(&run_path);
    assert_eq!(finished["status"], "completed", "{finished}");
    let summary = fs::read_to_string(project.join("current/summary.md")).unwrap();
    assert_eq!(summary, SUMMARY);
    let state = read_json(&project.join("state.json"));
    assert_eq!(state["pending"], json!({}), "{state}");
    assert!(
        state["processed"][FIRST].is_object() && state["processed"][SECOND].is_object(),
        "{state}"
    );
    assert_eq!(peer.row(FIRST).await["residency"], "evicted");
    let reopened = peer.attach(FIRST).await;
    assert_eq!(reopened["snapshot"]["residency"], "warm");
    assert_eq!(reopened["snapshot"]["title"], "First fixture root");
    let stayed = peer.row(SECOND).await;
    assert_eq!(stayed["run"], survivor["run"]);
    assert_eq!(stayed["title"], survivor["title"]);
    fixture.stop().await;
    json!({"memoryRun":finished["status"],"summary":summary,"otherRun":stayed["run"]["state"],
        "reopened":reopened["snapshot"]["residency"]})
}
