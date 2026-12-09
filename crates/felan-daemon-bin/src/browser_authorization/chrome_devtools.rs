use super::check_environment;
use felan_ext_browser::attachment::Connection;
use futures::future::BoxFuture;
use nix::{fcntl::OFlag, sys::stat::Mode};
use serde_json::Value;
use std::{
    fs::{File, canonicalize, symlink_metadata},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const MAX_ACTIVE_PORT_BYTES: usize = 4096;
const MAX_LOCAL_STATE_BYTES: usize = 2 * 1024 * 1024;
const CHROME: &str = "Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const BROWSER_PATH: &str = "/devtools/browser";
const OWNERSHIP_UNVERIFIED: &str = "Chrome process ownership could not be verified.";

pub(super) enum Preflight {
    Ready(u64, Connection),
    Disabled(u64, PathBuf),
    Unavailable(&'static str),
}

pub(super) type RunCommand<'a> = dyn Fn(&str, &[&str], &CancellationToken) -> BoxFuture<'static, Result<String, ()>>
    + Send
    + Sync
    + 'a;

pub(super) struct Discovery<'a> {
    pub os: &'a str,
    pub uid: Option<u32>,
    pub home: &'a Path,
    pub environment_keys: &'a [std::ffi::OsString],
    pub run: Option<&'a RunCommand<'a>>,
}

pub(super) async fn inspect(
    signal: &CancellationToken,
    input: Discovery<'_>,
) -> Result<Preflight, ()> {
    check_cancelled(signal)?;
    let Some(uid) = input.uid.filter(|_| input.os == "darwin") else {
        return Ok(Preflight::Unavailable(
            "Existing-Chrome ownership verification is currently available only on macOS.",
        ));
    };
    if check_environment(input.environment_keys).is_err() {
        return Ok(Preflight::Unavailable(
            "Existing-Chrome access is unavailable with inherited agent-browser configuration. Start Felan without those overrides.",
        ));
    }
    let Some(run) = input.run else {
        return Ok(Preflight::Unavailable(
            "This host cannot verify ownership of local Chrome.",
        ));
    };
    match inspect_local(signal, input.home, uid, run).await {
        Ok(result) => Ok(result),
        Err(()) => {
            check_cancelled(signal)?;
            Ok(Preflight::Unavailable(
                "Chrome debugging readiness could not be verified. No connection was attempted.",
            ))
        }
    }
}

async fn inspect_local(
    signal: &CancellationToken,
    home: &Path,
    uid: u32,
    run: &RunCommand<'_>,
) -> Result<Preflight, ()> {
    use Preflight::Unavailable;
    let output = run(
        "/usr/bin/pgrep",
        &["-x", "-U", &uid.to_string(), "Google Chrome"],
        signal,
    )
    .await?;
    let pids: Vec<_> = output.split('\n').filter(|id| !id.is_empty()).collect();
    if pids.iter().any(|id| !digits(id) || id.starts_with('0')) {
        return Ok(Unavailable(OWNERSHIP_UNVERIFIED));
    }
    let list = if pids.is_empty() {
        String::new()
    } else {
        run(
            "/bin/ps",
            &["-ww", "-p", &pids.join(","), "-o", "pid=,uid=,comm="],
            signal,
        )
        .await?
    };
    let system = Path::new("/").join(CHROME);
    let personal = home.join(CHROME);
    let mut candidates = list.split('\n').filter_map(|line| {
        let (pid, rest) = word(line)?;
        let (owner, exe) = word(rest)?;
        let exe = Path::new(exe);
        (digits(pid)
            && digits(owner)
            && owner.parse() == Ok(uid)
            && (exe.as_os_str() == system.as_os_str() || exe.as_os_str() == personal.as_os_str()))
        .then_some((pid, exe))
    });
    let Some((pid, exe)) = candidates.next() else {
        return Ok(Unavailable(
            "Your regular Chrome is not running. Open it before requesting authorization.",
        ));
    };
    if candidates.next().is_some() {
        return Ok(Unavailable(
            "More than one Chrome instance was found. Keep only the intended instance available before authorizing.",
        ));
    }
    let Ok(pid @ 1..=9_007_199_254_740_991) = pid.parse::<u64>() else {
        return Ok(Unavailable(OWNERSHIP_UNVERIFIED));
    };
    let id = pid.to_string();
    let command = run("/bin/ps", &["-ww", "-p", &id, "-o", "command="], signal).await?;
    if command
        .split_whitespace()
        .any(|arg| arg.split('=').next() == Some("--user-data-dir"))
    {
        return Ok(Unavailable(
            "Custom Chrome user-data directories are not supported by this authorization flow.",
        ));
    }
    if command.split_whitespace().any(|arg| {
        matches!(
            arg.split('=').next(),
            Some("--remote-debugging-port" | "--remote-debugging-pipe")
        )
    }) {
        return Ok(Unavailable(
            "Use Chrome’s permission-based remote-debugging setting, not command-line debugging, for this authorization flow.",
        ));
    }
    let contents = exe.ancestors().nth(2).ok_or(())?;
    let plist = contents.join("Info.plist");
    let version = run(
        "/usr/bin/plutil",
        &[
            "-extract",
            "CFBundleShortVersionString",
            "raw",
            "-o",
            "-",
            plist.to_str().ok_or(())?,
        ],
        signal,
    )
    .await?;
    let parts: Vec<_> = version.trim().split('.').collect();
    if parts.len() != 4
        || !parts.iter().all(|part| digits(part))
        || parts[0].parse::<f64>().map_or(true, |major| major < 144.0)
    {
        return Ok(Unavailable(
            "Existing-browser authorization requires Chrome 144 or later.",
        ));
    }

    let home = home.to_path_buf();
    let (root, enabled) = match tokio::task::spawn_blocking(move || read_settings(&home, uid))
        .await
        .map_err(|_| ())??
    {
        Ok(settings) => settings,
        Err(reason) => return Ok(Unavailable(reason)),
    };
    let listeners = run(
        "/usr/sbin/lsof",
        &["-nP", "-a", "-p", &id, "-iTCP", "-sTCP:LISTEN", "-Fpn"],
        signal,
    )
    .await?;
    let mut owner = None;
    let mut ports = Vec::new();
    let mut has_owner = false;
    for line in listeners.split('\n') {
        if let Some(value) = line.strip_prefix('p').filter(|value| digits(value)) {
            owner = value.parse::<u64>().ok();
            has_owner |= value == id;
        }
        if owner == Some(pid)
            && let Some(value) = line
                .strip_prefix("n127.0.0.1:")
                .filter(|value| digits(value))
            && let Ok(port @ 1..) = value.parse::<u16>()
            && !ports.contains(&port)
        {
            ports.push(port);
        }
    }
    if !enabled {
        return Ok(if ports.is_empty() {
            Preflight::Disabled(pid, contents.parent().ok_or(())?.to_path_buf())
        } else {
            Unavailable(
                "Chrome settings and its running listener disagree. No settings were changed; check Chrome before authorizing again.",
            )
        });
    }
    if !has_owner || ports.is_empty() {
        return Ok(Unavailable(
            "Chrome debugging is enabled, but its loopback listener is unavailable. Leave the setting enabled; no connection was attempted.",
        ));
    }
    let hint = tokio::task::spawn_blocking(move || {
        read_private_file(&root.join("DevToolsActivePort"), MAX_ACTIVE_PORT_BYTES, uid)
    })
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    if let Some((port, path)) = hint.as_deref().and_then(parse_active_port)
        && ports.contains(&port)
    {
        check_cancelled(signal)?;
        return Ok(Preflight::Ready(pid, connection(port, path)));
    }
    let [port] = ports.as_slice() else {
        return Ok(Unavailable(
            "Chrome has multiple loopback listeners and the debugging endpoint cannot be identified safely.",
        ));
    };
    check_cancelled(signal)?;
    Ok(Preflight::Ready(
        pid,
        connection(*port, BROWSER_PATH.to_owned()),
    ))
}

fn word(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let separator = line.find(char::is_whitespace)?;
    Some((&line[..separator], line[separator..].trim_start()))
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn connection(port: u16, web_socket_path: String) -> Connection {
    Connection {
        port: port.into(),
        web_socket_path,
    }
}

fn check_cancelled(signal: &CancellationToken) -> Result<(), ()> {
    if signal.is_cancelled() {
        Err(())
    } else {
        Ok(())
    }
}

type Settings = Result<(PathBuf, bool), &'static str>;

fn read_settings(home: &Path, uid: u32) -> Result<Settings, ()> {
    let root = canonicalize(home)
        .map_err(|_| ())?
        .join("Library/Application Support/Google/Chrome");
    let metadata = symlink_metadata(&root).map_err(|_| ())?;
    if !metadata.is_dir() || metadata.uid() != uid || canonicalize(&root).map_err(|_| ())? != root {
        return Ok(Err(
            "Chrome’s default data directory ownership or location could not be verified.",
        ));
    }
    let Some(preferences) =
        read_private_file(&root.join("Local State"), MAX_LOCAL_STATE_BYTES, uid).map_err(|_| ())?
    else {
        return Ok(Err(
            "Chrome debugging settings could not be verified. Check the remote-debugging page without changing an already-enabled setting.",
        ));
    };
    let preferences = felan_json::parse(utf8(&preferences).ok_or(())?).map_err(|_| ())?;
    Ok(parse_settings(&preferences).map(|enabled| (root, enabled)))
}

fn parse_settings(state: &Value) -> Result<bool, &'static str> {
    const INVALID: &str = "Chrome debugging settings are invalid.";
    let state = state.as_object().ok_or(INVALID)?;
    let Some(devtools) = state.get("devtools") else {
        return Ok(false);
    };
    let devtools = devtools.as_object().ok_or(INVALID)?;
    let Some(debugging) = devtools.get("remote_debugging") else {
        return Ok(false);
    };
    let debugging = debugging.as_object().ok_or(INVALID)?;
    if let Some(allowed) = debugging.get("allowed")
        && !allowed.as_bool().ok_or(INVALID)?
    {
        return Err("Chrome remote debugging is disabled by policy.");
    }
    debugging
        .get("user-enabled")
        .map_or(Ok(false), |enabled| enabled.as_bool().ok_or(INVALID))
}

fn read_private_file(path: &Path, maximum: usize, uid: u32) -> io::Result<Option<Vec<u8>>> {
    let fd = match nix::fcntl::open(
        path,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(nix::errno::Errno::ENOENT) => return Ok(None),
        Err(error) => return Err(io::Error::from_raw_os_error(error as i32)),
    };
    let file = File::from(fd);
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != uid
        || metadata.nlink() != 1
        || metadata.len() > maximum as u64
    {
        return Err(io::Error::other("Chrome metadata is unsafe."));
    }
    let mut buffer = Vec::new();
    file.take(maximum as u64 + 1).read_to_end(&mut buffer)?;
    if buffer.len() > maximum {
        return Err(io::Error::other("Chrome metadata exceeds its size limit."));
    }
    Ok(Some(buffer))
}

fn utf8(content: &[u8]) -> Option<&str> {
    let value = std::str::from_utf8(content).ok()?;
    Some(value.strip_prefix('\u{feff}').unwrap_or(value))
}

fn parse_active_port(content: &[u8]) -> Option<(u16, String)> {
    let text = utf8(content)?;
    if text.len() > MAX_ACTIVE_PORT_BYTES
        || text
            .bytes()
            .any(|byte| matches!(byte, 0..=8 | 11..=12 | 14..=31 | 127))
    {
        return None;
    }
    let lines = text.replace("\r\n", "\n").replace('\r', "\n");
    let (port, path) = lines
        .strip_suffix('\n')
        .unwrap_or(&lines)
        .split_once('\n')?;
    if !digits(port) || port.starts_with('0') || port.len() > 5 || !valid_browser_path(path) {
        return None;
    }
    Some((port.parse().ok()?, path.to_owned()))
}

pub(super) fn valid_browser_path(path: &str) -> bool {
    path == BROWSER_PATH
        || path.strip_prefix("/devtools/browser/").is_some_and(|id| {
            !matches!(id, "" | "." | "..")
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

#[cfg(test)]
mod tests;
