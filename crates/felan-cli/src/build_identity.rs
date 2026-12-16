#[cfg(unix)]
use felan_client::InstalledClientBuild;

pub const ENTRY_ARG: &str = "--internal-client-build";

#[cfg(unix)]
pub fn installed_build(target: &str) -> Result<InstalledClientBuild, String> {
    felan_client::application::local_client_build(
        target,
        felan_daemon_bin::default_host(),
        &felan_daemon_bin::provider_identities(),
    )
    .map_err(|error| error.message)
}

pub fn print(args: &[String]) -> Result<u8, String> {
    #[cfg(unix)]
    if let [_, target] = args {
        let build = installed_build(target)?;
        println!(
            "{}",
            felan_json::serialize(&build).map_err(|error| error.to_string())?
        );
        return Ok(0);
    }
    Err("Invalid installed client build probe.".into())
}

#[cfg(unix)]
pub fn voice_build(target: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let build = installed_build(target)?;
    let encoded = felan_json::to_string(&serde_json::json!([
        crate::config::version(),
        build.daemon_version,
        build.composition.manager_package,
        build.composition.manager_version,
        build.composition.provider_digest,
    ]));
    let digest = Sha256::digest(encoded.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(format!("{}-{digest}-window", crate::config::version()))
}

#[cfg(unix)]
pub async fn probe(path: &std::path::Path, target: &str) -> Option<InstalledClientBuild> {
    probe_with_timeout(path, target, std::time::Duration::from_secs(5)).await
}

#[cfg(unix)]
async fn probe_with_timeout(
    path: &std::path::Path,
    target: &str,
    timeout: std::time::Duration,
) -> Option<InstalledClientBuild> {
    use std::process::Stdio;
    use tokio::{io::AsyncReadExt, process::Command};

    tokio::time::timeout(timeout, async {
        let mut child = Command::new(path)
            .args([ENTRY_ARG, target])
            .env_remove("FELAN_RESTART_DAEMON")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut output = Vec::new();
        child
            .stdout
            .take()?
            .take(16_385)
            .read_to_end(&mut output)
            .await
            .ok()?;
        if output.len() > 16_384 || !child.wait().await.ok()?.success() {
            return None;
        }
        let value = felan_json::parse(std::str::from_utf8(&output).ok()?).ok()?;
        felan_protocol::parse_named("HostCompositionSchema", &value["composition"]).ok()?;
        let build: InstalledClientBuild = serde_json::from_value(value).ok()?;
        (!build.daemon_version.is_empty() && build.daemon_version.len() <= 128).then_some(build)
    })
    .await
    .ok()
    .flatten()
}

#[cfg(all(test, unix))]
mod tests {
    use super::{installed_build, probe_with_timeout};
    use std::{fs, os::unix::fs::PermissionsExt};

    async fn probe(
        path: &std::path::Path,
        target: &str,
    ) -> Option<felan_client::InstalledClientBuild> {
        let started = std::time::Instant::now();
        let result = probe_with_timeout(path, target, std::time::Duration::from_secs(60)).await;
        if result.is_none() {
            eprintln!(
                "Probe returned no build after {:?}; executable exists: {}",
                started.elapsed(),
                path.is_file()
            );
        }
        result
    }

    fn fixture() -> (tempfile::TempDir, String) {
        let directory = tempfile::Builder::new()
            .prefix("felan-build-probe-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = directory.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(root.join("rt")).unwrap();
        fs::create_dir(root.join("rt/agent")).unwrap();
        for path in [root.join("rt"), root.join("rt/agent")] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let root = root.join("rt");
        let target = felan_json::to_string(
            &serde_json::json!({"kind":"isolated", "directory":root, "namespaceId":"build-probe", "storeRoots":[root]}),
        );
        (directory, target)
    }

    #[test]
    fn installed_metadata_read_failure_does_not_use_default() {
        let (directory, target) = fixture();
        assert!(
            installed_build(&target).is_ok(),
            "{:?}",
            installed_build(&target)
        );
        fs::write(directory.path().join("rt/agent/host.json"), "not JSON").unwrap();
        assert!(installed_build(&target).is_err());
    }

    #[tokio::test]
    async fn probe_reads_replaced_executable_and_rejects_bad_metadata() {
        let (directory, target) = fixture();
        let executable = directory.path().join("felan");
        let install = |output: &str, status: u8| {
            let replacement = directory.path().join("replacement");
            fs::write(
                &replacement,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' '{}'\nexit {status}\n",
                    output.replace('\'', "'\\''")
                ),
            )
            .unwrap();
            fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700)).unwrap();
            fs::rename(replacement, &executable).unwrap();
        };
        assert!(probe(&executable, &target).await.is_none());
        let mut build = installed_build(&target).unwrap();
        install(&felan_json::serialize(&build).unwrap(), 0);
        assert_eq!(
            probe(&executable, &target).await.unwrap().daemon_version,
            build.daemon_version
        );
        build.daemon_version = "replacement".into();
        install(&felan_json::serialize(&build).unwrap(), 0);
        assert_eq!(
            probe(&executable, &target).await.unwrap().daemon_version,
            "replacement"
        );
        for output in [
            "not JSON",
            "{}",
            r#"{"daemonVersion":"replacement"}"#,
            r#"{"daemonVersion":"replacement","composition":{}}"#,
        ] {
            install(output, 0);
            assert!(probe(&executable, &target).await.is_none(), "{output}");
        }
        install(&felan_json::serialize(&build).unwrap(), 1);
        assert!(probe(&executable, &target).await.is_none());
        install(&"x".repeat(16_385), 0);
        assert!(probe(&executable, &target).await.is_none());
    }
}
