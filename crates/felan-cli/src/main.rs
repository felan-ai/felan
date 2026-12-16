use felan_ext_claude_code::claude_code_mcp_entry;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    #[cfg(unix)]
    let first = if first.as_deref() == Some(felan_cli::voice_launcher::OWNER_ENTRY_ARG) {
        if let Err(error) = nix::unistd::setsid() {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
        args.next()
    } else {
        first
    };
    if first.as_deref() == Some(felan_cli::DAEMON_ENTRY_ARG) {
        return felan_daemon_bin::daemon_entry(args.collect());
    }
    if let Some(code) = felan_cli::voice_helpers::entry(first.as_deref()) {
        return code;
    }
    // Claude Code starts this program as the stdio end of the tool bridge.
    if let Some(code) = claude_code_mcp_entry(first.as_deref(), &mut args) {
        return code;
    }
    let args = first.into_iter().chain(args).collect::<Vec<_>>();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    ExitCode::from(runtime.block_on(felan_cli::run_cli(&args)))
}
