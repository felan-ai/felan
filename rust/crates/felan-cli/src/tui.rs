#[cfg(unix)]
pub async fn run(options: crate::TuiOptions) -> Result<u8, String> {
    use std::io::IsTerminal;

    use felan_client::{
        SessionClient,
        application::{client_configuration_root, resume_command},
    };
    use felan_protocol::ClientKind;
    use felan_tui::{
        TerminalOptions, controller::TuiSessionOptions, interactions::TERMINAL_INTERACTION_KINDS,
        run_daemon_terminal,
    };

    let runtime = options.daemon_runtime.as_deref();
    let target = crate::daemon_target(runtime)?;
    let config_root = runtime
        .map(client_configuration_root)
        .transpose()
        .map_err(|error| error.message)?;
    let directory = std::env::current_dir().map_err(|error| error.to_string())?;
    let session_dir = options
        .session_dir
        .as_deref()
        .map(|path| directory.join(path));
    let mut cwd = directory.to_string_lossy().into_owned();
    let mut draft = String::new();
    let mut selected = options.session_id;
    let mut replacing = None;
    let mut first = true;
    let mut initial_message = options.initial_message;
    let mut config = options.config;
    let mut extensions = options
        .extension_paths
        .into_iter()
        .map(|path| directory.join(path).to_string_lossy().into_owned())
        .collect();
    loop {
        let mut settings = crate::client_options(target.clone(), ClientKind::Tui);
        settings.interaction_kinds = TERMINAL_INTERACTION_KINDS.to_vec();
        settings.capabilities = felan_client::ui::GENERIC_UI_CAPABILITIES.to_vec();
        let mut launch = crate::launch_command(&target)?;
        launch.replacing = replacing.take();
        settings.launch = Some(launch);
        let client = SessionClient::new(settings).map_err(|error| error.message)?;
        let result = run_daemon_terminal(
            client,
            TerminalOptions {
                session: TuiSessionOptions {
                    cwd,
                    session_id: selected,
                    session_dir: session_dir
                        .as_deref()
                        .map(|path| path.to_string_lossy().into_owned()),
                    continue_recent: first && options.continue_recent,
                    resume: first && options.resume,
                    extensions: std::mem::take(&mut extensions),
                    config: config.take(),
                },
                initial_message: initial_message.take(),
                initial_draft: draft,
                version: crate::config::version().into(),
                config_root: config_root.clone(),
                presentation: options.presentation.clone(),
                verbose: options.verbose,
            },
        )
        .await?;
        if let Some(identity) = result.relaunch {
            replacing = Some(identity);
            selected = result.session;
            cwd = result.cwd;
            draft = result.draft;
            first = false;
        } else {
            if let Some(session) = result.session
                && std::io::stdout().is_terminal()
            {
                let command = resume_command(&session, runtime, session_dir.as_deref())
                    .map_err(|error| error.message)?;
                println!("\x1b[2mTo resume this session:\x1b[22m {command}");
            }
            return Ok(0);
        }
    }
}

#[cfg(not(unix))]
pub async fn run(_options: crate::TuiOptions) -> Result<u8, String> {
    Err("The TUI is not available in this build.".into())
}
