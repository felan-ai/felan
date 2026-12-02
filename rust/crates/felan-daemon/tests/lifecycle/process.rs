#[cfg(unix)]
mod host;
#[cfg(unix)]
async fn start(
    args: felan_daemon::target::LaunchArgs,
) -> felan_daemon::Result<felan_daemon::lifecycle::DaemonService> {
    use felan_daemon::{
        Error,
        lifecycle::{ServiceOptions, sibling_coordinator, start_service},
        provider::{M1_EXTENSIONS, local_installation},
    };
    use std::{path::Path, sync::Arc};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let fixture = args
        .target
        .directory
        .parent()
        .ok_or_else(|| Error::new("invalid_target", "Missing fixture directory."))?;
    if !(fixture
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .starts_with("c3-")
        && std::env::var_os("HOME") == Some(fixture.join("home").into_os_string())
        && std::env::var_os("FELAN_AGENT_DIR")
            == Some(args.target.directory.join("agent").into_os_string()))
    {
        return Err(Error::new(
            "invalid_target",
            "The test process requires an isolated fixture.",
        ));
    }
    let (manager, factories) =
        local_installation(&root, M1_EXTENSIONS.map(String::from), Default::default())?;
    let coord = sibling_coordinator(&args.target.directory)?;
    start_service(
        args,
        ServiceOptions::new(manager, factories, coord),
        Arc::new(host::FixtureHost::default()),
    )
    .await
}
#[cfg(unix)]
felan_daemon::daemon_main!(start);
#[cfg(not(unix))]
fn main() {}
