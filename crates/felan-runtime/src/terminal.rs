use crate::{
    process::{Handle, Input, Output, decode},
    *,
};
use async_io::Async;
use filedescriptor::FileDescriptor;
use nix::{
    errno::Errno,
    sys::wait::{WaitStatus, waitpid},
    unistd::Pid,
};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) struct TerminalIo(Async<File>);
impl TerminalIo {
    pub(crate) async fn write(&self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            let n = self.0.write_with(|mut f| f.write(data)).await?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::WriteZero).into());
            }
            data = &data[n..];
        }
        Ok(())
    }
}
fn append(buffer: &[u8], output: &Output, pending: &mut Vec<u8>, start: &mut bool) {
    pending.extend_from_slice(buffer);
    let (text, tail) = decode(pending, true);
    let n = pending.len() - tail.len();
    pending.drain(..n);
    if !text.is_empty() {
        let value = if *start {
            text.strip_prefix('\u{feff}').unwrap_or(&text)
        } else {
            &text
        };
        *start = false;
        output.append(value.as_bytes())
    }
}
fn other(e: impl std::fmt::Display) -> Error {
    Error::message(e.to_string())
}
#[cfg(target_os = "linux")]
fn retain_slave(master: &dyn portable_pty::MasterPty) -> Result<File> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
    let path = master
        .tty_name()
        .filter(|p| {
            p.parent() == Some(Path::new("/dev/pts"))
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        })
        .ok_or_else(|| Error::message("PTY slave path is unavailable."))?;
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NOCTTY)
        .open(path)?;
    let m = file.metadata()?;
    if !m.file_type().is_char_device() || m.uid() != nix::unistd::getuid().as_raw() {
        return Err(Error::message("PTY slave ownership is invalid."));
    }
    Ok(file)
}
fn executable(shell: &str, cwd: &Path, env: &Environment) -> std::result::Result<PathBuf, Errno> {
    let executable = |path: PathBuf| {
        if !path.metadata().map_err(|error| io_errno(&error))?.is_file() {
            return Err(Errno::EACCES);
        }
        nix::unistd::access(&path, nix::unistd::AccessFlags::X_OK)?;
        Ok(path)
    };
    if shell.contains('/') {
        return executable(cwd.join(shell));
    }
    let path = env
        .get("PATH")
        .map(OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_else(|| OsString::from("/usr/bin:/bin"));
    let mut errno = Errno::ENOENT;
    for candidate in std::env::split_paths(&path).map(|p| cwd.join(p).join(shell)) {
        match executable(candidate) {
            Ok(program) => return Ok(program),
            Err(error) if errno != Errno::EACCES => errno = error,
            Err(_) => (),
        }
    }
    Err(errno)
}
fn io_errno(error: &io::Error) -> Errno {
    error.raw_os_error().map_or(Errno::EIO, Errno::from_raw)
}
fn failed_start(operation: &str, errno: Errno) -> Arc<dyn AgentRuntimeProcess> {
    let handle = Arc::new(Handle::new(None, None, false));
    // The Linux node-pty child prints startup errors. The macOS helper exits silently.
    if cfg!(target_os = "linux") {
        let output = format!("{operation} failed.: {}\r\n", errno.desc());
        handle.output.append(output.as_bytes());
    }
    handle.output.complete(1);
    handle
}

pub(crate) async fn start(
    sh: &str,
    args: &[String],
    cwd: &Path,
    env: &Environment,
) -> Result<Arc<dyn AgentRuntimeProcess>> {
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(other)?;
    #[cfg(target_os = "linux")]
    let guard = retain_slave(&*pair.master)?;
    let raw = pair
        .master
        .as_raw_fd()
        .ok_or_else(|| Error::message("PTY master is unavailable."))?;
    let file = FileDescriptor::dup(&raw)
        .and_then(|fd| fd.as_file())
        .map_err(other)?;
    let io = Arc::new(TerminalIo(Async::new(file)?));
    match cwd.metadata() {
        Ok(metadata) if metadata.is_dir() => (),
        Ok(_) => return Ok(failed_start("chdir(2)", Errno::ENOTDIR)),
        Err(error) => return Ok(failed_start("chdir(2)", io_errno(&error))),
    }
    let program = match executable(sh, cwd, env) {
        Ok(program) => program,
        Err(errno) => return Ok(failed_start("execvp(3)", errno)),
    };
    // portable-pty falls back to HOME when cwd disappears. Use cwd as its fallback
    // and restore the caller's HOME before env replaces itself with the shell.
    let mut cmd = CommandBuilder::new("/usr/bin/env");
    cmd.cwd(cwd);
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        cmd.env(k, v)
    }
    if std::env::var_os("TERM").is_none() {
        cmd.env("TERM", "xterm-256color")
    }
    if std::env::var_os("AGENT_BROWSER_IDLE_TIMEOUT_MS").is_none() {
        cmd.env("AGENT_BROWSER_IDLE_TIMEOUT_MS", "600000")
    }
    for (k, v) in env {
        cmd.env(k, v)
    }
    let home = env
        .get("HOME")
        .map(OsString::from)
        .or_else(|| std::env::var_os("HOME"));
    if home.is_none() {
        cmd.args(["-u", "HOME"])
    }
    if !env.contains_key("SHELL") && std::env::var_os("SHELL").is_none() {
        cmd.args(["-u", "SHELL"])
    }
    cmd.arg("--");
    if let Some(home) = home {
        let mut assignment = OsString::from("HOME=");
        assignment.push(home);
        cmd.arg(assignment)
    }
    cmd.env("HOME", cwd);
    cmd.arg(if sh.contains('=') {
        program.as_os_str()
    } else {
        sh.as_ref()
    });
    cmd.args(args);
    let mut child = pair.slave.spawn_command(cmd).map_err(other)?;
    drop(pair);
    let Some(pid) = child.process_id() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::message("PTY process ID is unavailable."));
    };
    let handle = Arc::new(Handle::new(
        Some(pid),
        Some(Input::Terminal(io.clone())),
        false,
    ));
    let finished = handle.clone();
    let output = handle.output.clone();
    let mut exited = tokio::task::spawn_blocking(move || {
        let _child = child;
        loop {
            match waitpid(Pid::from_raw(pid as i32), None) {
                Ok(WaitStatus::Exited(_, n)) => return n,
                Ok(WaitStatus::Signaled(_, s, _)) => return 128 + s as i32,
                Err(Errno::EINTR) => continue,
                Err(_) => return 1,
                _ => (),
            }
        }
    });
    tokio::spawn(async move {
        let mut buf = [0; 16384];
        let (mut pending, mut start) = (Vec::new(), true);
        let mut eof = false;
        let code = loop {
            tokio::select! {
                status = &mut exited => break status.unwrap_or(1),
                result = io.0.read_with(|mut f|f.read(&mut buf)), if !eof => match result {
                    Ok(n) if n>0 => append(&buf[..n],&output,&mut pending,&mut start),
                    _ => eof=true,
                }
            }
        };
        finished
            .reaped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        // The Linux slave must stay open until the master has consumed all queued bytes.
        while let Ok(n) = io.0.get_ref().read(&mut buf) {
            if n == 0 {
                break;
            }
            append(&buf[..n], &output, &mut pending, &mut start)
        }
        #[cfg(target_os = "linux")]
        if let Err(e) = nix::unistd::close(guard) {
            let _ = finished.slave_close_error.set(e);
        }
        drop(io);
        output.complete(code);
        finished.input.lock().await.take();
    });
    Ok(handle)
}
