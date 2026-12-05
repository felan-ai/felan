fn main() -> std::process::ExitCode {
    felan_daemon_bin::daemon_entry(std::env::args().skip(1).collect())
}
