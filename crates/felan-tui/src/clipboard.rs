use std::{
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const WSLPATH_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_OUTPUT: u64 = 50 * 1024 * 1024;
const MAX_OSC52_BYTES: usize = 100_000 / 4 * 3;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Platform {
    Mac,
    Windows,
    Linux,
    Other,
}

struct Clipboard {
    platform: Platform,
    termux: bool,
    wayland: bool,
    x11: bool,
    remote: bool,
    wsl: bool,
    windows_terminal: bool,
    path: Option<PathBuf>,
    temp_dir: PathBuf,
    command_timeout: Duration,
    wslpath_timeout: Duration,
}

pub(crate) async fn copy(text: &str) -> Result<(), &'static str> {
    let platform = match std::env::consts::OS {
        "macos" => Platform::Mac,
        "windows" => Platform::Windows,
        "linux" => Platform::Linux,
        _ => Platform::Other,
    };
    Clipboard::new(platform, |key| std::env::var_os(key), std::env::temp_dir())
        .copy(text, Path::new("/proc/version"), |sequence| {
            let mut stdout = io::stdout().lock();
            stdout.write_all(sequence.as_bytes())?;
            stdout.flush()
        })
        .await
}

impl Clipboard {
    fn new(platform: Platform, env: impl Fn(&str) -> Option<OsString>, temp_dir: PathBuf) -> Self {
        let set = |key| env(key).is_some_and(|value| !value.is_empty());
        Self {
            platform,
            termux: set("TERMUX_VERSION"),
            wayland: set("WAYLAND_DISPLAY"),
            x11: set("DISPLAY"),
            remote: set("SSH_CONNECTION")
                || set("SSH_CLIENT")
                || set("MOSH_CONNECTION")
                || env("PI_CLIPBOARD_OSC52").as_deref() == Some("1".as_ref()),
            wsl: set("WSL_DISTRO_NAME") || set("WSL_INTEROP") || set("WSLENV"),
            windows_terminal: set("WT_SESSION"),
            path: env("PATH").map(PathBuf::from),
            temp_dir,
            command_timeout: COMMAND_TIMEOUT,
            wslpath_timeout: WSLPATH_TIMEOUT,
        }
    }

    async fn copy(
        &self,
        text: &str,
        kernel_version: &Path,
        mut emit: impl FnMut(&str) -> io::Result<()>,
    ) -> Result<(), &'static str> {
        let mut osc52 = || {
            text.len() <= MAX_OSC52_BYTES
                && emit(&format!("\x1b]52;c;{}\x07", STANDARD.encode(text))).is_ok()
        };
        let mut copied = false;
        for (command, args) in self.commands() {
            if self
                .run(command, args, Some(text), self.command_timeout)
                .await
                .is_some()
            {
                copied = true;
                break;
            }
        }

        let mut osc52_emitted = false;
        if !copied && self.is_wsl(kernel_version).await {
            osc52_emitted = self.windows_terminal && osc52();
            copied = osc52_emitted || self.copy_via_windows(text).await.is_some();
        }
        let headless =
            self.platform == Platform::Linux && !self.x11 && !self.wayland && !self.termux;
        if !osc52_emitted && (self.remote || (!copied && headless)) {
            copied |= osc52();
            if !copied && text.len() > MAX_OSC52_BYTES {
                return Err("Clipboard unavailable: text exceeds the OSC 52 size limit");
            }
        }

        if copied {
            Ok(())
        } else if self.termux {
            Err("Clipboard unavailable: install the Termux:API app and `termux-api` package")
        } else if self.platform == Platform::Linux && self.wayland {
            Err("Clipboard unavailable: install `wl-clipboard` (`wl-copy`) or check Wayland access")
        } else if self.platform == Platform::Linux && self.x11 {
            Err("Clipboard unavailable: install `xclip` or `xsel`, or check X11 access")
        } else {
            Err("Clipboard unavailable")
        }
    }

    fn commands(&self) -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
        let desktop = match self.platform {
            Platform::Mac => Some(("pbcopy", &[][..])),
            Platform::Windows => Some(("clip", &[][..])),
            _ => None,
        };
        let other = desktop.is_none();
        [
            desktop,
            (other && self.termux).then_some(("termux-clipboard-set", &[][..])),
            (other && self.wayland).then_some(("wl-copy", &["-t", "text/plain"][..])),
            (other && self.x11).then_some(("xclip", &["-selection", "clipboard"][..])),
            (other && self.x11).then_some(("xsel", &["--clipboard", "--input"][..])),
        ]
        .into_iter()
        .flatten()
    }

    async fn is_wsl(&self, kernel_version: &Path) -> bool {
        self.platform == Platform::Linux
            && (self.wsl
                || tokio::fs::read_to_string(kernel_version)
                    .await
                    .is_ok_and(|s| {
                        let release = s.to_ascii_lowercase();
                        release.contains("microsoft") || release.contains("wsl")
                    }))
    }

    async fn copy_via_windows(&self, text: &str) -> Option<()> {
        let mut file = tempfile::Builder::new()
            .prefix("pi-wsl-clip-")
            .suffix(".txt")
            .tempfile_in(&self.temp_dir)
            .ok()?;
        file.write_all(text.as_bytes()).ok()?;
        let path = file.path().to_str()?;
        let windows_path = self
            .run("wslpath", &["-w", path], None, self.wslpath_timeout)
            .await?;
        let windows_path = String::from_utf8_lossy(&windows_path);
        let windows_path = windows_path
            .trim_matches(|c: char| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()));
        if windows_path.is_empty() {
            return None;
        }
        let script = format!(
            "Set-Clipboard -Value ([System.IO.File]::ReadAllText('{}', [System.Text.Encoding]::UTF8))",
            windows_path.replace('\'', "''")
        );
        self.run(
            "powershell.exe",
            &["-NoProfile", "-Command", &script],
            None,
            self.command_timeout,
        )
        .await
        .map(|_| ())
    }

    async fn run(
        &self,
        program: &str,
        args: &[&str],
        input: Option<&str>,
        deadline: Duration,
    ) -> Option<Vec<u8>> {
        let mut command = Command::new(program);
        if let Some(path) = self.path.as_deref() {
            command.env("PATH", path);
        }
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        #[cfg(test)]
        let started = std::time::Instant::now();
        let mut child = command
            .args(args)
            .current_dir(Path::new("/"))
            .stdin(Stdio::piped())
            .stdout(if input.is_some() {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .inspect_err(|_error| {
                #[cfg(test)]
                eprintln!("Clipboard {program} could not start: {_error}");
            })
            .ok()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        timeout(deadline, async {
            let write = async {
                if let (Some(mut pipe), Some(text)) = (stdin, input) {
                    let _ = pipe.write_all(text.as_bytes()).await;
                }
                io::Result::Ok(())
            };
            let read = async {
                let mut bytes = Vec::new();
                if let Some(pipe) = stdout {
                    pipe.take(MAX_OUTPUT + 1).read_to_end(&mut bytes).await?;
                    if bytes.len() as u64 > MAX_OUTPUT {
                        return Err(io::Error::other("Clipboard command output too large"));
                    }
                }
                Ok(bytes)
            };
            let (status, (), output) = tokio::try_join!(child.wait(), write, read).ok()?;
            status.success().then_some(output)
        })
        .await
        .inspect_err(|_error| {
            #[cfg(test)]
            eprintln!(
                "Clipboard {program} did not finish in {:?}: {_error}",
                started.elapsed()
            );
        })
        .ok()?
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    const PROGRAMS: &[&str] = &[
        "pbcopy",
        "clip",
        "termux-clipboard-set",
        "wl-copy",
        "xclip",
        "xsel",
        "wslpath",
        "powershell.exe",
    ];
    const TEST_COMMAND: &str = r#"#!/bin/sh
dir=${0%/*}
name=${0##*/}
{
    printf '%s\t%s' "$name" "$PWD"
    for arg do
        case "$arg" in "$dir"/pi-wsl-clip-*.txt) arg='<wsl-file>' ;; esac
        printf '\t%s' "$arg"
    done
    printf '\n'
    case "$name" in
        wslpath) /usr/bin/od -An -v -tx1 "$2" ;;
        powershell.exe) ;;
        *) /usr/bin/od -An -v -tx1 ;;
    esac | /usr/bin/tr -d ' \n'
    printf '\n'
} >> "$dir/calls"
test ! -e "$dir/slow-$name" || exec /bin/sleep 60
test -e "$dir/ok-$name" || exit 1
if [ "$name" = wslpath ]; then printf "  C:\\\\path's\\\\clip.txt\n"; fi
"#;

    const RECORDING: &str = r#"
{"name":"macOS","platform":"darwin","env":{},"ok":["pbcopy"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"pbcopy\t/\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"macOS failure","platform":"darwin","env":{},"ok":[],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":"Clipboard unavailable","calls":"pbcopy\t/\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Windows","platform":"win32","env":{},"ok":["clip"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"clip\t/\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Android","platform":"android","env":{"TERMUX_VERSION":"fixture","WAYLAND_DISPLAY":"fixture"},"ok":["termux-clipboard-set"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"termux-clipboard-set\t/\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Android failure","platform":"android","env":{"TERMUX_VERSION":"fixture"},"ok":[],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":"Clipboard unavailable: install the Termux:API app and `termux-api` package","calls":"termux-clipboard-set\t/\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Linux Wayland before X11","platform":"linux","env":{"WAYLAND_DISPLAY":"fixture","DISPLAY":":fixture"},"ok":["wl-copy"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"wl-copy\t/\t-t\ttext/plain\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Linux X11","platform":"linux","env":{"DISPLAY":":fixture"},"ok":["xclip"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"xclip\t/\t-selection\tclipboard\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Linux tool order","platform":"linux","env":{"TERMUX_VERSION":"fixture","WAYLAND_DISPLAY":"fixture","DISPLAY":":fixture"},"ok":["xsel"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"termux-clipboard-set\t/\n636166c3a920f09f90880a6e657874206c696e65\nwl-copy\t/\t-t\ttext/plain\n636166c3a920f09f90880a6e657874206c696e65\nxclip\t/\t-selection\tclipboard\n636166c3a920f09f90880a6e657874206c696e65\nxsel\t/\t--clipboard\t--input\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Linux Wayland failure","platform":"linux","env":{"WAYLAND_DISPLAY":"fixture","DISPLAY":":fixture"},"ok":[],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":"Clipboard unavailable: install `wl-clipboard` (`wl-copy`) or check Wayland access","calls":"wl-copy\t/\t-t\ttext/plain\n636166c3a920f09f90880a6e657874206c696e65\nxclip\t/\t-selection\tclipboard\n636166c3a920f09f90880a6e657874206c696e65\nxsel\t/\t--clipboard\t--input\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Linux X11 failure","platform":"linux","env":{"DISPLAY":":fixture"},"ok":[],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":"Clipboard unavailable: install `xclip` or `xsel`, or check X11 access","calls":"xclip\t/\t-selection\tclipboard\n636166c3a920f09f90880a6e657874206c696e65\nxsel\t/\t--clipboard\t--input\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"Command times out","platform":"linux","env":{"DISPLAY":":fixture"},"ok":["xclip","xsel"],"text":"timeout","repeat":1,"slow":["xclip"],"kernel":"Linux version fixture","expected":{"error":null,"calls":"xclip\t/\t-selection\tclipboard\n74696d656f7574\nxsel\t/\t--clipboard\t--input\n74696d656f7574\n","osc52":""}}
{"name":"Headless","platform":"linux","env":{},"ok":[],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"","osc52":"\u001b]52;c;Y2Fmw6kg8J+QiApuZXh0IGxpbmU=\u0007"}}
{"name":"OSC 52 size limit","platform":"linux","env":{},"ok":[],"text":"é","repeat":37500,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"","osc52":[100008,"\u001b]52;c;w6nDqcOpw","6nDqcOpw6nDqcOp\u0007"]}}
{"name":"OSC 52 oversized","platform":"linux","env":{},"ok":[],"text":"é","repeat":37501,"slow":[],"kernel":"Linux version fixture","expected":{"error":"Clipboard unavailable: text exceeds the OSC 52 size limit","calls":"","osc52":""}}
{"name":"SSH direct then OSC 52","platform":"linux","env":{"DISPLAY":":fixture","SSH_CONNECTION":"fixture"},"ok":["xclip"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"xclip\t/\t-selection\tclipboard\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":"\u001b]52;c;Y2Fmw6kg8J+QiApuZXh0IGxpbmU=\u0007"}}
{"name":"Mosh OSC 52 after failure","platform":"linux","env":{"WAYLAND_DISPLAY":"fixture","MOSH_CONNECTION":"fixture"},"ok":[],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"wl-copy\t/\t-t\ttext/plain\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":"\u001b]52;c;Y2Fmw6kg8J+QiApuZXh0IGxpbmU=\u0007"}}
{"name":"OSC 52 explicit remote opt-in","platform":"darwin","env":{"PI_CLIPBOARD_OSC52":"1"},"ok":["pbcopy"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"pbcopy\t/\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":"\u001b]52;c;Y2Fmw6kg8J+QiApuZXh0IGxpbmU=\u0007"}}
{"name":"WSL PowerShell","platform":"linux","env":{"WSL_INTEROP":"fixture"},"ok":["wslpath","powershell.exe"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"wslpath\t/\t-w\t<wsl-file>\n636166c3a920f09f90880a6e657874206c696e65\npowershell.exe\t/\t-NoProfile\t-Command\tSet-Clipboard -Value ([System.IO.File]::ReadAllText('C:\\path''s\\clip.txt', [System.Text.Encoding]::UTF8))\n\n","osc52":""}}
{"name":"WSL Windows Terminal","platform":"linux","env":{"WSL_INTEROP":"fixture","WT_SESSION":"fixture"},"ok":["wslpath"],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":null,"calls":"","osc52":"\u001b]52;c;Y2Fmw6kg8J+QiApuZXh0IGxpbmU=\u0007"}}
{"name":"WSL path failure","platform":"linux","env":{"WSL_INTEROP":"fixture","DISPLAY":":fixture"},"ok":[],"text":"café 🐈\nnext line","repeat":1,"slow":[],"kernel":"Linux version fixture","expected":{"error":"Clipboard unavailable: install `xclip` or `xsel`, or check X11 access","calls":"xclip\t/\t-selection\tclipboard\n636166c3a920f09f90880a6e657874206c696e65\nxsel\t/\t--clipboard\t--input\n636166c3a920f09f90880a6e657874206c696e65\nwslpath\t/\t-w\t<wsl-file>\n636166c3a920f09f90880a6e657874206c696e65\n","osc52":""}}
{"name":"WSL kernel and wslpath timeout","platform":"linux","env":{},"ok":["wslpath"],"text":"timeout","repeat":1,"slow":["wslpath"],"kernel":"Linux version fixture-Microsoft","expected":{"error":null,"calls":"wslpath\t/\t-w\t<wsl-file>\n74696d656f7574\n","osc52":"\u001b]52;c;dGltZW91dA==\u0007"}}
"#;

    #[tokio::test]
    async fn clipboard_matches_recorded_pi_commands_and_osc52() {
        let root = tempfile::tempdir().unwrap();
        let stub = root.path().join("clipboard-stub");
        fs::write(&stub, TEST_COMMAND).unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
        for line in RECORDING.lines().filter(|line| !line.is_empty()) {
            let case = felan_json::parse(line).unwrap();
            let name = case["name"].as_str().unwrap();
            let dir = tempfile::tempdir_in(root.path()).unwrap();
            for program in PROGRAMS {
                symlink(&stub, dir.path().join(program)).unwrap();
            }
            for (key, prefix) in [("ok", "ok-"), ("slow", "slow-")] {
                for program in case[key].as_array().into_iter().flatten() {
                    fs::write(
                        dir.path()
                            .join(format!("{prefix}{}", program.as_str().unwrap())),
                        "",
                    )
                    .unwrap();
                }
            }
            let platform = match case["platform"].as_str().unwrap() {
                "darwin" => Platform::Mac,
                "win32" => Platform::Windows,
                "linux" => Platform::Linux,
                "android" => Platform::Other,
                _ => panic!("unknown platform in {name}"),
            };
            let env = |key: &str| {
                if key == "PATH" {
                    Some(dir.path().as_os_str().to_owned())
                } else {
                    case["env"][key].as_str().map(OsString::from)
                }
            };
            let mut clipboard = Clipboard::new(platform, env, dir.path().to_owned());
            // These cases compare the commands and fallback order, not how long the OS takes to start a child.
            clipboard.command_timeout = Duration::from_secs(15);
            clipboard.wslpath_timeout = Duration::from_secs(15);
            let kernel_version = dir.path().join("kernel-version");
            fs::write(&kernel_version, case["kernel"].as_str().unwrap()).unwrap();
            let text = case["text"]
                .as_str()
                .unwrap()
                .repeat(case["repeat"].as_u64().unwrap() as usize);
            let mut output = String::new();
            let result = clipboard
                .copy(&text, &kernel_version, |sequence| {
                    output.push_str(sequence);
                    Ok(())
                })
                .await;
            let calls = fs::read_to_string(dir.path().join("calls")).unwrap_or_default();
            let osc52 = if output.len() <= 100 {
                json!(output)
            } else {
                json!([output.len(), &output[..16], &output[output.len() - 16..]])
            };
            assert_eq!(
                json!({"error": result.err(), "calls": calls, "osc52": osc52}),
                case["expected"],
                "{name}"
            );
            assert!(
                fs::read_dir(dir.path()).unwrap().all(|entry| {
                    !entry
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("pi-wsl-clip-")
                }),
                "{name} left a clipboard file"
            );
        }
    }
}
