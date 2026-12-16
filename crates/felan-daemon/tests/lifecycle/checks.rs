#[path = "host.rs"]
mod host;
use crate::{
    host_config::*, lifecycle::*, provider::*, target::LaunchArgs, test_support::isolated,
};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}
fn host_json() -> PathBuf {
    repo().join("migration/session-cases/host.m1.json")
}
fn options(dir: PathBuf) -> ServiceOptions {
    let (manager, factories) =
        local_installation(M1_EXTENSIONS.map(String::from), Default::default()).unwrap();
    ServiceOptions::new(manager, factories, dir)
}
fn node(script: &str, args: &[&Path]) -> Option<Vec<u8>> {
    let p = Command::new("node")
        .arg("--experimental-import-meta-resolve")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/lifecycle")
                .join(script),
        )
        .args(args)
        .output();
    if p.as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        eprintln!("Skipping {script}: node is unavailable.");
        return None;
    }
    let out = p.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(out.stdout)
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn launch_channels_and_signal_stop() {
    let Some(f) = isolated("lifecycle::tests::launch_channels_and_signal_stop") else {
        return;
    };
    let exe = executable();
    for mode in ["background", "bad-ack", "foreground"] {
        if node(
            "launcher.mjs",
            &[
                &exe,
                &host_json(),
                &f.input().directory,
                Path::new(mode),
                Path::new(DAEMON_VERSION),
            ],
        )
        .is_none()
        {
            return;
        }
    }
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn config_and_resolution_match_installed_manager() {
    let Some(f) = isolated("lifecycle::tests::config_and_resolution_match_installed_manager")
    else {
        return;
    };
    if !repo()
        .join("original/apps/daemon/dist/daemon/provider-loader.js")
        .exists()
    {
        eprintln!("Skipping reference comparison: built TypeScript daemon is absent.");
        return;
    }
    let dir = f.input().directory;
    let Some(bytes) = node("config_oracle.mjs", &[&repo(), &dir]) else {
        return;
    };
    let oracle = felan_json::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
    let opt = options(f.coord());
    let mut digest = None;
    let mut src_digest = None;
    for case in oracle["cases"].as_array().unwrap() {
        let agent = dir.join("agent");
        fs::write(
            agent.join("host.json"),
            felan_json::to_string(&case["input"]),
        )
        .unwrap();
        let actual: crate::Result<_> = async {
            let loaded = load_host_config(&agent, None, None)?;
            let plan = ProviderPlan::resolve(
                &loaded.config,
                &opt.manager,
                &opt.factories,
                &[RUNTIME, SESSION_RUNTIME],
            )?;
            if case["step"] == "extension" {
                let p = LoadedProviders::new(plan, host::FixtureHost::default().maintenance());
                p.create().await?;
                let s = p.services().await;
                let Service::SessionRuntime(r) = &s[SESSION_RUNTIME] else {
                    panic!("wrong contract")
                };
                let result = r.configuration(
                    &loaded
                        .config
                        .extensions()
                        .iter()
                        .map(|r| r["package"].as_str().unwrap().into())
                        .collect::<Vec<_>>(),
                );
                p.dispose().await?;
                result?;
            }
            let info = opt.manager.resolve(&loaded.config)?;
            Ok((loaded.digest, info))
        }
        .await;
        let expected = &case["result"];
        match actual {
            Ok((d, info)) => {
                assert_eq!(d, expected["digest"]);
                let mut launcher = opt.manager.clone();
                launcher.reported_config_digest =
                    ReportedDigest::new(Some(expected["configDigest"].as_str().unwrap().into()));
                assert_eq!(
                    launcher
                        .resolve(&HostConfig::parse(&case["input"]).unwrap())
                        .unwrap()
                        .config_digest,
                    expected["configDigest"]
                );
                assert_ne!(info.config_digest, expected["configDigest"]);
                assert_ne!(info.provider_digest, expected["providerDigest"]);
                if let Some(src) = &src_digest {
                    assert_eq!(
                        src == &expected["providerDigest"],
                        digest.as_ref() == Some(&info.provider_digest)
                    );
                } else {
                    src_digest = Some(expected["providerDigest"].clone());
                    digest = Some(info.provider_digest);
                }
            }
            Err(e) => {
                assert_eq!(e.code, expected["error"], "{case}");
                if e.code == "provider_unavailable" {
                    assert_eq!(
                        e.message,
                        format!(
                            "Configured provider {} is not compiled into this host.",
                            case["input"]["services"][0]["use"].as_str().unwrap()
                        )
                    );
                } else if e.code == "ERR_MODULE_NOT_FOUND" {
                    assert_eq!(
                        e.message,
                        "Extension @not-installed/extension is not compiled into this host."
                    );
                } else {
                    let mut message = expected["message"].as_str().unwrap().to_string();
                    for spec in opt
                        .manager
                        .exports
                        .keys()
                        .filter(|s| s.starts_with("@felan-ai/felan/providers/"))
                    {
                        let url = format!(
                            "file://{}/original/apps/felan/dist/providers/{}.js",
                            repo().display(),
                            spec.rsplit('/').next().unwrap()
                        );
                        message = message.replace(&url, &opt.manager.exports[spec]);
                    }
                    assert_eq!(e.message, message);
                }
            }
        }
    }
    for c in oracle["specifiers"].as_array().unwrap() {
        assert_eq!(
            valid_package_specifier(c[0].as_str().unwrap()),
            c[1].as_bool().unwrap()
        );
    }
}
#[test]
fn trusted_file_precedence() {
    let Some(f) = isolated("lifecycle::tests::trusted_file_precedence") else {
        return;
    };
    let agent = f.0.join("agent");
    fs::create_dir(&agent).unwrap();
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o700)).unwrap();
    let packaged = host_json();
    let cfg = agent.join("host.json");
    assert_eq!(
        load_host_config(&agent, None, Some(&packaged))
            .unwrap()
            .path,
        packaged
    );
    std::os::unix::fs::symlink(&packaged, &cfg).unwrap();
    assert_eq!(
        load_host_config(&agent, None, Some(&packaged))
            .unwrap()
            .path,
        cfg
    );
    assert_eq!(
        load_host_config(&agent, Some(&packaged), None)
            .unwrap()
            .path,
        packaged
    );
    fs::remove_file(&cfg).unwrap();
    fs::write(&cfg, [0xff]).unwrap();
    assert_eq!(
        load_host_config(&agent, None, Some(&packaged))
            .unwrap_err()
            .message,
        "host.json must be valid UTF-8."
    );
    fs::write(&cfg, fs::read(&packaged).unwrap()).unwrap();
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(load_host_config(&agent, None, Some(&packaged)).is_ok());
    let outside = f.0.join("external.json");
    fs::rename(&cfg, &outside).unwrap();
    assert_eq!(
        load_host_config(&agent, Some(&outside), None)
            .unwrap_err()
            .code,
        "unsafe_host_config"
    );
    std::os::unix::fs::symlink(&outside, &cfg).unwrap();
    assert_eq!(
        load_host_config(&agent, None, Some(&packaged))
            .unwrap_err()
            .code,
        "unsafe_host_config"
    );
    fs::remove_file(&cfg).unwrap();
    fs::hard_link(&outside, &cfg).unwrap();
    assert_eq!(
        load_host_config(&agent, None, Some(&packaged))
            .unwrap_err()
            .code,
        "unsafe_host_config"
    );
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn host_config_loader_matches_recorded_errors() {
    let Some(f) = isolated("lifecycle::tests::host_config_loader_matches_recorded_errors") else {
        return;
    };
    let agent = f.0.join("agent");
    fs::create_dir(&agent).unwrap();
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o700)).unwrap();
    let path = agent.join("host.json");
    let reference =
        fs::read_to_string(repo().join("migration/cli-cases/host-config-file/reference.json"))
            .unwrap();
    let reference = felan_json::parse(&reference).unwrap();
    let error = |id: &str| {
        let error = load_host_config(&agent, Some(&path), None).unwrap_err();
        let expected = &reference[id]["loader"];
        assert_eq!(error.code, expected["code"]);
        assert_eq!(
            error.message,
            expected["message"]
                .as_str()
                .unwrap()
                .replace("@fixture@", agent.to_str().unwrap())
        );
    };
    error("missing-file");
    fs::create_dir(&path).unwrap();
    error("directory");
    fs::remove_dir(&path).unwrap();
    fs::write(&path, [0xff]).unwrap();
    error("invalid-utf8");
    fs::write(&path, "{").unwrap();
    error("invalid-json");
    fs::write(&path, fs::read(host_json()).unwrap()).unwrap();
    if !nix::unistd::geteuid().is_root() {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        error("unreadable-file");
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    assert_eq!(
        load_host_config(&agent, Some(&path), None).is_ok(),
        reference["private-writable-regular-file"]["loader"]["accepted"]
    );
}

#[tokio::test]
async fn durable_hold_and_drain() {
    let Some(f) = isolated("lifecycle::tests::durable_hold_and_drain") else {
        return;
    };
    let work = Arc::new(host::FixtureHost::default());
    let args = LaunchArgs {
        target: f.input(),
        foreground: true,
        host_config: Some(host_json()),
        replacing: None,
        provider_digest: None,
        config_digest: None,
    };
    let svc = start_service(args, options(f.coord()), work.clone())
        .await
        .unwrap();
    let manage = |id: String, mode: &str| {
        svc.admission.submit(&json!({"v":1,"id":id,"op":"host.stop","params":{"expected":svc.owner.identity(),"mode":mode}}),"fixture",Some(svc.lifecycle.handler()),None).unwrap()
    };
    let id = || {
        let mut b = *uuid::Uuid::new_v4().as_bytes();
        b[..6].copy_from_slice(&now().to_be_bytes()[2..]);
        b[6] = (b[6] & 15) | 0x70;
        uuid::Uuid::from_bytes(b).to_string()
    };
    let a = id();
    let held = manage(a.clone(), "hold").await.unwrap();
    assert_eq!(held["outcome"], "accepted");
    assert_eq!(held["result"]["held"]["action"], "stop");
    assert_eq!(svc.lifecycle.state(), "draining");
    svc.lifecycle.after_response(&a, false);
    assert_eq!(svc.lifecycle.state(), "ready");
    work.activity.lock().unwrap().work = 2;
    assert_eq!(manage(id(), "hold").await.unwrap()["error"]["code"], "busy");
    assert_eq!(svc.lifecycle.state(), "ready");
    let a = id();
    assert_eq!(
        manage(a.clone(), "drain").await.unwrap()["result"]["state"],
        "draining"
    );
    assert!(!work.events.lock().unwrap().contains(&"shutdown"));
    svc.lifecycle.after_response(&a, true);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), svc.lifecycle.stopped())
            .await
            .unwrap(),
        Action::Stop
    );
    assert_eq!(svc.lifecycle.state(), "stopped");
    assert!(!svc.owner.target().endpoint().exists());
    let next = f.owner().unwrap();
    next.release().unwrap();
}

mod providers;

fn executable() -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|p| p.join("examples/lifecycle-fixture"))
        .find(|p| p.is_file())
        .expect("cargo test builds the lifecycle fixture example")
}
#[tokio::test]
async fn detached_parent_authenticates_the_endpoint() {
    let Some(f) = isolated("lifecycle::tests::detached_parent_authenticates_the_endpoint") else {
        return;
    };
    use crate::{
        ipc::connect_local_ipc, supervisor::spawn_detached, target::resolve_daemon_target,
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let target = f.input();
    let resolved = resolve_daemon_target(&target, &f.coord()).unwrap();
    let receipt = match spawn_detached(
        &target,
        &f.coord(),
        &executable(),
        Some(&host_json()),
        None,
        Duration::from_secs(10),
    )
    .await
    {
        Ok(receipt) => receipt,
        // The fixture directory is deleted with the test, so the daemon's own logs are printed here.
        Err(e) => panic!(
            "{e:?}\n{}",
            ["stdout.log", "stderr.log"]
                .map(|name| {
                    let path = resolved.runtime_directory().join(name);
                    format!(
                        "{}:\n{}",
                        path.display(),
                        fs::read_to_string(&path).unwrap_or_default()
                    )
                })
                .join("\n")
        ),
    };
    let mut c = BufReader::new(connect_local_ipc(&resolved).await.unwrap());
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    b[..6].copy_from_slice(&now().to_be_bytes()[2..]);
    b[6] = (b[6] & 15) | 0x70;
    let id = uuid::Uuid::from_bytes(b).to_string();
    let req = json!({"v":1,"id":id,"op":"host.stop","params":{"expected":receipt.identity,"mode":"drain"}});
    c.write_all(&felan_protocol::encode_frame(&req).unwrap())
        .await
        .unwrap();
    let mut line = String::new();
    c.read_line(&mut line).await.unwrap();
    let result = felan_json::parse(&line).unwrap();
    assert_eq!(result["outcome"], "accepted");
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if !resolved.endpoint().exists()
                && let Ok(owner) = f.owner()
            {
                owner.release().unwrap();
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(receipt.daemon_version, DAEMON_VERSION);
    assert_eq!(receipt.identity.namespace_id, target.namespace_id);
    let error = spawn_detached(
        &target,
        &f.coord(),
        Path::new("/usr/bin/false"),
        None,
        None,
        Duration::from_secs(10),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "launch_failed");
}
