#![cfg(unix)]

use felan_session::{SessionOptions, Sources, SystemSources, Transcript};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    process::{Child, Command},
    time::timeout,
};

const STEP_LIMIT: Duration = Duration::from_secs(30);
const FIRST: &str = "01940000-0000-7000-8000-000000000001";
const MODEL: &str = "gpt-5.4-mini";

struct Fixture {
    daemon: Child,
    _temp: tempfile::TempDir,
}

impl Fixture {
    async fn start(threads: usize) -> (Self, Peer) {
        Self::start_with_forms(threads, false).await
    }

    async fn start_with_forms(threads: usize, forms: bool) -> (Self, Peer) {
        let tmp = tempfile::Builder::new()
            .prefix("pf3m-insights-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let directory = root.join("rt");
        let agent = directory.join("agent");
        let work = root.join("work");
        for dir in [
            &directory,
            &agent,
            &work,
            &root.join("home"),
            &root.join("bin"),
        ] {
            fs::create_dir(dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let sessions = agent.join("sessions");
        fs::create_dir(&sessions).unwrap();
        seed_session(&work, &sessions, FIRST, "Insights fixture");
        write_json(
            &agent.join("models.json"),
            &json!({"providers":{"fixture":{"baseUrl":"http://127.0.0.1:1/v1","api":"openai-completions",
                "apiKey":"fixture","models":[{"id":MODEL,"name":"Fixture Mini","contextWindow":128000}]}}}),
        );
        write_json(
            &agent.join("settings.json"),
            &json!({"defaultProvider":"fixture","defaultModel":MODEL}),
        );
        let mut host = felan_json::parse(include_str!("../src/host.json")).unwrap();
        host["extensions"] = json!([{"package":"@felan-ai/ext-insights"}]);
        host["services"]
            .as_array_mut()
            .unwrap()
            .retain(|s| s["id"] != "felan.memory.scheduler");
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
                    "clientVersion":"fixture","protocol":1,"kind":"tui","interactionKinds":if forms { vec!["form"] } else { vec![] },
                    "capabilities":["ui.view","ui.document","ui.action"],
                    "target":{"kind":"isolated","runtimeDir":runtime,"fixtureRoot":directory},
                }),
            )
            .await;
        peer.identity = hello["identity"].clone();
        (Self { daemon, _temp: tmp }, peer)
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
}

#[tokio::test]
async fn insights_no_console_notice_precedes_action_reply_with_one_and_four_threads() {
    for threads in [1, 4] {
        let (fixture, mut peer) = Fixture::start(threads).await;
        peer.call("attach", Some(FIRST), json!({"expected":peer.identity}))
            .await;
        let since = peer.frames.len();
        let run = peer
            .call(
                "command.invoke",
                Some(FIRST),
                json!({"name":"insights","arguments":""}),
            )
            .await;
        let document = peer
            .wait(since, "insights document", |f| {
                f["change"]["presentation"]["hint"]["id"] == "felan.insights-report"
            })
            .await["change"]["presentation"]
            .clone();
        peer.wait(since, "idle insights command", |f| {
            f["change"]["run"]["id"] == run["runId"] && f["change"]["run"]["state"] == "idle"
        })
        .await;
        let since = peer.frames.len();
        peer.call("ui.action", Some(FIRST), json!({"elementId":document["id"],"revision":document["revision"],"actionId":"open-browser","outcome":"submit","values":{}})).await;
        let presentations: Vec<_> = peer.frames[since..]
            .iter()
            .filter_map(|f| f["change"].get("presentation"))
            .filter(|p| p["id"] == document["id"])
            .collect();
        assert_eq!(
            presentations.len(),
            2,
            "{threads} threads: action replied before publishing the local-console warning; frames: {:?}",
            &peer.frames[since..]
        );
        assert_eq!(
            presentations[1]["revision"].as_u64().unwrap(),
            document["revision"].as_u64().unwrap() + 2
        );
        let dashboard =
            felan_json::parse(presentations[1]["data"]["dashboard"].as_str().unwrap()).unwrap();
        assert_eq!(
            dashboard["notice"]["level"], "warning",
            "{threads} threads: {dashboard}"
        );
        assert!(
            dashboard["notice"]["text"]
                .as_str()
                .unwrap()
                .ends_with("needs a local console on this host."),
            "{threads} threads: {dashboard}"
        );
        fixture.stop().await;
    }
}

#[tokio::test]
async fn insights_open_form_precedes_action_reply_with_one_and_four_threads() {
    for threads in [1, 4] {
        let (fixture, mut peer) = Fixture::start_with_forms(threads, true).await;
        peer.call("attach", Some(FIRST), json!({"expected":peer.identity}))
            .await;
        let since = peer.frames.len();
        let run = peer
            .call(
                "command.invoke",
                Some(FIRST),
                json!({"name":"insights","arguments":""}),
            )
            .await;
        let mut document = peer
            .wait(since, "insights document", |f| {
                f["change"]["presentation"]["hint"]["id"] == "felan.insights-report"
            })
            .await["change"]["presentation"]
            .clone();
        peer.wait(since, "idle insights command", |f| {
            f["change"]["run"]["id"] == run["runId"] && f["change"]["run"]["state"] == "idle"
        })
        .await;
        for _ in 0..4 {
            let since = peer.frames.len();
            peer.call("ui.action", Some(FIRST), json!({"elementId":document["id"],"revision":document["revision"],"actionId":"open-browser","outcome":"submit","values":{}})).await;
            let interaction = peer.frames[since..].iter().find(|f| {
                f["interaction"]["state"] == "waiting" && f["interaction"]["scope"]["kind"] == "host"
                    && f["interaction"]["request"]["form"]["title"] == "Open insights report"
            }).unwrap_or_else(|| panic!("{threads} threads: action replied before publishing the host form; frames: {:?}", &peer.frames[since..]))["interaction"].clone();
            assert_eq!(peer.frames.last().unwrap()["outcome"], "accepted");
            let since = peer.frames.len();
            peer.call("interaction.answer", None, json!({"interactionId":interaction["id"],"answer":{"kind":"form","actionId":"cancel","outcome":"cancel","values":{}}})).await;
            let revision = document["revision"].as_u64().unwrap() + 2;
            document = peer
                .wait(since, "declined insights confirmation", |f| {
                    f["change"]["presentation"]["id"] == document["id"]
                        && f["change"]["presentation"]["revision"] == revision
                })
                .await["change"]["presentation"]
                .clone();
            let dashboard =
                felan_json::parse(document["data"]["dashboard"].as_str().unwrap()).unwrap();
            assert_eq!(
                dashboard["notice"]["text"],
                "Browser open was not confirmed. The HTML report is still saved."
            );
        }
        fixture.stop().await;
    }
}
