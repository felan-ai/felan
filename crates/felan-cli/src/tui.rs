#[cfg(unix)]
const RESTART_DAEMON_ENV: &str = "FELAN_RESTART_DAEMON";

#[cfg(unix)]
pub async fn run(options: crate::TuiOptions) -> Result<u8, String> {
    use std::{io::IsTerminal, os::unix::process::CommandExt, process::Command};

    use felan_client::{
        SessionClient,
        application::{client_configuration_root, resume_command},
    };
    use felan_protocol::{ClientKind, DaemonIdentity};
    use felan_tui::{
        TerminalOptions, controller::TuiSessionOptions, interactions::TERMINAL_INTERACTION_KINDS,
        run_daemon_terminal,
    };

    let runtime = options.daemon_runtime.as_deref();
    let target = crate::daemon_target(runtime)?;
    let trial = target.is_trial();
    let config_root = if trial {
        Some(
            felan_client::ResolvedDaemonTarget::resolve(target.clone())
                .map_err(|error| error.message)?
                .agent_dir()
                .into(),
        )
    } else {
        runtime
            .map(client_configuration_root)
            .transpose()
            .map_err(|error| error.message)?
    };
    let directory = std::env::current_dir().map_err(|error| error.to_string())?;
    let session_dir = options
        .session_dir
        .as_deref()
        .map(|path| directory.join(path));
    let mut launch = crate::launch_command(&target)?;
    if let Some(raw) = std::env::var_os(RESTART_DAEMON_ENV) {
        launch.replacing = Some(
            raw.to_str()
                .and_then(|raw| felan_json::parse(raw).ok())
                .and_then(|json| serde_json::from_value::<DaemonIdentity>(json).ok())
                .ok_or("Invalid daemon restart handoff.")?,
        );
    }
    let mut settings = crate::client_options(target, ClientKind::Tui);
    settings.interaction_kinds = TERMINAL_INTERACTION_KINDS.to_vec();
    settings.capabilities = felan_client::ui::GENERIC_UI_CAPABILITIES.to_vec();
    settings.launch = Some(launch);
    let client = SessionClient::new(settings).map_err(|error| error.message)?;
    let result = run_daemon_terminal(
        client,
        TerminalOptions {
            session: TuiSessionOptions {
                cwd: directory.to_string_lossy().into_owned(),
                session_id: options.session_id,
                session_dir: session_dir
                    .as_deref()
                    .map(|path| path.to_string_lossy().into_owned()),
                continue_recent: options.continue_recent,
                resume: options.resume,
                extensions: options
                    .extension_paths
                    .into_iter()
                    .map(|path| directory.join(path).to_string_lossy().into_owned())
                    .collect(),
                config: options.config,
            },
            initial_message: options.initial_message,
            version: crate::config::version().into(),
            trial,
            config_root,
            presentation: options.presentation,
            verbose: options.verbose,
            ..Default::default()
        },
    )
    .await?;
    if let Some(identity) = result.relaunch {
        let identity = felan_json::serialize(&identity).map_err(|error| error.to_string())?;
        let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
        command
            .args(options.restart_args)
            .env(RESTART_DAEMON_ENV, identity)
            .current_dir(result.cwd);
        if let Some(session) = result.session {
            command.args(["--session", &session]);
        }
        return Err(command.exec().to_string());
    }
    if let Some(session) = result.session
        && std::io::stdout().is_terminal()
    {
        let mut command = resume_command(&session, runtime, session_dir.as_deref())
            .map_err(|error| error.message)?;
        if runtime.is_none() {
            command.replace_range(.."felan".len(), "felan-rs");
        }
        println!("\x1b[2mTo resume this session:\x1b[22m {command}");
    }
    Ok(0)
}

#[cfg(not(unix))]
pub async fn run(_options: crate::TuiOptions) -> Result<u8, String> {
    Err("The TUI is not available in this build.".into())
}
