// ADR-027: FELAN_DAEMON_FIXTURE_HOST_IO replaces OS-level host I/O for every target the binary
// accepts except a production target, which ignores the variable (`fixture_host_io` in
// src/lib.rs, with its test). Without the feature `production-target` the binary refuses a
// production target. With it the binary accepts one on Linux only, for the store check in a
// container, so this refusal holds on every other system in both builds.
#[cfg(any(not(feature = "production-target"), not(target_os = "linux")))]
#[test]
fn rejects_production_before_accessing_a_runtime() {
    let root = tempfile::Builder::new()
        .prefix("c4b-refusal-")
        .tempdir_in("/tmp")
        .unwrap();
    let runtime = root.path().join("rt");
    let home = root.path().join("home");
    let agent = runtime.join("agent");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir_all(&agent).unwrap();
    let target = format!(
        r#"{{"kind":"production","agentDir":"{}","storeRoots":[]}}"#,
        agent.display()
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_felan-daemon"))
        .env_clear()
        .env("FELAN_DEPENDENCY_INSTALLS", "deny")
        .env("HOME", home)
        .env("FELAN_AGENT_DIR", agent)
        .env("TMPDIR", root.path())
        .args([&target, "--foreground"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!runtime.join("runtime").exists());
    assert!(!root.path().join("coordinator").exists());
}

#[cfg(feature = "production-target")]
#[test]
fn parses_only_the_original_production_target_fields() {
    use felan_daemon::target::{DaemonTarget, TargetKind};
    use serde_json::json;

    let valid = json!({"kind":"production","agentDir":"/synthetic/agent","storeRoots":["/synthetic/extra"]});
    let target = DaemonTarget::parse(&valid).unwrap();
    assert_eq!(target.kind, TargetKind::Production);
    assert_eq!(target.namespace_id, "production");
    assert_eq!(target.directory, std::path::Path::new("/synthetic/agent"));
    assert_eq!(
        target.store_roots.unwrap(),
        [std::path::PathBuf::from("/synthetic/extra")]
    );
    for (fields, message) in [
        (
            json!({"kind":"production","agentDir":"/synthetic/agent"}),
            "Production targets require an explicit store-root array.",
        ),
        (
            json!({"kind":"production","agentDir":"/synthetic/agent","storeRoots":[1]}),
            "Store roots must be an array of absolute paths.",
        ),
        (
            json!({"kind":"production","directory":"/synthetic/agent","storeRoots":[]}),
            "Invalid daemon target fields.",
        ),
    ] {
        let error = DaemonTarget::parse(&fields).unwrap_err();
        assert_eq!(error.code, "invalid_target");
        assert_eq!(error.message, message);
    }
}

#[cfg(unix)]
#[test]
fn copied_binary_loads_agent_environment_and_embedded_host_configuration() {
    use std::{
        fs,
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
        sync::mpsc,
        time::Duration,
    };
    struct Daemon(Child);
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let tmp = tempfile::Builder::new()
        .prefix("felan-host-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let rt = root.join("rt");
    let exe = root.join("felan-daemon");
    fs::create_dir(root.join("home")).unwrap();
    fs::create_dir_all(rt.join("agent")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    for path in [&root, &rt, &rt.join("agent"), &root.join("home")] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(
        rt.join("agent/.env"),
        format!("FELAN_AGENT_DIR='{}'\n", rt.join("agent").display()),
    )
    .unwrap();
    fs::copy(env!("CARGO_BIN_EXE_felan-daemon"), &exe).unwrap();
    #[cfg(target_os = "macos")]
    let mut command = {
        let cwd = std::env::current_dir().unwrap();
        let checkout = cwd.ancestors().nth(3).unwrap();
        let mut c = Command::new("/usr/bin/sandbox-exec");
        c.arg("-p")
            .arg(format!(
                "(version 1)(allow default)(deny file-read* file-write* (subpath {:?}))",
                checkout
            ))
            .arg(exe);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = Command::new(exe);
    let child = command
        .env_clear()
        .env("FELAN_DEPENDENCY_INSTALLS", "deny")
        .env("HOME", root.join("home"))
        .env("TMPDIR", &root)
        .env("FELAN_AGENT_DIR", root.join("home"))
        .current_dir(&root)
        .arg(format!(
            r#"{{"kind":"isolated","directory":"{}","namespaceId":"test","storeRoots":["{}"]}}"#,
            rt.display(),
            rt.display()
        ))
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
    let ready = rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(ready.ends_with(": ready"), "{ready}");
    assert!(rt.join("runtime/ipc.sock").exists());
    assert!(
        Command::new("/bin/kill")
            .args(["-TERM", &daemon.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = daemon.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Copied daemon did not stop"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
