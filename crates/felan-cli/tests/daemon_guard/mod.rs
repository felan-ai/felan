use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(crate) struct DetachedDaemon {
    directory: PathBuf,
    prefix: String,
}

impl DetachedDaemon {
    pub(crate) fn new(directory: &Path, program: &Path, args: &[OsString]) -> Self {
        let program = program.canonicalize().unwrap();
        let mut prefix = program.to_str().unwrap().to_owned();
        for arg in args {
            prefix.push(' ');
            prefix.push_str(arg.to_str().unwrap());
        }
        prefix.push(' ');
        Self {
            directory: directory.into(),
            prefix,
        }
    }

    fn pids(&self) -> io::Result<Vec<u32>> {
        let output = Command::new("/bin/ps")
            .args(["-axww", "-o", "pid=,state=,command="])
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other("could not list test processes"));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
                let (state, rest) = rest.trim_start().split_once(char::is_whitespace)?;
                if state.starts_with('Z') {
                    return None;
                }
                let arguments = rest.trim_start().strip_prefix(&self.prefix)?;
                let target = felan_json::parse(arguments.split_ascii_whitespace().next()?).ok()?;
                if matches!(target["kind"].as_str(), Some("trial" | "isolated"))
                    && target["directory"].as_str().map(Path::new) == Some(self.directory.as_path())
                {
                    return pid.parse().ok();
                }
                None
            })
            .collect())
    }

    fn stop(&self) -> io::Result<()> {
        for signal in ["-TERM", "-KILL"] {
            let pids = self.pids()?;
            if pids.is_empty() {
                return Ok(());
            }
            for pid in pids {
                if self.pids()?.contains(&pid) {
                    Command::new("/bin/kill")
                        .args([signal, &pid.to_string()])
                        .stderr(Stdio::null())
                        .status()?;
                }
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if self.pids()?.is_empty() {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
        Err(io::Error::other(format!(
            "test daemon for {} is still running: {:?}",
            self.directory.display(),
            self.pids()?
        )))
    }
}

impl Drop for DetachedDaemon {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            if thread::panicking() {
                eprintln!("{error}");
            } else {
                panic!("{error}");
            }
        }
    }
}
