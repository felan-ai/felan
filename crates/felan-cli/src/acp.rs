use std::{io::IsTerminal, sync::Arc};

use felan_acp::{LoginError, LoginOptions, ServeOptions, login, serve};
use tokio::io::BufReader;
use tokio_util::sync::CancellationToken;

use crate::{AcpOptions, config, daemon_target, launch_command};

pub(crate) async fn run(options: AcpOptions) -> Result<u8, String> {
    let target = daemon_target(options.daemon_runtime.as_deref())?;
    let launch = Some(launch_command(&target)?);
    let Some(runtime) = options.daemon_runtime else {
        unreachable!("daemon_target accepts only an explicit runtime directory");
    };
    let shutdown = CancellationToken::new();
    let signal_shutdown = shutdown.clone();
    let signals = tokio::spawn(async move {
        let code = stop_signal().await;
        signal_shutdown.cancel();
        code
    });
    let input = BufReader::new(tokio::io::stdin());
    let output = tokio::io::stdout();
    let code = if options.login {
        let result = login(
            LoginOptions {
                runtime_path: runtime,
                tty: std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
                client_version: config::version().into(),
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
        let mut serve_options = ServeOptions::new(runtime, config::version());
        serve_options.expected_daemon_version = Some(config::daemon_version().into());
        serve_options.launch = launch;
        serve_options.shutdown = shutdown;
        serve_options.write_diagnostic = Some(Arc::new(|message| eprintln!("{message}")));
        serve(serve_options, input, output)
            .await
            .map_err(|error| error.to_string())?;
        0
    };
    if signals.is_finished() {
        return signals
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string());
    }
    signals.abort();
    Ok(code)
}

async fn stop_signal() -> std::io::Result<u8> {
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
