use std::{io, path::Path};

pub const ENTRY_ARG: &str = "--internal-claude-code-mcp";

/// Forward one Claude Code MCP stdio connection to the daemon's private socket.
pub fn run_claude_code_mcp_stdio(socket: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::{net::Shutdown, os::unix::net::UnixStream};
        let mut output = UnixStream::connect(socket)?;
        let mut input = output.try_clone()?;
        std::thread::spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut input);
            let _ = input.shutdown(Shutdown::Write);
        });
        io::copy(&mut output, &mut io::stdout().lock())?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = socket;
        Err(io::Error::other(
            "Claude Code in Felan supports macOS and Linux only.",
        ))
    }
}

/// Runs the stdio end of the tool bridge when `first` is the internal mode's argument, and
/// returns its exit code. A program that Claude Code may be told to start calls this before
/// anything else: the `felan` binary and the standalone daemon both do.
pub fn claude_code_mcp_entry(
    first: Option<&str>,
    rest: &mut dyn Iterator<Item = String>,
) -> Option<std::process::ExitCode> {
    if first != Some(ENTRY_ARG) {
        return None;
    }
    let result = rest
        .next()
        .ok_or_else(|| io::Error::other("An MCP socket path is required"))
        .and_then(|path| run_claude_code_mcp_stdio(Path::new(&path)));
    Some(match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    })
}
