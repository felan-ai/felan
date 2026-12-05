use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{DaemonTarget, Error, Result, control::shell_quote};

pub const TRIAL_HOME_ENV: &str = "FELAN_RUST_TRIAL_HOME";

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
