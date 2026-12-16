use std::{
    ffi::OsStr,
    fs::Metadata,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};
use tokio::sync::OnceCell;

pub const MINIMUM_CLAUDE_CODE_VERSION: &str = "2.1.322";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DetectedClaudeCodeCli {
    pub path: PathBuf,
    pub version: String,
}

pub async fn inspect_host_claude_code_cli(
    configured: Option<&Path>,
) -> Result<DetectedClaudeCodeCli, String> {
    inspect(configured, std::env::var_os("PATH").as_deref(), None).await
}

#[derive(Default)]
pub(crate) struct CliDiscovery(Mutex<Option<CachedVersion>>);

type VersionCheck = Arc<OnceCell<Option<String>>>;

struct CachedVersion {
    path: PathBuf,
    file: FileStamp,
    result: VersionCheck,
}

#[derive(PartialEq)]
struct FileStamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    unix: (u64, u64, i64, i64),
}

impl FileStamp {
    fn new(metadata: &Metadata) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok()?,
            #[cfg(unix)]
            unix: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
        })
    }
}

impl CliDiscovery {
    pub(crate) async fn inspect(
        &self,
        configured: Option<&Path>,
    ) -> Result<DetectedClaudeCodeCli, String> {
        inspect(configured, std::env::var_os("PATH").as_deref(), Some(self)).await
    }

    fn matching(&self, path: &Path, file: &FileStamp) -> Option<VersionCheck> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|entry| entry.path == path && &entry.file == file)
            .map(|entry| entry.result.clone())
    }

    fn remember(&self, path: &Path, file: FileStamp) -> VersionCheck {
        let mut current = self.0.lock().unwrap();
        if let Some(entry) = current
            .as_ref()
            .filter(|e| e.path == path && e.file == file)
        {
            return entry.result.clone();
        }
        let result = Arc::new(OnceCell::new());
        *current = Some(CachedVersion {
            path: path.to_owned(),
            file,
            result: result.clone(),
        });
        result
    }
}

async fn inspect(
    configured: Option<&Path>,
    path: Option<&OsStr>,
    cache: Option<&CliDiscovery>,
) -> Result<DetectedClaudeCodeCli, String> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return Err("Claude Code in Felan supports macOS and Linux only.".into());
    }
    let (cli, cell) = if let Some(configured) = configured {
        executable(configured, cache)
            .await
            .map(|cell| (configured.to_owned(), cell))
            .ok_or("pathToClaudeCodeExecutable does not point to an executable file.")?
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
                if let Some(cell) = executable(&candidate, cache).await {
                    found = Some((candidate, cell));
                    break;
                }
            }
        }
        found.ok_or("Claude Code was not found on PATH.")?
    };
    let version = match cell {
        Some(cell) => cell.get_or_try_init(|| version(&cli)).await.cloned(),
        None => version(&cli).await,
    }
    .ok()
    .flatten()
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

async fn executable(path: &Path, cache: Option<&CliDiscovery>) -> Option<Option<VersionCheck>> {
    if !path.is_absolute() {
        return None;
    }
    let metadata = path.metadata().ok().filter(Metadata::is_file)?;
    let stamped = cache.and_then(|cache| Some((cache, FileStamp::new(&metadata)?)));
    if let Some(cell) = stamped
        .as_ref()
        .and_then(|(cache, stamp)| cache.matching(path, stamp))
    {
        return Some(Some(cell));
    }
    tokio::process::Command::new("/bin/test")
        .args([OsStr::new("-x"), path.as_os_str()])
        .kill_on_drop(true)
        .status()
        .await
        .is_ok_and(|status| status.success())
        .then(|| stamped.map(|(cache, stamp)| cache.remember(path, stamp)))
}

async fn version(path: &Path) -> Result<Option<String>, ()> {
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
        .map_err(|_| ())?;
    let mut stdout = child.stdout.take().ok_or(())?.take(LIMIT + 1);
    let mut stderr = child.stderr.take().ok_or(())?.take(LIMIT + 1);
    let (data, status) = tokio::time::timeout(Duration::from_secs(5), async {
        async fn read(mut pipe: impl tokio::io::AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
            let mut data = Vec::new();
            if pipe.read_to_end(&mut data).await? as u64 > LIMIT {
                return Err(std::io::Error::other("Version output exceeded the limit"));
            }
            Ok(data)
        }
        let (data, _, status) =
            tokio::try_join!(read(&mut stdout), read(&mut stderr), child.wait())?;
        Ok::<_, std::io::Error>((data, status))
    })
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    if status.code().is_none() {
        return Err(());
    }
    if !status.success() {
        return Ok(None);
    }
    let data = String::from_utf8_lossy(&data);
    let first = data
        .trim_start_matches(js_space)
        .split(js_space)
        .next()
        .unwrap_or_default();
    let parts: Vec<_> = first.split('.').collect();
    Ok((parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
    .then(|| first.to_owned()))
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
    async fn activation_reuses_completed_probes_until_the_executable_changes() {
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("claude");
        let paths = std::env::join_paths([dir.path()]).unwrap();
        let trace = dir.path().join("calls");
        let write_cli = |body: &str| {
            fs::write(
                &cli,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\n{body}\n",
                    trace.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        };
        write_cli("exit 127");
        let lookup = CliDiscovery::default();
        let activate = || inspect(None, Some(&paths), Some(&lookup));
        let check = || inspect(Some(&cli), None, None);

        let expected = check().await;
        assert!(expected.is_err());
        let (first, second) = tokio::join!(activate(), activate());
        assert_eq!(first, expected);
        assert_eq!(second, expected);
        assert_eq!(activate().await, expected);
        assert_eq!(fs::read_to_string(&trace).unwrap(), "--version\n".repeat(2));

        write_cli("printf '%s\\n' '2.1.322 (Claude Code)'");
        let expected = check().await;
        assert!(expected.is_ok());
        assert_eq!(activate().await, expected);
        assert_eq!(activate().await, expected);
        assert_eq!(fs::read_to_string(&trace).unwrap(), "--version\n".repeat(4));

        fs::set_permissions(&cli, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(activate().await.is_err());
        assert_eq!(fs::read_to_string(&trace).unwrap(), "--version\n".repeat(4));
    }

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
            let result = inspect(configured.as_deref().map(Path::new), Some(&dirs), None).await;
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
