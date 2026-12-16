use std::path::{Path, PathBuf};

use crate::cli::Invocation;

const USAGE: &str = "Usage: felan voice [--background] [--call] [--focus <session-id>]";

#[derive(Debug, Default)]
pub struct Options {
    pub background: bool,
    pub call: bool,
    pub focus: Option<String>,
    pub daemon_runtime: Option<PathBuf>,
}

pub(crate) fn parse(args: &[String]) -> Result<Invocation, String> {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        return Ok(Invocation::Print(USAGE.into()));
    }
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--background" if !options.background => options.background = true,
            "--call" if !options.call => options.call = true,
            "--focus" if options.focus.is_none() => {
                options.focus = Some(
                    args.next()
                        .filter(|v| !v.is_empty() && !v.starts_with('-'))
                        .ok_or(USAGE)?
                        .clone(),
                );
            }
            "--daemon-runtime" if options.daemon_runtime.is_none() => {
                options.daemon_runtime = Some(
                    args.next()
                        .filter(|v| Path::new(v).is_absolute())
                        .ok_or(USAGE)?
                        .into(),
                );
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(Invocation::Voice(options))
}

#[cfg(unix)]
pub async fn run(options: Options) -> Result<u8, String> {
    use felan_protocol::ClientKind;
    use felan_voice_runtime::{RunVoiceOptions, endpoint::ControlTarget};
    let target = crate::daemon_target(options.daemon_runtime.as_deref())?;
    let resolved =
        felan_client::ResolvedDaemonTarget::resolve(target.clone()).map_err(|e| e.message)?;
    let mut client = crate::client_options(target.clone(), ClientKind::Headless);
    client.launch = Some(crate::launch_command(&target)?);
    let control = ControlTarget::new(
        resolved.agent_dir(),
        crate::build_identity::voice_build(&target.launch_arg().map_err(|e| e.message)?)?,
    );
    let mut run = RunVoiceOptions::new(
        control,
        client,
        crate::voice_helpers::command()?,
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .to_string_lossy(),
    );
    run.background = options.background;
    run.call = options.call && options.background;
    run.focus = options.focus.clone().filter(|_| options.background);
    let mut start = Vec::new();
    if let Some(session) = options.focus {
        start.push(felan_voice_protocol::VoiceCommand::Focus {
            session: Some(session),
        });
    }
    if options.call {
        start.push(felan_voice_protocol::VoiceCommand::CallStart);
    }
    let agent_dir = resolved.agent_dir().to_owned();
    let frontend: felan_voice_runtime::run::Frontend =
        std::sync::Arc::new(move |engine, cancel| {
            let agent_dir = agent_dir.clone();
            let start = start.clone();
            Box::pin(async move {
                felan_tui::voice_terminal::run(engine, cancel, agent_dir, start).await
            })
        });
    Ok(felan_voice_runtime::run_voice(run, Some(frontend)).await as u8)
}

#[cfg(not(unix))]
pub async fn run(_options: Options) -> Result<u8, String> {
    Err("Voice control is not available on this platform.".into())
}
