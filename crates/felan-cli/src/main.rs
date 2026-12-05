use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some(felan_cli::DAEMON_ENTRY_ARG) {
        return felan_daemon_bin::daemon_entry(args.collect());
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
