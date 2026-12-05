// ADR-027: FELAN_DAEMON_FIXTURE_HOST_IO replaces OS-level host I/O for every target the binary
// accepts. That is safe only while this refusal holds. A change that accepts a production target
// must make it ignore the variable and test that.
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
        r#"{{"kind":"production","directory":"{}"}}"#,
        runtime.display()
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_felan-daemon"))
        .env_clear()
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
