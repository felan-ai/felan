use std::{
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
};

use felan_acp::{LoginError, LoginOptions, ServeOptions, login, serve};
use felan_client::LaunchCommand;
use tokio::io::BufReader;

fn main() -> ExitCode {
    match entry() {
        Ok(code) => code.into(),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn entry() -> io::Result<u8> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run());
    runtime.shutdown_background();
    result
}

async fn run() -> io::Result<u8> {
    let mut args = std::env::args_os().skip(1);
    let invalid = || io::Error::other("Usage: felan-acp acp [login] --daemon-runtime <dir>");
    if args.next().is_none_or(|arg| arg != "acp") {
        return Err(invalid());
    }
    let mut command = args.next().ok_or_else(invalid)?;
    let login_command = command == "login";
    if login_command {
        command = args.next().ok_or_else(invalid)?;
    }
    if command != "--daemon-runtime" {
        return Err(invalid());
    }
    let runtime = PathBuf::from(args.next().ok_or_else(invalid)?);
    if args.next().is_some() {
        return Err(invalid());
    }
    let client_version = version(include_str!("../../../../apps/felan/package.json"))?;
    let launch = daemon_command()?;
    let shutdown = tokio_util::sync::CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    let signals = tokio::spawn(async move {
        let code = stop_signal().await;
        signal_shutdown.cancel();
        code
    });
    let input = BufReader::new(tokio::io::stdin());
    let output = tokio::io::stdout();
    let code = if login_command {
        let result = login(
            LoginOptions {
                runtime_path: runtime,
                tty: io::stdin().is_terminal() && io::stdout().is_terminal(),
                client_version,
                launch,
                cancellation: shutdown,
                open_browser: None,
            },
            input,
            output,
        )
        .await;
        match result {
            Ok(()) => 0,
            Err(LoginError::Cancelled) => 1,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        }
    } else {
        let mut options = ServeOptions::new(runtime, client_version);
        options.expected_daemon_version = Some(version(include_str!(
            "../../../../apps/daemon/package.json"
        ))?);
        options.launch = launch;
        options.shutdown = shutdown;
        options.write_diagnostic = Some(Arc::new(|message| eprintln!("{message}")));
        serve(options, input, output).await?;
        0
    };
    if signals.is_finished() {
        return signals.await.map_err(io::Error::other)?;
    }
    signals.abort();
    Ok(code)
}

async fn stop_signal() -> io::Result<u8> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! { _ = interrupt.recv() => Ok(130), _ = terminate.recv() => Ok(143) }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await?;
        Ok(130)
    }
}

fn version(manifest: &str) -> io::Result<String> {
    felan_json::parse(manifest).map_err(io::Error::other)?["version"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("Missing application version"))
}

fn daemon_command() -> io::Result<Option<LaunchCommand>> {
    let Some(path) = std::env::var_os("FELAN_DAEMON_COMMAND").map(PathBuf::from) else {
        return Ok(None);
    };
    if !path.is_absolute() {
        return Err(io::Error::other(
            "FELAN_DAEMON_COMMAND must name an absolute executable path",
        ));
    }
    Ok(Some(LaunchCommand::new(path)))
}
