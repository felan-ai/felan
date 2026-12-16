#![cfg(unix)]
#[path = "support/setup_oauth.rs"]
mod setup_oauth;
mod support;
use felan_daemon::{Result, ipc::*, native_ownership::*, ownership::*, target::*};
use felan_protocol::{JsonLineDecoder, encode_frame, wire};
use serde_json::json;
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Barrier},
    time::{Duration, UNIX_EPOCH},
};
use support::{REF, isolated};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
fn mkdir(p: &Path) {
    fs::DirBuilder::new().mode(0o700).create(p).unwrap();
}
#[test]
fn rejects_production_and_account_coordinator() {
    let Some(f) = isolated("rejects_production_and_account_coordinator") else {
        return;
    };
    let err = DaemonTarget::parse(&json!({"kind":"production"})).unwrap_err();
    assert!(err.message.contains("Production"));
    let tmp = Path::new("/tmp").canonicalize().unwrap();
    let account = tmp.join(format!("felan-{}-daemon-v1", account_uid().unwrap()));
    let t = f.input();
    assert!(resolve_daemon_target(&t, &account).is_err());
    assert!(
        resolve_daemon_target(
            &DaemonTarget {
                kind: Default::default(),
                directory: account.clone(),
                ..t.clone()
            },
            &f.coord()
        )
        .is_err()
    );
    let owner = f.owner().unwrap();
    assert_eq!(owner.target().coordinator(), f.coord());
    assert_ne!(owner.target().coordinator(), account);
    assert_eq!(
        owner.target().protocol_target(),
        json!({"kind":"isolated","fixtureRoot":t.directory,"runtimeDir":t.directory.join("runtime")})
    );
    assert_eq!(namespace_lock_name("test"), REF["lockName"]);
    assert_eq!(
        json!(
            owner
                .roots()
                .iter()
                .map(|p| format!("/{}", p.strip_prefix(&f.0).unwrap().display()))
                .collect::<Vec<_>>()
        ),
        REF["ownedRoots"]
    );
    let args = vec![
        felan_json::to_string(
            &json!({"kind":"isolated","directory":t.directory,"namespaceId":"test","storeRoots":[t.directory]}),
        ),
        "--replace".into(),
        felan_json::serialize(owner.identity()).unwrap(),
        "--host-config".into(),
        "abc".into(),
        "--foreground".into(),
    ];
    let launch = LaunchArgs::parse(&args).unwrap();
    assert!(launch.foreground);
    assert_eq!(launch.replacing.as_ref(), Some(owner.identity()));
    let mut dup = args;
    dup.push("--foreground".into());
    assert!(LaunchArgs::parse(&dup).is_err());
    owner.release().unwrap();
}
#[test]
fn contenders_ledger_and_dynamic_roots() {
    let Some(f) = isolated("contenders_ledger_and_dynamic_roots") else {
        return;
    };
    let mut t = f.input();
    t.store_roots = None;
    let b = Arc::new(Barrier::new(5));
    let handles = (0..5)
        .map(|_| {
            let b = b.clone();
            let t = t.clone();
            let c = f.coord();
            std::thread::spawn(move || {
                b.wait();
                DaemonOwnership::acquire(&t, &c)
            })
        })
        .collect::<Vec<_>>();
    let mut owners = vec![];
    for h in handles {
        match h.join().unwrap() {
            Ok(o) => owners.push(o),
            Err(e) => assert_eq!(e.code, REF["namespaceBusy"]),
        }
    }
    assert_eq!(owners.len(), 1);
    let owner = owners.pop().unwrap();
    let c = f.coord();
    let other = DaemonTarget {
        kind: Default::default(),
        namespace_id: "other".into(),
        directory: f.0.join("other"),
        store_roots: None,
    };
    let lock = c.join(namespace_lock_name("test"));
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o644)).unwrap();
    let second = DaemonOwnership::acquire(&other, &c).unwrap();
    let ledger = felan_json::parse(&fs::read_to_string(c.join("claims.json")).unwrap()).unwrap();
    assert!(
        ledger["claims"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["instanceId"] == owner.identity().instance_id)
    );
    second.release().unwrap();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o600)).unwrap();
    let custom = t.directory.join("sessions");
    let original = owner.identity().clone();
    assert!(owner.assert_owns_path(&custom).is_err());
    owner.own_root(&custom).unwrap();
    owner.own_root(&custom).unwrap();
    assert_eq!(&original, owner.identity());
    assert!(owner.target().root_set().contains(&custom));
    let alias = t.directory.join("alias");
    symlink(&custom, &alias).unwrap();
    assert_eq!(
        owner.assert_owns_path(&alias.join("s")).unwrap(),
        custom.join("s")
    );
    for path in [&custom, &alias, &custom.join("nested")] {
        let overlapping = DaemonTarget {
            namespace_id: "other".into(),
            store_roots: Some(vec![path.clone()]),
            ..t.clone()
        };
        assert_eq!(
            DaemonOwnership::acquire(&overlapping, &c)
                .err()
                .unwrap()
                .code,
            REF["rootConflict"]
        );
    }
    assert!(owner.own_root(&other.directory).is_err());
    let outsider = t.directory.join("escape");
    symlink(&other.directory, &outsider).unwrap();
    assert!(owner.assert_owns_path(&outsider.join("file")).is_err());
    fs::set_permissions(
        owner.target().agent_dir(),
        fs::Permissions::from_mode(0o775),
    )
    .unwrap();
    owner.release().unwrap();
    owner.release().unwrap();
    let o = DaemonOwnership::acquire(&t, &c).unwrap();
    assert_eq!(o.assert_owns_path(&custom).unwrap(), custom);
    let store_lock = fs::File::open(custom.join(".felan-store.lock")).unwrap();
    store_lock.try_lock().unwrap();
    assert_eq!(o.own_root(&custom).unwrap_err().code, REF["rootConflict"]);
    drop(store_lock);
    o.own_root(&custom).unwrap();
    o.release().unwrap();
    assert_eq!(
        felan_json::parse(&fs::read_to_string(c.join("claims.json")).unwrap()).unwrap(),
        REF["ledgerAfterRelease"]
    );
}
#[test]
fn fencing_timestamps_and_privacy() {
    let Some(f) = isolated("fencing_timestamps_and_privacy") else {
        return;
    };
    let mut t = f.input();
    t.store_roots = None;
    let c = f.coord();
    mkdir(&t.directory);
    fs::write(t.directory.join("unrelated"), "existing").unwrap();
    symlink(f.0.join("home"), t.directory.join("agent")).unwrap();
    assert!(resolve_daemon_target(&t, &c).is_err());
    fs::remove_file(t.directory.join("agent")).unwrap();
    symlink(f.0.join("home"), t.directory.join("runtime")).unwrap();
    assert!(resolve_daemon_target(&t, &c).is_err());
    fs::remove_file(t.directory.join("runtime")).unwrap();
    mkdir(&t.directory.join("runtime"));
    fs::set_permissions(
        t.directory.join("runtime"),
        fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    assert!(resolve_daemon_target(&t, &c).is_err());
    fs::set_permissions(
        t.directory.join("runtime"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    mkdir(&c);
    let lock = c.join(namespace_lock_name("test"));
    symlink(t.directory.join("unrelated"), &lock).unwrap();
    assert!(DaemonOwnership::acquire(&t, &c).is_err());
    fs::remove_file(&lock).unwrap();
    let o = DaemonOwnership::acquire(&t, &c).unwrap();
    let store = o.target().agent_dir().join(".felan-store.lock");
    let paths = [store.clone(), lock.clone(), c.join("claims.lock")];
    o.release().unwrap();
    for p in &paths {
        fs::File::open(p)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(60))
            .unwrap();
    }
    let o = DaemonOwnership::acquire(&t, &c).unwrap();
    let start = std::time::Instant::now();
    while paths.iter().any(|p| {
        p.metadata().unwrap().modified().unwrap() < UNIX_EPOCH + Duration::from_secs(86400)
    }) {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    fs::rename(&store, store.with_extension("old")).unwrap();
    fs::write(&store, "").unwrap();
    assert_eq!(o.assert_current().unwrap_err().code, REF["fenced"]);
    assert_eq!(*o.subscribe().borrow(), OwnershipStatus::Lost);
    assert_eq!(
        DaemonOwnership::acquire(&t, &c).err().unwrap().code,
        REF["namespaceBusy"]
    );
    o.release().unwrap();
    fs::remove_file(&store).unwrap();
    let o = DaemonOwnership::acquire(&t, &c).unwrap();
    fs::remove_file(&store).unwrap();
    assert_eq!(o.assert_current().unwrap_err().code, REF["fenced"]);
    o.release().unwrap();
    let o = DaemonOwnership::acquire(&t, &c).unwrap();
    fs::rename(o.target().agent_dir(), t.directory.join("old-agent")).unwrap();
    mkdir(o.target().agent_dir());
    assert_eq!(o.assert_current().unwrap_err().code, REF["fenced"]);
    o.release().unwrap();
    assert_eq!(
        fs::read(t.directory.join("unrelated")).unwrap(),
        b"existing"
    );
}
#[tokio::test]
async fn readiness_and_socket_cleanup() -> Result<()> {
    let Some(f) = isolated("readiness_and_socket_cleanup") else {
        return Ok(());
    };
    let o = f.owner()?;
    let endpoint = o.target().endpoint();
    let stale = std::os::unix::net::UnixListener::bind(endpoint)?;
    fs::set_permissions(endpoint, fs::Permissions::from_mode(0o600))?;
    drop(stale);
    let copy = o.clone();
    let server = listen_local_ipc(o.clone(), move |s| {
        let copy = copy.clone();
        async move {
            let _ = serve_readiness(&copy, "stub", s).await;
        }
    })
    .await?;
    assert_eq!(
        o.target()
            .runtime_directory()
            .metadata()?
            .permissions()
            .mode()
            & 0o777,
        REF["runtimeMode"].as_u64().unwrap() as u32
    );
    assert_eq!(
        endpoint.metadata()?.permissions().mode() & 0o777,
        REF["socketMode"].as_u64().unwrap() as u32
    );
    let wait = Duration::from_secs(2);
    let response = probe_daemon(o.target(), o.identity(), wait).await?;
    assert_eq!(response["state"], REF["ready"]);
    assert_eq!(response["identity"], json!(o.identity()));
    let mut normalized = response;
    normalized["re"] = json!("probe");
    let prefix = f.0.to_str().unwrap();
    let identity = &mut normalized["identity"];
    identity["instanceId"] = json!("instance");
    identity["agentDir"] = json!(
        identity["agentDir"]
            .as_str()
            .unwrap()
            .strip_prefix(prefix)
            .unwrap()
    );
    for r in identity["rootSet"].as_array_mut().unwrap() {
        *r = json!(r.as_str().unwrap().strip_prefix(prefix).unwrap());
    }
    assert_eq!(
        felan_json::to_string(&normalized),
        felan_json::to_string(&REF["receipt"])
    );
    assert_eq!(
        listen_local_ipc(o.clone(), |_| async {})
            .await
            .err()
            .unwrap()
            .code,
        REF["live"]
    );
    let mut forged = o.identity().clone();
    for name in ["instance", "namespace"] {
        if name == "instance" {
            forged.instance_id = "forged".into();
        } else {
            forged.namespace_id = "forged".into();
        }
        assert_eq!(
            probe_daemon(o.target(), &forged, wait)
                .await
                .unwrap_err()
                .code,
            REF["forged"]
        );
    }
    let mut peer = connect_local_ipc(o.target()).await?;
    let mut batch = vec![];
    for id in ["first", "second"] {
        batch.extend(encode_frame(
            &json!({"control":1,"id":id,"op":"host.status","params":{"expected":o.identity()}}),
        )?);
    }
    peer.write_all(&batch).await?;
    let mut replies = vec![];
    peer.read_to_end(&mut replies).await?;
    let frames = JsonLineDecoder::new().push(&replies)?;
    assert_eq!(
        json!(frames.iter().map(|f| &f["re"]).collect::<Vec<_>>()),
        REF["coalesced"]
    );
    let frame = encode_frame(&readiness_response(&o, "stub", "launch")?)?;
    for (i, data) in [
        Some(b"bad\n".to_vec()),
        Some(frame.repeat(2)),
        Some([frame, vec![b' '; 16384]].concat()),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let (mut writer, mut reader) = tokio::io::duplex(32768);
        let wait = if let Some(data) = data {
            writer.write_all(&data).await?;
            Duration::from_secs(2)
        } else {
            Duration::ZERO
        };
        assert_eq!(
            read_control_frame(&mut reader, wait)
                .await
                .unwrap_err()
                .code,
            REF["controlErrors"][i]
        );
    }
    for ack in [vec![1], vec![0], vec![1, 0], vec![]] {
        let (mut parent, child) = tokio::io::duplex(8192);
        let copy = o.clone();
        let task = tokio::spawn(async move {
            publish_readiness(&copy, "stub", child, Duration::from_secs(10)).await
        });
        let receipt = read_control_frame(&mut parent, wait).await?;
        assert_eq!(receipt, readiness_response(&o, "stub", "launch")?);
        assert_eq!(
            probe_daemon(o.target(), o.identity(), wait).await?["identity"],
            receipt["identity"]
        );
        parent.write_all(&ack).await?;
        drop(parent);
        assert_eq!(task.await.unwrap().is_ok(), ack == [1]);
    }
    server.close().await;
    assert!(!endpoint.exists());
    symlink(f.0.join("home"), endpoint)?;
    assert_eq!(
        connect_local_ipc(o.target()).await.unwrap_err().code,
        REF["unsafe"]
    );
    fs::remove_file(endpoint)?;
    let public = std::os::unix::net::UnixListener::bind(endpoint)?;
    fs::set_permissions(endpoint, fs::Permissions::from_mode(0o666))?;
    assert_eq!(
        listen_local_ipc(o.clone(), |_| async {})
            .await
            .err()
            .unwrap()
            .code,
        REF["unsafe"]
    );
    drop(public);
    o.release()
}
#[tokio::test]
async fn bounded_connections_and_fencing() -> Result<()> {
    let Some(f) = isolated("bounded_connections_and_fencing") else {
        return Ok(());
    };
    for replace in [false, true] {
        let o = f.owner()?;
        let server = listen_local_ipc(o.clone(), |mut s| async move {
            let _ = s.write_all(b"!").await;
            let _ = s.read_u8().await;
        })
        .await?;
        let mut peers = vec![];
        for _ in 0..64 {
            let mut p = connect_local_ipc(o.target()).await?;
            assert_eq!(p.read_u8().await?, b'!');
            peers.push(p);
        }
        let mut overflow = connect_local_ipc(o.target()).await?;
        assert_eq!(overflow.read(&mut [0]).await?, 0);
        peers.pop();
        let mut p = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let mut p = connect_local_ipc(o.target()).await.unwrap();
                if p.read_u8().await.is_ok() {
                    break p;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(peer_uid(&p)?, account_uid()?);
        let endpoint = o.target().endpoint();
        if replace {
            fs::rename(endpoint, endpoint.with_extension("old"))?;
            fs::write(endpoint, "replacement")?;
        } else {
            fs::remove_file(endpoint)?;
        }
        assert_eq!(o.assert_current().unwrap_err().code, REF["fenced"]);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(10), p.read(&mut [0]))
                .await
                .unwrap()?,
            0
        );
        server.close().await;
        if replace {
            assert_eq!(fs::read(endpoint)?, b"replacement");
        }
        o.release()?;
    }
    Ok(())
}
#[tokio::test]
async fn path_length_boundary() -> Result<()> {
    let Some(f) = isolated("path_length_boundary") else {
        return Ok(());
    };
    let mut t = f.input();
    let extra = SOCKET_LIMIT - f.0.join("runtime/ipc.sock").as_os_str().len() - 1;
    t.directory = f.0.join("x".repeat(extra));
    t.store_roots = None;
    let o = DaemonOwnership::acquire(&t, &f.coord())?;
    assert_eq!(o.target().endpoint().as_os_str().len(), SOCKET_LIMIT);
    let server = listen_local_ipc(o.clone(), |_| async {}).await?;
    let _p = connect_local_ipc(o.target()).await?;
    server.close().await;
    o.release()?;
    t.directory = f.0.join("x".repeat(extra + 1));
    assert_eq!(
        resolve_daemon_target(&t, &f.coord()).unwrap_err().code,
        REF["long"]
    );
    Ok(())
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn typescript_client() -> Result<()> {
    let Some(f) = isolated("typescript_client") else {
        return Ok(());
    };
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if !base
        .join("../../original/apps/daemon/dist/client.js")
        .exists()
        || Command::new("node")
            .arg("--version")
            .output()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        eprintln!("Skipping TypeScript client: node or built apps/daemon/dist/client.js missing");
        return Ok(());
    }
    let o = f.owner()?;
    let server = listen_local_ipc(o.clone(), |mut s| async move {
        let mut decoder = JsonLineDecoder::new();
        let mut buf = [0; 512];
        loop {
            let n = s.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            if let Some(v) = decoder.push(&buf[..n]).unwrap().into_iter().next() {
                let req = wire::parse_client_envelope(&v).unwrap();
                assert_eq!(req["op"], "prompt");
                let response =
                    json!({"v":1,"re":req["id"],"outcome":"accepted","result":{"runId":"run"}});
                s.write_all(&encode_frame(&response).unwrap())
                    .await
                    .unwrap();
                break;
            }
        }
    })
    .await?;
    let rt = o.target().runtime_directory().to_owned();
    let child = tokio::task::spawn_blocking(move || {
        Command::new("node")
            .arg(base.join("tests/client.mjs"))
            .arg(rt)
            .output()
    })
    .await
    .unwrap()?;
    server.close().await;
    o.release()?;
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert_eq!(
        child.stdout,
        felan_json::to_string(&REF["accepted"]).as_bytes()
    );
    Ok(())
}

#[tokio::test]
async fn local_lock_heartbeat_and_replacement() -> Result<()> {
    use felan_daemon::lock::*;
    let Some(f) = isolated("local_lock_heartbeat_and_replacement") else {
        return Ok(());
    };
    let o = f.owner()?;
    let options = || LockOptions {
        stale: Duration::from_secs(2),
        update: Some(Duration::from_secs(1)),
        realpath: false,
        ..Default::default()
    };
    for mode in ["direct", "operation", "replace"] {
        let target = o.target().agent_dir().join(mode);
        let path = target.with_extension("lock");
        fs::write(&target, "")?;
        let disturb = || {
            fs::File::open(&path)?
                .set_modified(std::time::SystemTime::now() + Duration::from_secs(5))
        };
        if mode == "operation" {
            let err = with_local_file_lock(o.target(), &target, options(), async |lock| {
                disturb()?;
                let mut lost = lock.compromised();
                lost.wait_for(|v| v.is_some()).await.unwrap();
                Ok(())
            })
            .await
            .unwrap_err();
            assert_eq!(err.code, REF["compromised"]);
            continue;
        }
        let lock = LocalFileLock::acquire(
            o.target(),
            &target,
            LockOptions {
                preserve_path_on_release: mode == "replace",
                ..options()
            },
        )
        .await?;
        assert_eq!(
            LocalFileLock::acquire(o.target(), &target, options())
                .await
                .err()
                .unwrap()
                .code,
            REF["localBusy"]
        );
        let mut signal = lock.compromised();
        let original = fs::metadata(&path)?.modified()?;
        let replacement = if mode == "replace" {
            fs::rename(&path, path.with_extension("old"))?;
            let second = LocalFileLock::acquire(
                o.target(),
                &target,
                LockOptions {
                    preserve_path_on_release: true,
                    ..options()
                },
            )
            .await?;
            second.release()?;
            fs::File::open(&path)?.set_modified(original)?;
            Some(second)
        } else {
            disturb()?;
            None
        };
        tokio::time::timeout(Duration::from_secs(10), signal.wait_for(|v| v.is_some()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lock.assert_current().unwrap_err().code, REF["compromised"]);
        lock.release()?;
        if let Some(second) = replacement {
            assert!(second.is_current()?);
            assert_eq!(fs::metadata(&path)?.modified()?, original);
        }
    }
    o.release()
}

#[test]
fn paused_owner_and_abrupt_death() -> Result<()> {
    use std::process::{Child, Stdio};
    let Some(f) = isolated("paused_owner_and_abrupt_death") else {
        return Ok(());
    };
    let marker = f.0.join("owned");
    if std::env::var_os("C3_TEST_OWNER").is_some() {
        let o = f.owner()?;
        fs::write(marker.with_extension("tmp"), &o.identity().instance_id)?;
        fs::rename(marker.with_extension("tmp"), &marker)?;
        loop {
            std::thread::park();
        }
    }
    struct OwnedChild(Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = OwnedChild(
        Command::new(std::env::current_exe()?)
            .args(["--exact", "paused_owner_and_abrupt_death"])
            .env("C3_TEST_OWNER", "1")
            .stdout(Stdio::null())
            .spawn()?,
    );
    let start = std::time::Instant::now();
    while !marker.exists() {
        assert!(child.0.try_wait()?.is_none());
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    let prev = fs::read_to_string(marker)?;
    assert!(
        Command::new("/bin/kill")
            .arg("-STOP")
            .arg(child.0.id().to_string())
            .status()?
            .success()
    );
    assert_eq!(f.owner().err().unwrap().code, REF["namespaceBusy"]);
    child.0.kill()?;
    child.0.wait()?;
    drop(child);
    let successor = f.owner()?;
    assert_ne!(successor.identity().instance_id, prev);
    drop(successor);
    let lock = f.coord().join(namespace_lock_name("test"));
    fs::remove_file(&lock)?;
    let mut other = f.input();
    other.namespace_id = "other".into();
    let o = DaemonOwnership::acquire(&other, &f.coord())?;
    assert!(!lock.exists());
    assert_ne!(o.identity().instance_id, prev);
    o.release()
}
