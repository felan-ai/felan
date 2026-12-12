fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    // Claude Code starts this program as the stdio end of the tool bridge.
    if let Some(code) = felan_ext_claude_code::claude_code_mcp_entry(first.as_deref(), &mut args) {
        return code;
    }
    felan_daemon_bin::daemon_entry(first.into_iter().chain(args).collect())
}
