use std::{
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

pub const MINIMUM_CLAUDE_CODE_VERSION: &str = "2.1.322";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DetectedClaudeCodeCli {
    pub path: PathBuf,
    pub version: String,
}

pub async fn inspect_host_claude_code_cli(
    configured: Option<&Path>,
) -> Result<DetectedClaudeCodeCli, String> {
    inspect(configured, std::env::var_os("PATH").as_deref()).await
}

async fn inspect(
    configured: Option<&Path>,
    path: Option<&OsStr>,
) -> Result<DetectedClaudeCodeCli, String> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return Err("Claude Code in Felan supports macOS and Linux only.".into());
    }
    let cli = if let Some(configured) = configured {
        if !is_executable(configured).await {
            return Err("pathToClaudeCodeExecutable does not point to an executable file.".into());
        }
        configured.to_owned()
    } else {
        let mut found = None;
        for entry in path.into_iter().flat_map(std::env::split_paths) {
            if entry.is_absolute() {
                let mut candidate = PathBuf::new();
                for part in entry.components() {
                    if part == Component::ParentDir {
                        candidate.pop();
                    } else {
                        candidate.push(part);
                    }
                }
                candidate.push("claude");
                if is_executable(&candidate).await {
                    found = Some(candidate);
                    break;
                }
            }
        }
        found.ok_or("Claude Code was not found on PATH.")?
    };
    let version = version(&cli)
        .await
        .ok_or("Could not determine the Claude Code version.")?;
    if version
        .split('.')
        .filter_map(|s| s.parse::<f64>().ok())
        .zip([2.0, 1.0, 322.0])
        .find_map(|(a, b)| (a != b).then_some(a < b))
        .unwrap_or(false)
    {
        return Err(format!(
            "Claude Code {version} is older than {MINIMUM_CLAUDE_CODE_VERSION}, the oldest version Felan supports. Update Claude Code."
        ));
    }
    Ok(DetectedClaudeCodeCli { path: cli, version })
}

async fn is_executable(path: &Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && tokio::process::Command::new("/bin/test")
            .args([OsStr::new("-x"), path.as_os_str()])
            .kill_on_drop(true)
            .status()
            .await
            .is_ok_and(|status| status.success())
}

async fn version(path: &Path) -> Option<String> {
    use std::{process::Stdio, time::Duration};
    use tokio::io::AsyncReadExt;
    const LIMIT: u64 = 8 * 1024;
    let mut child = tokio::process::Command::new(path)
        .arg("--version")
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?.take(LIMIT + 1);
    let mut stderr = child.stderr.take()?.take(LIMIT + 1);
    let data = tokio::time::timeout(Duration::from_secs(5), async {
        async fn read(mut pipe: impl tokio::io::AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
            let mut data = Vec::new();
            if pipe.read_to_end(&mut data).await? as u64 > LIMIT {
                return Err(std::io::Error::other("Version output exceeded the limit"));
            }
            Ok(data)
        }
        let (data, _, status) =
            tokio::try_join!(read(&mut stdout), read(&mut stderr), child.wait())?;
        Ok::<_, std::io::Error>(status.success().then_some(data))
    })
    .await
    .ok()?
    .ok()??;
    let data = String::from_utf8_lossy(&data);
    let first = data.trim_start_matches(js_space).split(js_space).next()?;
    let parts: Vec<_> = first.split('.').collect();
    (parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
    .then(|| first.to_owned())
}

pub(crate) fn js_space(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[tokio::test]
    async fn original_detection_matrix() {
        let recorded = felan_json::parse(include_str!("../tests/detection.json")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        for case in recorded["probes"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let fixture = dir.path().join(name);
            let fi = fixture.to_str().unwrap();
            fs::create_dir(&fixture).unwrap();
            if let Some(script) = case["script"].as_str() {
                let binary = fixture.join(if name == "configured" {
                    "selected"
                } else {
                    "claude"
                });
                fs::write(&binary, script).unwrap();
                fs::set_permissions(
                    binary,
                    fs::Permissions::from_mode(case["mode"].as_u64().unwrap() as u32),
                )
                .unwrap();
            }
            let configured = case["configured"]
                .as_str()
                .map(|s| s.replace("$fixture", fi));
            let dirs = std::env::join_paths([Path::new("relative"), &fixture]).unwrap();
            let result = inspect(configured.as_deref().map(Path::new), Some(&dirs)).await;
            let got = match result {
                Ok(cli) => {
                    json!({"available":true,"path":cli.path.to_str().unwrap().replace(fi,"$fixture"),"version":cli.version})
                }
                Err(reason) => json!({"available":false,"reason":reason}),
            };
            assert_eq!(got, case["result"], "{name}");
        }
    }
}
