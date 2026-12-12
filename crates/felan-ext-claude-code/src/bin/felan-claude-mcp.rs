use std::{io, path::PathBuf};

fn main() -> io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("An MCP socket path is required"))?;
    felan_ext_claude_code::run_claude_code_mcp_stdio(&path)
}
