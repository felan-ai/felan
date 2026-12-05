use std::path::{Path, PathBuf};

use felan_client::{DaemonTarget, LaunchCommand, ResolvedDaemonTarget, SessionClientOptions};
use felan_protocol::ClientKind;

use crate::{DAEMON_ENTRY_ARG, config};

pub fn daemon_target(runtime: Option<&Path>) -> Result<DaemonTarget, String> {
    if let Some(path) = runtime.filter(|p| p.is_absolute()) {
        return felan_client::application::client_daemon_target(path).map_err(|e| e.message);
    }
    if runtime.is_none()
        && let Some(path) = std::env::var_os(felan_client::application::TRIAL_HOME_ENV)
    {
        return Ok(DaemonTarget::trial(path));
    }
    Err("Production targets are not available in this build. Use --daemon-runtime with a private directory under /tmp.".into())
}

pub fn launch_command(target: &DaemonTarget) -> Result<LaunchCommand, String> {
    let resolved = ResolvedDaemonTarget::resolve(target.clone()).map_err(|e| e.message)?;
    if !target.is_trial() {
        isolated_environment(resolved.agent_dir())?;
        if let Some(program) = std::env::var_os("FELAN_DAEMON_COMMAND")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && executable(p))
        {
            return Ok(LaunchCommand::new(program));
        }
    }
    let mut command = LaunchCommand::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command.args.push(DAEMON_ENTRY_ARG.into());
    Ok(command)
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use nix::unistd::{AccessFlags, access};
        path.is_file() && access(path, AccessFlags::X_OK).is_ok()
    }
    #[cfg(not(unix))]
    path.is_file()
}

pub fn client_options(target: DaemonTarget, kind: ClientKind) -> SessionClientOptions {
    let mut options = SessionClientOptions::new(target, config::version(), kind);
    options.expected_daemon_version = Some(config::daemon_version().into());
    options
}

pub(crate) fn isolated_environment(agent: &Path) -> Result<PathBuf, String> {
    let invalid = || {
        "Felan requires an isolated runtime, home and agent directory inside a temporary fixture."
            .to_owned()
    };
    let tmp = Path::new("/tmp").canonicalize().map_err(|_| invalid())?;
    let canonical = |path: &Path| path.canonicalize().map_err(|_| invalid());
    let agent = canonical(agent)?;
    let first = agent
        .strip_prefix(&tmp)
        .ok()
        .and_then(|p| p.components().next())
        .ok_or_else(invalid)?;
    let fixture = tmp.join(first);
    if agent == fixture || !agent.is_dir() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fixture.symlink_metadata().map_err(|_| invalid())?;
        if !meta.is_dir()
            || meta.mode() & 0o077 != 0
            || meta.uid() != nix::unistd::getuid().as_raw()
        {
            return Err(invalid());
        }
        if fixture
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(format!("felan-{}-daemon-v1", meta.uid())))
        {
            return Err(invalid());
        }
    }
    for key in ["HOME", "FELAN_AGENT_DIR"] {
        let path = std::env::var_os(key).ok_or_else(invalid)?;
        let path = canonical(Path::new(&path))?;
        if !path.starts_with(&fixture)
            || !path.is_dir()
            || (key == "FELAN_AGENT_DIR" && path != agent)
        {
            return Err(invalid());
        }
    }
    Ok(agent)
}

pub(crate) fn shell_quote(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./~:@".contains(&b))
    {
        arg.into()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

pub(crate) fn accepted(value: &serde_json::Value) -> felan_client::Result<&serde_json::Value> {
    if value["outcome"] == "accepted" {
        return Ok(&value["result"]);
    }
    Err(felan_client::Error::new(
        value["error"]["code"].as_str().unwrap_or("unavailable"),
        value["error"]["message"]
            .as_str()
            .unwrap_or("Daemon operation failed."),
    ))
}
