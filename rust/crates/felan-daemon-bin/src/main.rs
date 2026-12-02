#[cfg(unix)]
async fn start(
    args: felan_daemon::target::LaunchArgs,
) -> felan_daemon::Result<felan_daemon::lifecycle::DaemonService> {
    use felan_daemon::{
        Error,
        lifecycle::{ServiceOptions, sibling_coordinator, start_service},
        provider::{M1_EXTENSIONS, local_installation},
        server::SessionServer,
    };
    use std::{path::Path, sync::Arc};
    let invalid = || {
        Error::new(
            "invalid_target",
            "The daemon requires an isolated runtime, home and agent directory inside a temporary fixture.",
        )
    };
    let tmp = Path::new("/tmp").canonicalize()?;
    let dir = args.target.directory.canonicalize()?;
    let root = dir.parent().ok_or_else(invalid)?;
    let env_path = |key| {
        std::env::var_os(key)
            .ok_or_else(invalid)
            .and_then(|p| std::fs::canonicalize(p).map_err(Into::into))
    };
    if root.parent() != Some(tmp.as_path())
        || !env_path("HOME")?.starts_with(root)
        || env_path("FELAN_AGENT_DIR")? != dir.join("agent")
        || args
            .target
            .store_roots
            .as_ref()
            .is_some_and(|roots| roots.iter().any(|r| r != &dir))
        || args
            .host_config
            .as_ref()
            .is_some_and(|p| !p.canonicalize().is_ok_and(|p| p.starts_with(root)))
    {
        return Err(invalid());
    }
    let (mut manager, factories) =
        local_installation(M1_EXTENSIONS.map(String::from), Default::default())?;
    manager.reported_digest =
        felan_daemon::host_config::ReportedDigest::new(args.provider_digest.clone());
    manager.reported_config_digest =
        felan_daemon::host_config::ReportedDigest::new(args.config_digest.clone());
    let coordinator = sibling_coordinator(&dir)?;
    let work = SessionServer::new(Arc::new(|package| match package {
        "@felan-ai/ext-ask-user" => Some(Box::new(felan_ext_ask_user::AskUserExtension::default())),
        "@felan-ai/ext-tasks" => Some(Box::new(felan_ext_tasks::TasksExtension)),
        "@felan-ai/ext-background-bash" => {
            Some(Box::new(felan_ext_background_bash::BackgroundBashExtension))
        }
        _ => None,
    }));
    start_service(
        args,
        ServiceOptions::new(manager, factories, coordinator),
        Arc::new(work),
    )
    .await
}
#[cfg(unix)]
felan_daemon::daemon_main!(start);
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
