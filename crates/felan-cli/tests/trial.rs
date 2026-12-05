#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};

use felan_client::application::TRIAL_HOME_ENV;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

const EXE: &str = env!("CARGO_BIN_EXE_felan");
const DEADLINE: Duration = Duration::from_secs(30);

struct Environment {
    root: TempDir,
    home: PathBuf,
    cwd: PathBuf,
    trial: PathBuf,
    sentinel: PathBuf,
}

impl Environment {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("t1-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = root.path().canonicalize().unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let home = path.join("home");
        let cwd = path.join("work");
        let trial = path.join("trial");
        let sentinel = home.join(".felan");
        fs::create_dir(&cwd).unwrap();
        fs::create_dir_all(&sentinel).unwrap();
        fs::write(sentinel.join("sentinel"), b"production test sentinel").unwrap();
        fs::set_permissions(&sentinel, fs::Permissions::from_mode(0o000)).unwrap();
        Self {
            root,
            home,
            cwd,
            trial,
            sentinel,
        }
    }

    fn command(&self, trial: &Path) -> Command {
        let mut command = Command::new(EXE);
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("TMPDIR", self.root.path())
            .env("PI_OFFLINE", "1")
            .env("FELAN_DAEMON_FIXTURE_HOST_IO", "1")
            .env(TRIAL_HOME_ENV, trial)
            .current_dir(&self.cwd);
        command
    }

    fn assert_refused(&self, path: &Path, message: &str) {
        let daemon = felan_json::to_string(&json!({"kind":"trial","directory":path}));
        for args in [
            vec!["daemon", "status"],
            vec![felan_cli::DAEMON_ENTRY_ARG, &daemon],
        ] {
            let result = self.command(path).args(args).output().unwrap();
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(
                !result.status.success() && stderr.contains(message),
                "{path:?}: {result:?}"
            );
        }
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.sentinel, fs::Permissions::from_mode(0o700));
    }
}

struct StopDaemon(Command);
impl Drop for StopDaemon {
    fn drop(&mut self) {
        let _ = self.0.output();
    }
}

fn assert_success(result: &Output) -> String {
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout.clone()).unwrap()
}

fn status(command: &mut Command) -> Value {
    let output = assert_success(&command.args(["status", "--json"]).output().unwrap());
    felan_json::parse(&output).unwrap()
}

#[test]
fn client_and_daemon_refuse_production_paths_and_unsafe_trial_homes() {
    let env = Environment::new();
    env.assert_refused(Path::new("relative"), "must be an absolute path");
    let message = "cannot use or contain a production .felan directory";
    for path in [&env.home, &env.sentinel, &env.sentinel.join("inside")] {
        env.assert_refused(path, message);
    }
    let alias = env.cwd.join("alias");
    symlink(&env.sentinel, &alias).unwrap();
    env.assert_refused(&alias, message);
    env.assert_refused(&alias.join("inside"), message);
    let runtime = Path::new("/tmp").join(format!("felan-{}-daemon-v1", nix::unistd::getuid()));
    for path in [&runtime, &runtime.join("inside")] {
        env.assert_refused(
            path,
            "cannot use or contain the production daemon coordinator",
        );
    }
    let runtime_alias = env.cwd.join("runtime-alias");
    symlink(&runtime, &runtime_alias).unwrap();
    env.assert_refused(
        &runtime_alias,
        "cannot use or contain the production daemon coordinator",
    );
    for mode in [0o720, 0o702] {
        fs::create_dir_all(&env.trial).unwrap();
        fs::set_permissions(&env.trial, fs::Permissions::from_mode(mode)).unwrap();
        env.assert_refused(&env.trial, "not writable by group or others");
    }
    let link = env.trial.join("runtime");
    fs::set_permissions(&env.trial, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&runtime, &link).unwrap();
    env.assert_refused(&env.trial, "non-symlink");
    fs::remove_file(link).unwrap();
    let settings = env.trial.join("settings.json");
    symlink(env.sentinel.join("settings.json"), &settings).unwrap();
    env.assert_refused(&env.trial, message);
    assert!(!env.trial.join("runtime").exists());
}

#[test]
fn a_symlinked_production_home_is_protected_at_its_canonical_location() {
    let env = Environment::new();
    let destination = env.cwd.join("production-data");
    fs::set_permissions(&env.sentinel, fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(&env.sentinel, &destination).unwrap();
    symlink(&destination, &env.sentinel).unwrap();
    for path in [&destination, &destination.join("sessions"), &env.cwd] {
        env.assert_refused(path, "cannot use or contain a production .felan directory");
    }
}

#[test]
fn daemon_requires_the_explicit_trial_home_to_match() {
    let env = Environment::new();
    let target = felan_json::to_string(&json!({"kind":"trial","directory":env.trial}));
    let mut command = env.command(&env.cwd);
    command.args([felan_cli::DAEMON_ENTRY_ARG, &target]);
    let wrong = command.output().unwrap();
    assert!(
        !wrong.status.success()
            && String::from_utf8_lossy(&wrong.stderr)
                .contains("differs from FELAN_RUST_TRIAL_HOME"),
        "{wrong:?}"
    );
    let missing = command.env_remove(TRIAL_HOME_ENV).output().unwrap();
    assert!(
        !missing.status.success()
            && String::from_utf8_lossy(&missing.stderr).contains("require FELAN_RUST_TRIAL_HOME"),
        "{missing:?}"
    );
    assert!(!env.trial.exists());
}

#[test]
fn explicit_fixture_target_takes_precedence_over_the_trial_variable() {
    let env = Environment::new();
    let runtime = env.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(runtime.join("agent")).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    let command = || {
        let mut command = env.command(Path::new("relative"));
        command
            .env("FELAN_AGENT_DIR", runtime.join("agent"))
            .arg("daemon");
        command
    };
    let text = runtime.to_str().unwrap();
    let mut cleanup = command();
    cleanup.args(["stop", "--force", "--daemon-runtime", text]);
    let _stop = StopDaemon(cleanup);
    assert_success(
        &command()
            .args(["start", "--daemon-runtime", text])
            .output()
            .unwrap(),
    );
    let result = command()
        .args(["stop", "--daemon-runtime", text])
        .output()
        .unwrap();
    assert_success(&result);
    assert!(!env.trial.exists());
    assert!(!runtime.join("runtime/ipc.sock").exists());
}

#[test]
fn daemon_creates_a_missing_trial_home_with_private_permissions() {
    let env = Environment::new();
    let command = || {
        let mut cmd = env.command(&env.trial);
        cmd.arg("daemon");
        cmd
    };
    let mut cleanup = command();
    cleanup.args(["stop", "--force"]);
    let _stop = StopDaemon(cleanup);
    assert_success(&command().arg("start").output().unwrap());
    assert_eq!(env.trial.metadata().unwrap().mode() & 0o777, 0o700);
    assert_eq!(status(&mut command())["running"], true);
    assert_success(&command().arg("stop").output().unwrap());
}

#[test]
fn login_opens_the_trial_setup_menu_without_a_provider_account() {
    let env = Environment::new();
    let mut cleanup = env.command(&env.trial);
    cleanup.args(["daemon", "stop", "--force"]);
    let _stop = StopDaemon(cleanup);
    let login = env.command(&env.trial).arg("login").output().unwrap();
    assert_eq!(login.status.code(), Some(1), "{login:?}");
    let menu = String::from_utf8_lossy(&login.stdout);
    assert!(
        menu.contains("Select authentication method:")
            && menu.contains("Authentication cancelled."),
        "{login:?}"
    );
    assert_eq!(
        status(env.command(&env.trial).arg("daemon"))["running"],
        true
    );
}

async fn scripted_turns(listener: TcpListener) {
    for reply in ["trial scripted reply one", "trial scripted reply two"] {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert_eq!(line, "POST /v1/chat/completions HTTP/1.1\r\n");
        let mut length = 0;
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        stream.read_exact(&mut body).await.unwrap();
        let input = felan_json::parse(std::str::from_utf8(&body).unwrap()).unwrap();
        assert_eq!(input["model"], "script");
        let chunk = |delta: Value, finish: Value| {
            felan_json::to_string(
                &json!({"id":"trial", "object":"chat.completion.chunk", "created":0, "model":"script",
                "choices":[{"index":0,"delta":delta,"finish_reason":finish}]}),
            )
        };
        let body = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            chunk(json!({"role":"assistant","content":reply}), Value::Null),
            chunk(json!({}), json!("stop"))
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn trial_starts_detaches_reattaches_and_stops_without_reading_production() {
    let env = Environment::new();
    let command = || {
        let mut command = env.command(&env.trial);
        command
            .env("FELAN_AGENT_DIR", &env.sentinel)
            .env("FELAN_DAEMON_COMMAND", "/usr/bin/false");
        command
    };
    let mut cleanup = command();
    cleanup.args(["daemon", "stop", "--force"]);
    let _stop = StopDaemon(cleanup);
    let sentinel_before = env.sentinel.symlink_metadata().unwrap();
    if !nix::unistd::getuid().is_root() {
        assert_eq!(
            fs::read_dir(&env.sentinel).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }
    fs::create_dir(&env.trial).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    let models = json!({"providers": {"fixture": {
        "baseUrl": format!("http://{endpoint}/v1"), "api": "openai-completions", "apiKey": "fixture-key", "models": [{
            "id": "script", "name": "Script", "reasoning": false, "input": ["text"], "contextWindow": 128000, "maxTokens": 4096,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}
        }]
    }}});
    fs::write(
        env.trial.join("models.json"),
        felan_json::to_string(&models),
    )
    .unwrap();
    fs::write(
        env.trial.join("settings.json"),
        felan_json::to_string(&json!({"builtinExtensions":{"sessionTitle":false}})),
    )
    .unwrap();
    let scripted = tokio::spawn(tokio::time::timeout(DEADLINE, scripted_turns(listener)));
    let headless = |args: &[&str]| {
        let mut command = tokio::process::Command::from(command());
        command
            .kill_on_drop(true)
            .args(["--mode", "text", "--model", "fixture/script"])
            .args(args);
        async move {
            tokio::time::timeout(DEADLINE, command.output())
                .await
                .unwrap()
                .unwrap()
        }
    };
    let check_reply = |output: Output, expected: &str| {
        let text = assert_success(&output);
        assert!(text.contains(expected), "{output:?}");
    };
    check_reply(
        headless(&["first prompt"]).await,
        "trial scripted reply one",
    );
    assert_eq!(
        status(command().arg("daemon"))["endpoint"],
        env.trial.join("runtime/ipc.sock").to_str().unwrap()
    );
    check_reply(
        headless(&["--continue", "second prompt"]).await,
        "trial scripted reply two",
    );
    scripted.await.unwrap().unwrap();
    assert_success(&command().args(["daemon", "stop"]).output().unwrap());
    assert_eq!(status(command().arg("daemon"))["running"], false);
    assert!(!env.trial.join("runtime/ipc.sock").exists());
    assert!(env.trial.join("storage/agent").is_dir());
    let transcripts = fs::read_dir(env.trial.join("sessions"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect::<Vec<_>>();
    assert_eq!(transcripts.len(), 1);
    let transcript = fs::read_to_string(&transcripts[0]).unwrap();
    assert_eq!(
        felan_json::parse(transcript.lines().next().unwrap()).unwrap()["cwd"],
        env.cwd.to_str().unwrap()
    );
    assert!(transcript.contains("first prompt") && transcript.contains("second prompt"));
    let savings = assert_success(
        &command()
            .args(["savings", "--format", "json"])
            .output()
            .unwrap(),
    );
    assert!(felan_json::parse(&savings).is_ok(), "{savings}");
    let sentinel_after = env.sentinel.symlink_metadata().unwrap();
    assert_eq!(
        (
            sentinel_after.ino(),
            sentinel_after.mode(),
            sentinel_after.mtime(),
            sentinel_after.mtime_nsec()
        ),
        (
            sentinel_before.ino(),
            sentinel_before.mode(),
            sentinel_before.mtime(),
            sentinel_before.mtime_nsec()
        )
    );
    fs::set_permissions(&env.sentinel, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(fs::read_dir(&env.sentinel).unwrap().count(), 1);
    assert_eq!(
        fs::read(env.sentinel.join("sentinel")).unwrap(),
        b"production test sentinel"
    );
}
