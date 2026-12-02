#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

/// Defines the executable entry point. Its argument starts the service on the new runtime.
#[cfg(unix)]
#[macro_export]
macro_rules! daemon_main {
    ($start:path) => {
        fn main() -> std::process::ExitCode {
            use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
            // Only detached launch calls this once, at process entry before the runtime or any other descriptor opens.
            fn adopt_launch_socket() -> $crate::Result<std::os::unix::net::UnixStream> {
                let error = || $crate::Error::new("launch_aborted", "Launch channel failed.");
                // stat does not allocate a descriptor. Reject EBADF before constructing an OwnedFd.
                std::fs::metadata("/dev/fd/3").map_err(|_| error())?;
                #[expect(
                    unsafe_code,
                    reason = "the detached launcher transfers its duplex socket as descriptor 3"
                )]
                // SAFETY: this is the single-threaded executable entry point. The launcher owns the other end.
                let fd = unsafe { OwnedFd::from_raw_fd(3) };
                if !$crate::supervisor::is_socket(&fd) {
                    let _ = fd.into_raw_fd();
                    return Err(error());
                }
                Ok(fd.into())
            }
            fn run() -> $crate::Result<bool> {
                let args = $crate::target::LaunchArgs::parse(
                    &std::env::args().skip(1).collect::<Vec<_>>(),
                )?;
                let channel = if args.foreground {
                    None
                } else {
                    Some(adopt_launch_socket()?)
                };
                $crate::supervisor::process_runtime()?.block_on(async move {
                    let service = $start(args).await?;
                    $crate::supervisor::run_process(service, channel).await
                })
            }
            match run() {
                Ok(true) => std::process::ExitCode::SUCCESS,
                Ok(false) => std::process::ExitCode::FAILURE,
                Err(_) => {
                    eprintln!(
                        "Felan daemon could not start. Inspect its private runtime diagnostics."
                    );
                    std::process::ExitCode::FAILURE
                }
            }
        }
    };
}
