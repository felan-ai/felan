#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(20);

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Fixture {
    daemon: Daemon,
    root: tempfile::TempDir,
    directory: PathBuf,
    work: PathBuf,
    stdout: String,
    runtime_logs: [File; 2],
}
impl Fixture {
    fn start() -> Self {
        let root = tempfile::Builder::new()
            .prefix("felan-shutdown-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(Path::new("/tmp").canonicalize().unwrap())
            .unwrap();
        let directory = root.path().join("r");
        let agent = directory.join("agent");
        let home = root.path().join("home");
        let work = root.path().join("work");
        for path in [&directory, &agent, &home, &work] {
            fs::create_dir(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(agent.join("models.json"), felan_json::to_string(&json!({"providers": {"fixture": {
            "baseUrl": "http://127.0.0.1:1/v1", "api": "openai-completions", "apiKey": "fixture", "models": [
                {"id":"script", "name":"Script", "reasoning":false, "input":["text"], "contextWindow":128000,
                    "maxTokens":4096, "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}
            ]
        }}}))).unwrap();
        fs::write(
            agent.join("settings.json"),
            felan_json::to_string(&json!({"defaultProvider":"fixture","defaultModel":"script"})),
        )
        .unwrap();
        for name in ["models.json", "settings.json"] {
            fs::set_permissions(agent.join(name), fs::Permissions::from_mode(0o600)).unwrap();
        }
        let target = json!({"kind":"isolated","directory":directory,"namespaceId":"shutdown","storeRoots":[directory]});
        let mut daemon = Daemon(
            Command::new(env!("CARGO_BIN_EXE_felan-daemon"))
                .arg(felan_json::to_string(&target))
                .arg("--foreground")
                .env_clear()
                .env("FELAN_DEPENDENCY_INSTALLS", "deny")
                .env("HOME", home)
                .env("FELAN_AGENT_DIR", agent)
                .env("TMPDIR", root.path())
                .env("PI_OFFLINE", "1")
                .env("FELAN_DAEMON_FIXTURE_HOST_IO", "1")
                .current_dir(&work)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = daemon.0.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            let _ = tx.send(BufReader::new(stdout).read_line(&mut line).map(|_| line));
        });
        let stdout = rx.recv_timeout(LIMIT).unwrap().unwrap();
        assert!(stdout.ends_with(": ready\n"), "{stdout:?}");
        let runtime_logs = ["stdout.log", "stderr.log"]
            .map(|name| File::open(directory.join("runtime").join(name)).unwrap());
        Self {
            daemon,
            root,
            directory,
            work,
            stdout,
            runtime_logs,
        }
    }

    fn term(&mut self) {
        if self.daemon.0.try_wait().unwrap().is_none() {
            let signal = Command::new("/bin/kill")
                .args(["-TERM", &self.daemon.0.id().to_string()])
                .output()
                .unwrap();
            assert!(signal.status.success(), "{signal:?}");
        }
    }

    fn wait(&mut self, limit: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(exit) = self.daemon.0.try_wait().unwrap() {
                return Some(exit);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn stderr(&mut self) -> String {
        let mut stderr = String::new();
        self.daemon
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        stderr
    }

    fn check_graceful_term(&mut self, original: &Value) {
        self.term();
        let exit = self.wait(LIMIT).expect("daemon did not stop after SIGTERM");
        assert_eq!(json!(exit.code()), original["exit"]["code"]);
        assert!(!self.directory.join("runtime/ipc.sock").exists());
        let (_, readiness) = original["stdout"]
            .as_str()
            .unwrap()
            .split_once(": ")
            .unwrap();
        let version = felan_daemon::host_config::DAEMON_VERSION;
        assert_eq!(self.stdout, format!("Felan daemon {version}: {readiness}"));
        assert_eq!(self.stderr(), original["stderr"]);
        for (mut file, field) in self
            .runtime_logs
            .iter()
            .zip(["runtimeStdout", "runtimeStderr"])
        {
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            let rows: Vec<_> = text
                .lines()
                .map(|line| {
                    let mut row = felan_json::parse(line).unwrap_or_else(|_| json!(line));
                    if let Some(row) = row.as_object_mut() {
                        row.remove("timestamp");
                    }
                    row
                })
                .collect();
            assert_eq!(json!(rows), original[field]);
        }
    }

    fn check_lost_runtime(&mut self, original: &Value) {
        assert!(original["exit"].is_null());
        let exit = self
            .wait(LIMIT)
            .expect("daemon kept running after loss of its runtime directory");
        let stderr = self.stderr();
        assert!(
            exit.code().is_some_and(|code| code != 0),
            "{exit}: {stderr}"
        );
        assert!(
            stderr.contains("Daemon runtime directory was removed."),
            "{stderr:?}"
        );
    }
}

fn original(name: &str) -> Value {
    let recording = felan_json::parse(include_str!("shutdown/original.json")).unwrap();
    recording["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .unwrap()
        .clone()
}

#[test]
fn term_idle() {
    Fixture::start().check_graceful_term(&original("term_idle"));
}

#[test]
fn remove_runtime_idle() {
    let mut fixture = Fixture::start();
    fs::remove_dir_all(fixture.directory.join("runtime")).unwrap();
    fixture.check_lost_runtime(&original("remove_runtime_idle"));
}

#[test]
fn term_after_runtime_removal() {
    let mut fixture = Fixture::start();
    fs::remove_dir_all(fixture.directory.join("runtime")).unwrap();
    fixture.term();
    fixture.check_lost_runtime(&original("term_after_runtime_removal"));
}

#[test]
fn remove_fixture_and_coordinator_idle() {
    let mut fixture = Fixture::start();
    fs::remove_dir_all(fixture.root.path()).unwrap();
    fixture.check_lost_runtime(&original("remove_runtime_idle"));
}

#[test]
fn remove_runtime_in_two_steps_idle() {
    let mut fixture = Fixture::start();
    fs::remove_file(fixture.directory.join(".felan-store.lock")).unwrap();
    // Longer than the 25 ms between two ownership checks, so the loss is seen before the directory goes.
    thread::sleep(Duration::from_millis(500));
    fs::remove_dir_all(fixture.directory.join("runtime")).unwrap();
    fixture.check_lost_runtime(&original("remove_runtime_idle"));
}

#[test]
fn term_attached_idle() {
    let mut fixture = Fixture::start();
    let directory = &fixture.directory;
    let runtime = directory.join("runtime");
    let socket = UnixStream::connect(runtime.join("ipc.sock")).unwrap();
    socket.set_read_timeout(Some(LIMIT)).unwrap();
    let mut client = BufReader::new(socket);
    let mut sent = 0;
    let mut request = |op: &str, params: Value, session: Option<&Value>| {
        sent += 1;
        let id = format!("01940000-0000-7000-8000-{sent:012x}");
        let mut frame = json!({"v":1,"id":id,"op":op,"params":params});
        if let Some(session) = session {
            frame["session"] = session.clone();
        }
        writeln!(client.get_mut(), "{}", felan_json::to_string(&frame)).unwrap();
        loop {
            let mut line = String::new();
            assert_ne!(client.read_line(&mut line).unwrap(), 0, "{op}: closed");
            let frame = felan_json::parse(&line).unwrap();
            if frame["re"] == id {
                assert_eq!(frame["outcome"], "accepted", "{op}: {frame}");
                break frame["result"].clone();
            }
        }
    };
    let hello = request(
        "hello",
        json!({"clientVersion":"fixture","protocol":1,"kind":"headless","interactionKinds":["form"],
        "target":{"kind":"isolated","runtimeDir":runtime,"fixtureRoot":directory}}),
        None,
    );
    let created = request("sessions.create", json!({"cwd":fixture.work}), None);
    request(
        "attach",
        json!({"expected":hello["identity"]}),
        Some(&created["sessionId"]),
    );
    fixture.check_graceful_term(&original("term_attached_idle"));
    drop(client);
}
