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
