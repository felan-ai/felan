use felan_auth::{
    Error,
    storage::{AuthStorage, CredentialInfo},
};
use serde_json::json;
use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
};

const WAIT: Duration = Duration::from_secs(60);

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn interleaves_rust_refresh_with_real_pi_writer() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(mut pi) = Pi::start(tmp.path()) else {
        return;
    };
    let ready = pi.line().await;
    if ready.starts_with("Skipping auth lock comparison:") {
        eprintln!("{ready}");
        pi.finish().await;
        return;
    }
    assert_eq!(ready, "ready");

    let path = tmp.path().join("auth.json");
    #[cfg(unix)]
    let path = {
        let alias = tmp.path().join("alias.json");
        std::os::unix::fs::symlink(path, &alias).unwrap();
        alias
    };
    let store = Arc::new(AuthStorage::new(path));
    let (holding, held) = oneshot::channel();
    let (finish, release) = oneshot::channel();
    let refresh = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .modify("rotation", |current| async {
                    let mut current = current.unwrap();
                    assert_eq!(current["access"], "fixture-initial");
                    holding.send(()).unwrap();
                    release.await.unwrap();
                    current["access"] = json!("fixture-rust");
                    Ok(Some(current))
                })
                .await
                .unwrap()
        }
    });
    timeout(WAIT, held).await.unwrap().unwrap();

    let lock = tmp.path().join("auth.json.lock");
    let acquired_at = fs::metadata(&lock).unwrap().modified().unwrap();
    pi.send("contend");
    assert_eq!(pi.line().await, "contending");
    timeout(WAIT, async {
        while fs::metadata(&lock).unwrap().modified().unwrap() <= acquired_at {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("Rust did not heartbeat while Pi waited");
    finish.send(()).unwrap();
    timeout(WAIT, refresh).await.unwrap().unwrap();
    assert_eq!(pi.line().await, "pi-wrote");
    assert_eq!(
        store.read("rotation").await.unwrap().unwrap()["access"],
        "fixture-pi"
    );

    pi.send("hold");
    assert_eq!(pi.line().await, "pi-holding");
    let (started, waiting) = oneshot::channel();
    let writer = tokio::spawn({
        let store = store.clone();
        async move {
            started.send(()).unwrap();
            store
                .modify("other", |current| async {
                    let mut current = current.unwrap();
                    assert_eq!(current["key"], "fixture-pi");
                    current["key"] = json!("fixture-rust");
                    Ok(Some(current))
                })
                .await
                .unwrap()
        }
    });
    timeout(WAIT, waiting).await.unwrap().unwrap();
    assert!(!writer.is_finished());
    pi.send("resume-pi");
    assert_eq!(pi.line().await, "pi-released");
    timeout(WAIT, writer).await.unwrap().unwrap();
    pi.send("verify");
    assert_eq!(pi.line().await, "done");
    pi.finish().await;
    assert!(!lock.exists());
}

#[tokio::test]
async fn raw_value_noop_failure_and_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nested/path/auth.json");
    let store = AuthStorage::new(path.clone());
    assert!(!path.exists());
    let raw = json!({"type": "api_key", "key": "!fixture-not-a-command", "env": {"FIXTURE": "$UNCHANGED"}});
    store
        .modify("fixture", |_| async { Ok(Some(raw.clone())) })
        .await
        .unwrap();
    assert_eq!(store.read("fixture").await.unwrap(), Some(raw.clone()));
    assert_eq!(
        store.list().await.unwrap(),
        [CredentialInfo {
            provider_id: "fixture".into(),
            credential_type: "api_key".into(),
        }]
    );
    let original = fs::read(&path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(tmp.path().join("nested"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let expected = &raw;
    assert_eq!(
        store
            .modify("fixture", |current| async move {
                assert_eq!(current.as_ref(), Some(expected));
                Ok(None)
            })
            .await
            .unwrap(),
        Some(raw)
    );
    let error = store
        .modify("fixture", |_| async { Err(Error::msg("fixture failure")) })
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "fixture failure");
    assert_eq!(fs::read(&path).unwrap(), original);

    store.delete("fixture").await.unwrap();
    assert_eq!(store.read("fixture").await.unwrap(), None);
    assert!(store.list().await.unwrap().is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn reclaims_stale_directory_without_overwriting_a_replacement_lock() {
    use std::{future::pending, time::SystemTime};

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("auth.json");
    let lock = tmp.path().join("auth.json.lock");
    let store = Arc::new(AuthStorage::new(path));
    let key = json!({"type": "api_key", "key": "fixture-initial"});
    store
        .modify("fixture", |_| async { Ok(Some(key.clone())) })
        .await
        .unwrap();
    fs::create_dir(&lock).unwrap();
    fs::File::open(&lock)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(120))
        .unwrap();
    assert_eq!(store.read("fixture").await.unwrap(), Some(key.clone()));
    assert!(!lock.exists());

    let (holding, held) = oneshot::channel();
    let writer = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .modify("fixture", |_| async {
                    holding.send(()).unwrap();
                    pending().await
                })
                .await
        }
    });
    timeout(WAIT, held).await.unwrap().unwrap();
    writer.abort();
    assert!(writer.await.unwrap_err().is_cancelled());
    assert!(!lock.exists());

    let (holding, held) = oneshot::channel();
    let (finish, release) = oneshot::channel();
    let writer = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .modify("fixture", |_| async {
                    holding.send(()).unwrap();
                    release.await.unwrap();
                    Ok(Some(
                        json!({"type": "api_key", "key": "fixture-compromised"}),
                    ))
                })
                .await
        }
    });
    timeout(WAIT, held).await.unwrap().unwrap();
    fs::rename(&lock, tmp.path().join("moved.lock")).unwrap();
    fs::create_dir(&lock).unwrap();
    finish.send(()).unwrap();
    let error = timeout(WAIT, writer).await.unwrap().unwrap().unwrap_err();
    assert_eq!(
        error.to_string(),
        "Unable to update lock within the stale threshold"
    );
    assert!(lock.exists());
    fs::remove_dir(lock).unwrap();
    assert_eq!(store.read("fixture").await.unwrap(), Some(key));
}

struct Pi {
    child: Child,
    output: mpsc::UnboundedReceiver<io::Result<String>>,
}

impl Pi {
    fn start(root: &Path) -> Option<Self> {
        let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/lock.mjs");
        let agent_dir = root.join("agent");
        let mut command = Command::new("node");
        command.arg(helper).arg(root).current_dir(root).env_clear();
        for name in ["PATH", "SystemRoot"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let process = command
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("TMPDIR", root)
            .env("TEMP", root)
            .env("TMP", root)
            .env("FELAN_AGENT_DIR", &agent_dir)
            .env("PI_CODING_AGENT_DIR", &agent_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn();
        let mut child = match process {
            Ok(child) => child,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                eprintln!("Skipping auth lock comparison: Node is missing.");
                return None;
            }
            Err(error) => panic!("Could not start the Pi writer: {error}"),
        };
        let (send, output) = mpsc::unbounded_channel();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        Some(Self { child, output })
    }

    fn send(&mut self, line: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    async fn line(&mut self) -> String {
        timeout(WAIT, self.output.recv())
            .await
            .expect("Pi did not reply")
            .expect("Pi exited before replying")
            .unwrap()
    }

    async fn finish(&mut self) {
        self.child.stdin.take();
        let status = timeout(WAIT, async {
            loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    break status;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("Pi did not exit");
        assert!(status.success(), "Pi exited with {status}");
    }
}

impl Drop for Pi {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
