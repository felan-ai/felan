use felan_ext_claude_code::{CLAUDE_CODE_MCP_ENTRY_ARG, run_claude_code_mcp_stdio};
use std::{io, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some(felan_cli::DAEMON_ENTRY_ARG) {
        return felan_daemon_bin::daemon_entry(args.collect());
    }
    // Claude Code starts this program as the stdio end of the tool bridge.
    if first.as_deref() == Some(CLAUDE_CODE_MCP_ENTRY_ARG) {
        return match args
            .next()
            .ok_or_else(|| io::Error::other("An MCP socket path is required"))
            .and_then(|path| run_claude_code_mcp_stdio(Path::new(&path)))
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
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
