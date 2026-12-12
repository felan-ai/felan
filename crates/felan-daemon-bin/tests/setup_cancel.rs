#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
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

struct Client {
    stream: BufReader<UnixStream>,
    sent: u64,
}
impl Client {
    fn accepted(&mut self, op: &str, params: Value) -> Value {
        self.sent += 1;
        let id = format!("01940000-0000-7000-8000-{:012x}", self.sent);
        let mut frame = json!({"v":1,"id":id,"op":op,"params":params}).to_string();
        frame.push('\n');
        self.stream.get_mut().write_all(frame.as_bytes()).unwrap();
        loop {
            let mut line = String::new();
            assert_ne!(self.stream.read_line(&mut line).unwrap(), 0, "{op}: closed");
            let reply: Value = serde_json::from_str(&line).unwrap();
            if reply["re"] == id.as_str() {
                assert_eq!(reply["outcome"], "accepted", "{op}: {reply}");
                return reply["result"].clone();
            }
        }
    }
}

fn wait_for<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < deadline, "Timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn running(pid: &str) -> bool {
    let state = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&state.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

fn private_dir(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn cancelling_a_setup_job_leaves_the_shared_installer_until_daemon_drain() {
    let tmp = tempfile::Builder::new()
        .prefix("felan-setup-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let rt = root.join("rt");
    let bin = root.join("bin");
    for path in [&root, &rt, &rt.join("agent"), &root.join("home"), &bin] {
        private_dir(path);
    }
    for name in ["claude", "agy"] {
        let path = bin.join(name);
        fs::write(&path, "#!/bin/sh\nexit 127\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let pid_file = root.join("python.pid");
    let python = bin.join("python3");
    fs::write(
        &python,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'Python 3.12.0'; exit 0; fi\necho $$ > '{}'\nexec /bin/sleep 120\n",
            pid_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&python, fs::Permissions::from_mode(0o700)).unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_felan-daemon"))
        .env_clear()
        .env("FELAN_DEPENDENCY_INSTALLS", "ask")
        .env("HOME", root.join("home"))
        .env("TMPDIR", &root)
        .env("FELAN_AGENT_DIR", rt.join("agent"))
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .current_dir(&root)
        .arg(
            json!({"kind":"isolated","directory":rt,"namespaceId":"test","storeRoots":[rt]})
                .to_string(),
        )
        .arg("--foreground")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut daemon = Daemon(child);
    let stdout = daemon.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(BufReader::new(stdout).lines().next().transpose());
    });
    let ready = rx.recv_timeout(LIMIT).unwrap().unwrap().unwrap();
    assert!(ready.ends_with(": ready"), "{ready}");

    let stream = UnixStream::connect(rt.join("runtime/ipc.sock")).unwrap();
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    let mut client = Client {
        stream: BufReader::new(stream),
        sent: 0,
    };
    let hello = client.accepted(
        "hello",
        json!({
            "clientVersion": "fixture",
            "protocol": 1,
            "kind": "headless",
            "interactionKinds": ["form"],
            "target": {"kind":"isolated","runtimeDir":rt.join("runtime"),"fixtureRoot":rt},
        }),
    );
    let job = client.accepted(
        "host.setup.start",
        json!({"kind":"dependencies","choices":[{"id":"markitdown","action":"install"}]}),
    )["id"]
        .clone();
    let pid = wait_for("the fake python3 to start", || {
        fs::read_to_string(&pid_file)
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|pid| !pid.is_empty())
    });
    assert!(running(&pid));
    let view = client.accepted("host.setup.read", json!({"jobId":job}));
    assert_eq!(view["state"], "running", "{view}");
    assert_eq!(
        view["message"],
        "MarkItDown: Creating the managed MarkItDown environment..."
    );

    client.accepted("host.setup.cancel", json!({"jobId":job}));
    let view = wait_for("the job to end", || {
        let view = client.accepted("host.setup.read", json!({"jobId":job}));
        (!matches!(view["state"].as_str(), Some("running" | "cancelling"))).then_some(view)
    });
    assert_eq!(view["state"], "cancelled", "{view}");
    assert_eq!(view["message"], "Setup cancelled.");
    assert!(running(&pid));
    let status = client.accepted("host.setup.status", json!({}));
    assert!(
        status["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == "markitdown" && row["installing"] == true)
    );
    client.accepted(
        "host.stop",
        json!({"expected":hello["identity"], "mode":"drain"}),
    );
    let exit = wait_for("the daemon to exit", || daemon.0.try_wait().unwrap());
    assert!(exit.success(), "{exit}");
    assert!(!rt.join("runtime/ipc.sock").exists());
    wait_for("the fake python3 to stop", || {
        (!running(&pid)).then_some(())
    });
    assert!(!rt.join("agent/markitdown/venv").exists());
}
