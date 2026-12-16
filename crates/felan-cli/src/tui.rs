#[cfg(unix)]
const RESTART_DAEMON_ENV: &str = "FELAN_RESTART_DAEMON";

#[cfg(unix)]
pub async fn run(options: crate::TuiOptions) -> Result<u8, String> {
    use std::{io::IsTerminal, os::unix::process::CommandExt, rc::Rc};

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
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let probe_target = target.launch_arg().map_err(|error| error.message)?;
    let native_launch = launch
        .args
        .first()
        .is_some_and(|arg| arg == crate::DAEMON_ENTRY_ARG);
    if let Some(raw) = std::env::var_os(RESTART_DAEMON_ENV) {
        launch.replacing = Some(
            raw.to_str()
                .and_then(|raw| felan_json::parse(raw).ok())
                .and_then(|json| serde_json::from_value::<DaemonIdentity>(json).ok())
                .ok_or("Invalid daemon restart handoff.")?,
        );
    }
    let mut settings = crate::client_options(target, ClientKind::Tui);
    if native_launch && let Ok(build) = crate::build_identity::installed_build(&probe_target) {
        settings.expected_composition = Some(felan_client::ExpectedComposition {
            manager_package: build.composition.manager_package,
            manager_version: build.composition.manager_version,
            provider_digest: build.composition.provider_digest,
        });
    }
    settings.interaction_kinds = TERMINAL_INTERACTION_KINDS.to_vec();
    settings.capabilities = felan_client::ui::GENERIC_UI_CAPABILITIES.to_vec();
    settings.launch = Some(launch);
    let voice = Some(felan_tui::VoiceOptions {
        target: felan_voice_runtime::endpoint::ControlTarget::new(
            config_root
                .as_ref()
                .ok_or("Voice needs the client's configuration root.")?,
            crate::build_identity::voice_build(&probe_target)?,
        ),
        launcher: std::sync::Arc::new(crate::voice_launcher::VoiceLauncher {
            runtime: options.daemon_runtime.clone(),
        }),
    });
    let client = SessionClient::new(settings).map_err(|error| error.message)?;
    let result = run_daemon_terminal(
        client,
        TerminalOptions {
            voice,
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
            installed_build: Some(Rc::new({
                let executable = executable.clone();
                move || {
                    let executable = executable.clone();
                    let target = probe_target.clone();
                    Box::pin(
                        async move { crate::build_identity::probe(&executable, &target).await },
                    )
                }
            })),
            ..Default::default()
        },
    )
    .await?;
    if result.relaunch.is_some() {
        return Err(
            relaunch_command(&executable, &options.restart_args, &result)?
                .exec()
                .to_string(),
        );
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

#[cfg(unix)]
fn relaunch_command(
    executable: &std::path::Path,
    args: &[String],
    result: &felan_tui::TerminalExit,
) -> Result<std::process::Command, String> {
    let mut command = std::process::Command::new(executable);
    command
        .args(args)
        .env_remove(RESTART_DAEMON_ENV)
        .current_dir(&result.cwd);
    if let Some(felan_tui::TerminalRelaunch::ReplaceDaemon(identity)) = &result.relaunch {
        command.env(
            RESTART_DAEMON_ENV,
            felan_json::serialize(identity).map_err(|error| error.to_string())?,
        );
    }
    if let Some(session) = &result.session {
        command.args(["--session", session]);
    }
    Ok(command)
}

#[cfg(all(test, unix))]
mod tests {
    use super::{RESTART_DAEMON_ENV, relaunch_command};
    use felan_tui::{TerminalExit, TerminalRelaunch};
    use std::{ffi::OsStr, path::Path};

    #[test]
    fn client_only_handoff_resumes_without_replacing_daemon() {
        let mut result = TerminalExit {
            session: Some("selected-session".into()),
            cwd: "/tmp/work".into(),
            relaunch: Some(TerminalRelaunch::ClientOnly),
            ..Default::default()
        };
        let args = vec!["--daemon-runtime".into(), "/tmp/fixture/rt".into()];
        let command = relaunch_command(Path::new("/tmp/fixture/felan"), &args, &result).unwrap();
        assert_eq!(command.get_current_dir(), Some(Path::new("/tmp/work")));
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--daemon-runtime",
                "/tmp/fixture/rt",
                "--session",
                "selected-session"
            ]
        );
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == OsStr::new(RESTART_DAEMON_ENV) && value.is_none())
        );
        let identity = felan_protocol::DaemonIdentity {
            namespace_id: "fixture".into(),
            instance_id: "00000000-0000-4000-8000-000000000001".into(),
            agent_dir: "/tmp/fixture/rt/agent".into(),
            root_set: vec!["/tmp/fixture/rt".into()],
        };
        let expected = felan_json::serialize(&identity).unwrap();
        result.relaunch = Some(TerminalRelaunch::ReplaceDaemon(identity));
        let command = relaunch_command(Path::new("/tmp/fixture/felan"), &args, &result).unwrap();
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == OsStr::new(RESTART_DAEMON_ENV)
                    && value == Some(OsStr::new(&expected)))
        );
    }
}

#[cfg(not(unix))]
pub async fn run(_options: crate::TuiOptions) -> Result<u8, String> {
    Err("The TUI is not available in this build.".into())
}
