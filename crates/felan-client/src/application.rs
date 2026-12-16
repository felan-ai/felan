use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{DaemonTarget, Error, Result, control::shell_quote};

pub const TRIAL_HOME_ENV: &str = "FELAN_RUST_TRIAL_HOME";

#[cfg(all(unix, feature = "trial"))]
pub fn local_client_build(
    target: &str,
    default_config: &str,
    exports: &[(&str, &str)],
) -> Result<crate::InstalledClientBuild> {
    use felan_daemon::{
        host_config::{HostConfig, load_host_config},
        provider::local_installation,
    };
    let resolve = || -> felan_daemon::Result<_> {
        let args = felan_daemon::target::LaunchArgs::parse(&[target.to_owned()])?;
        if !matches!(
            args.target.kind,
            felan_daemon::target::TargetKind::Isolated | felan_daemon::target::TargetKind::Trial
        ) {
            return Err(felan_daemon::Error::new(
                "invalid_target",
                "Installed build probes require an isolated or trial target.",
            ));
        }
        let coordinator = args
            .target
            .directory
            .parent()
            .unwrap_or(Path::new("/"))
            .join("coordinator");
        let target = felan_daemon::target::resolve_daemon_target(&args.target, &coordinator)?;
        let (mut manager, _) = local_installation([], Default::default())?;
        for (specifier, identity) in exports {
            manager
                .exports
                .insert((*specifier).into(), (*identity).into());
        }
        let config = match load_host_config(target.agent_dir(), None, None) {
            Ok(loaded) => loaded.config,
            Err(error) if error.code == "host_config_missing" => {
                HostConfig::parse(&felan_json::parse(default_config).map_err(|error| {
                    felan_daemon::Error::new("invalid_host_config", error.to_string())
                })?)?
            }
            Err(error) => return Err(error),
        };
        manager.resolve(&config)
    };
    let composition = resolve().map_err(|error| Error::new(error.code, error.message))?;
    Ok(crate::InstalledClientBuild {
        daemon_version: felan_protocol::release::DAEMON_VERSION.into(),
        composition: felan_protocol::HostComposition {
            manager_package: composition.manager_package,
            manager_version: composition.manager_version,
            provider_digest: composition.provider_digest,
            config_digest: composition.config_digest,
            restart_required: None,
        },
    })
}

pub fn client_daemon_target(runtime: &Path) -> Result<DaemonTarget> {
    if cfg!(feature = "trial")
        && runtime.as_os_str().is_empty()
        && let Some(path) = std::env::var_os(TRIAL_HOME_ENV)
    {
        // ACP passes an empty path when the CLI did not receive --daemon-runtime.
        return Ok(DaemonTarget::trial(path));
    }
    let directory = absolute(runtime)?;
    let path = utf8(&directory)?;
    let hash = Sha256::digest(path.as_bytes());
    let namespace = hash[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let mut target = DaemonTarget::isolated(directory.clone(), format!("cli-{namespace}"));
    target.store_roots = Some(vec![directory]);
    Ok(target)
}

pub fn client_configuration_root(runtime: &Path) -> Result<PathBuf> {
    Ok(absolute(runtime)?.join("client"))
}

pub fn resume_command(
    session: &str,
    runtime: Option<&Path>,
    session_dir: Option<&Path>,
) -> Result<String> {
    let mut args = vec!["felan".into()];
    for (flag, value) in [
        ("--daemon-runtime", runtime),
        ("--session-dir", session_dir),
    ] {
        if let Some(value) = value.filter(|v| !v.as_os_str().is_empty()) {
            args.push(flag.into());
            args.push(shell_quote(utf8(&absolute(value)?)?));
        }
    }
    args.extend(["--session".into(), shell_quote(session)]);
    Ok(args.join(" "))
}

fn absolute(path: &Path) -> Result<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut result = PathBuf::new();
    for component in joined.components() {
        if component == Component::ParentDir {
            result.pop();
        } else {
            result.push(component);
        }
    }
    Ok(result)
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| {
        Error::new(
            "invalid_target",
            "Target paths must be bounded absolute paths without NUL.",
        )
    })
}
