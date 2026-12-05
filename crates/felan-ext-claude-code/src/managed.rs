use felan_extension::Result;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, CancellationToken, ExecOptions, FileKind, ListFilesOptions,
    RuntimeFiles, RuntimeKind, StorageScope,
};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};
pub const VERSION: &str = "0.3.322";
const DIR: &str = "claude-code/agent-sdk-0.3.322";
const ENTRY: &str = "felan-claude-agent-sdk.mjs";
const SOURCE: &str = "export { query } from '@anthropic-ai/claude-agent-sdk';\nexport { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';\nexport { CallToolRequestSchema, ListToolsRequestSchema } from '@modelcontextprotocol/sdk/types.js';\n";
const LOCK: &str = include_str!("agent-sdk-package-lock.json");
const INSTALL_TIMEOUT_MS: u64 = 900_000;
static DEPS: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(LOCK).unwrap()["packages"][""]["dependencies"].clone());
fn diag(error: impl ToString) -> String {
    static ANSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap());
    let mut d = ANSI
        .replace_all(&error.to_string(), "")
        .replace(|c: char| c.is_ascii_control(), " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if d.is_empty() {
        d = "no diagnostic output".into();
    }
    String::from_utf16_lossy(&d.encode_utf16().take(500).collect::<Vec<_>>())
}
fn platform() -> (&'static str, &'static str) {
    (
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        },
        match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            v => v,
        },
    )
}
fn supported(root: &Path) -> Result<()> {
    let path = root.to_string_lossy();
    if cfg!(windows)
        || matches!(
            path.as_bytes(),
            [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\' | b'/', ..]
        )
        || path.starts_with("\\\\")
        || (path.contains('\\') && !path.contains('/'))
    {
        return Err("The managed Claude Agent SDK supports macOS and Linux only; Windows paths are not supported.".into());
    }
    let (p, a) = platform();
    if p != "darwin" && p != "linux" {
        return Err(format!(
            "The managed Claude Agent SDK does not support {p}/{a}; macOS or Linux is required."
        ));
    }
    Ok(())
}
async fn version(s: &dyn AgentRuntimeStorage, dir: &Path, name: &str) -> Result<Value> {
    let bytes = s
        .read_file(
            &dir.join("node_modules").join(name).join("package.json"),
            &Default::default(),
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(
        felan_json::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| e.to_string())?["version"]
            .clone(),
    )
}
async fn verify(s: &dyn AgentRuntimeStorage, dir: &Path) -> Result<()> {
    let (p, a) = platform();
    let suffix = if cfg!(all(target_os = "linux", target_env = "musl")) {
        "-musl"
    } else {
        ""
    };
    let binary = format!("@anthropic-ai/claude-agent-sdk-{p}-{a}{suffix}");
    let check = async |name: &str, expected: &str| {
        let v = version(s, dir, name).await?;
        if v != expected {
            return Err(format!(
                "{name} reported {} instead of {expected}.",
                v.as_str().unwrap_or("no version")
            ));
        }
        Ok(())
    };
    for (name, v) in DEPS.as_object().unwrap() {
        check(name, v.as_str().unwrap()).await?;
    }
    let checked = async {
        check(&binary, VERSION).await?;
        let files = s
            .list_files(
                &dir.join("node_modules").join(&binary),
                &ListFilesOptions {
                    pattern: Some("claude".into()),
                    limit: Some(1),
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        if !files.iter().any(|p| p == Path::new("claude")) {
            return Err(format!("{binary} is missing its claude binary."));
        }
        Ok(())
    }
    .await;
    checked.map_err(|e| {
        format!(
            "No usable Claude Agent SDK platform binary for {p}/{a}{suffix}: {}",
            diag(e)
        )
    })
}
pub async fn inspect(runtime: &dyn AgentRuntime) -> Result<PathBuf> {
    inspect_installation(runtime).await.map_err(|e| e.reason)
}

#[derive(Debug)]
pub struct InspectionError {
    pub reason: String,
    pub installed_version: Option<String>,
}

pub async fn inspect_installation(
    runtime: &dyn AgentRuntime,
) -> std::result::Result<PathBuf, InspectionError> {
    let s = runtime.storage(StorageScope::Agent);
    supported(s.root()).map_err(|reason| InspectionError {
        reason,
        installed_version: None,
    })?;
    let dir = Path::new(DIR);
    let entry = dir.join(ENTRY);
    let checked = async {
        s.read_file(&entry, &Default::default())
            .await
            .map_err(|e| e.to_string())?;
        verify(s, dir).await
    }
    .await;
    if let Err(e) = checked {
        let files = s
            .list_files(
                Path::new("claude-code"),
                &ListFilesOptions {
                    pattern: Some("agent-sdk-*".into()),
                    include_directories: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap_or_default();
        let mut versions: Vec<_> = files
            .iter()
            .filter_map(|path| {
                let v = path.to_str()?.strip_prefix("agent-sdk-")?;
                let ns = v
                    .split('.')
                    .map(str::parse::<u64>)
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .ok()?;
                (ns.len() == 3).then_some((ns, v))
            })
            .collect();
        versions.sort_unstable_by(|a, b| b.cmp(a));
        for (_, v) in versions {
            let d = Path::new("claude-code").join(format!("agent-sdk-{v}"));
            if version(s, &d, "@anthropic-ai/claude-agent-sdk")
                .await
                .is_ok_and(|val| val == v)
                && s.read_file(&d.join(ENTRY), &Default::default())
                    .await
                    .is_ok()
            {
                if v != VERSION {
                    return Err(InspectionError {
                        reason: format!(
                            "Claude Agent SDK {v} is installed, but Felan requires {VERSION}. Run /claude-code install to approve the update."
                        ),
                        installed_version: Some(v.into()),
                    });
                }
                break;
            }
        }
        return Err(InspectionError {
            reason: format!(
                "Claude Agent SDK is not installed or is incomplete; run /claude-code install. {}",
                diag(e)
            ),
            installed_version: None,
        });
    }
    Ok(s.root().join(entry))
}
async fn npm(
    rt: &dyn AgentRuntime,
    args: &[&str],
    cwd: &Path,
    ms: u64,
    signal: &CancellationToken,
) -> Result<()> {
    let r = rt
        .exec(
            "npm",
            &args.iter().map(|s| (*s).into()).collect::<Vec<_>>(),
            &ExecOptions {
                cwd: Some(cwd.into()),
                timeout: Some(ms),
                signal: Some(signal.clone()),
                ..Default::default()
            },
        )
        .await
        .map_err(diag)?;
    if r.killed {
        Err("command timed out or was terminated".into())
    } else if r.code == 0 {
        Ok(())
    } else {
        Err(diag(if !r.stderr.is_empty() {
            r.stderr
        } else if !r.stdout.is_empty() {
            r.stdout
        } else {
            format!("command exited with code {}", r.code)
        }))
    }
}
async fn remove(s: &dyn AgentRuntimeStorage, path: &Path) -> Result<()> {
    match s.remove(path, true).await {
        Err(e) if e.code().as_deref() == Some("ENOENT") => Ok(()),
        r => r.map_err(|e| e.to_string()),
    }
}
fn expired_staging(modified_at: f64, cutoff: f64) -> bool {
    modified_at.is_finite() && modified_at <= cutoff
}
async fn sweep_stale_staging(
    rt: &dyn AgentRuntime,
    s: &dyn AgentRuntimeStorage,
    files: &dyn RuntimeFiles,
) {
    static STAGING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^agent-sdk-[^/\\]+\.staging-[^/\\]+$").unwrap());
    let entries = match s
        .list_files(
            Path::new("claude-code"),
            &ListFilesOptions {
                pattern: Some("agent-sdk-*.staging-*".into()),
                include_directories: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(entries) => entries,
        Err(e) if e.code().as_deref() == Some("ENOENT") => return,
        Err(e) => {
            rt.logger().warn(
                Default::default(),
                Some(&format!(
                    "Could not list stale Claude Agent SDK staging installations: {}",
                    diag(e)
                )),
            );
            return;
        }
    };
    let cutoff = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
        - INSTALL_TIMEOUT_MS as f64;
    for entry in entries {
        if !entry.to_str().is_some_and(|v| STAGING.is_match(v)) {
            continue;
        }
        let dir = Path::new("claude-code").join(entry);
        let checked = async {
            let info = files.inspect(&s.root().join(&dir)).await.map_err(diag)?;
            if info.kind == FileKind::Directory && expired_staging(info.modified_at, cutoff) {
                remove(s, &dir).await?;
            }
            Ok::<_, String>(())
        }
        .await;
        if let Err(e) = checked {
            rt.logger().warn(
                Default::default(),
                Some(&format!(
                    "Could not remove a stale Claude Agent SDK staging installation: {}",
                    diag(e)
                )),
            );
        }
    }
}
fn check_cancelled(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        Err("This operation was aborted".into())
    } else {
        Ok(())
    }
}

pub async fn install(
    rt: &dyn AgentRuntime,
    signal: &CancellationToken,
    status: impl Fn(&str),
) -> Result<PathBuf> {
    check_cancelled(signal)?;
    if rt.kind() != RuntimeKind::Host {
        return Err(format!(
            "The managed Claude Agent SDK installs only on a host runtime; preinstall version {VERSION} in the {} runtime image instead.",
            if rt.kind() == RuntimeKind::Docker {
                "docker"
            } else {
                "daytona"
            }
        ));
    }
    let s = rt.storage(StorageScope::Agent);
    supported(s.root())?;
    if let Ok(p) = inspect(rt).await {
        return Ok(p);
    }
    let files = rt.files().ok_or(
        "The managed Claude Agent SDK requires runtime file move support for installation.",
    )?;
    status("Checking npm availability...");
    npm(rt, &["--version"], rt.cwd(), 5000, signal)
        .await
        .map_err(|e| format!("npm is required to install the Claude Agent SDK: {e}"))?;
    check_cancelled(signal)?;
    sweep_stale_staging(rt, s, files).await;
    let staging = PathBuf::from(format!("{DIR}.staging-{}", uuid::Uuid::new_v4()));
    let attempt: Result<PathBuf> = async {
        status("Preparing the managed Claude Agent SDK staging directory...");
        s.mkdir(&staging, true).await.map_err(diag)?;
        let manifest = json!({"private":true,"type":"module","dependencies":&*DEPS});
        s.write_file(
            &staging.join("package.json"),
            format!("{}\n", felan_json::to_string_pretty(&manifest)).as_bytes(),
        )
        .await
        .map_err(diag)?;
        s.write_file(&staging.join("package-lock.json"), LOCK.as_bytes())
            .await
            .map_err(diag)?;
        status(&format!(
            "Installing Claude Agent SDK {VERSION} in Felan agent storage..."
        ));
        npm(
            rt,
            &["ci", "--ignore-scripts", "--no-audit", "--no-fund"],
            &s.root().join(&staging),
            INSTALL_TIMEOUT_MS,
            signal,
        )
        .await
        .map_err(|e| format!("npm ci failed: {e}"))?;
        check_cancelled(signal)?;
        status("Verifying the installed Claude Agent SDK and its dependencies...");
        verify(s, &staging).await?;
        s.write_file(&staging.join(ENTRY), SOURCE.as_bytes())
            .await
            .map_err(diag)?;
        if let Ok(p) = inspect(rt).await {
            if let Err(e) = remove(s, &staging).await {
                rt.logger().warn(
                    Default::default(),
                    Some(&format!(
                        "Could not remove the unused Claude Agent SDK staging installation: {}",
                        diag(e)
                    )),
                );
            }
            return Ok(p);
        }
        check_cancelled(signal)?;
        remove(s, Path::new(DIR)).await?;
        files
            .move_file(&s.root().join(&staging), &s.root().join(DIR))
            .await
            .map_err(diag)?;
        Ok(s.root().join(DIR).join(ENTRY))
    }
    .await;
    match attempt {
        Ok(v) => Ok(v),
        Err(e) => {
            let mut msg = format!("Managed Claude Agent SDK installation failed: {}", diag(e));
            if let Err(err) = remove(s, &staging).await {
                msg.push_str(&format!(
                    " Could not remove the staging installation: {}",
                    diag(err)
                ));
            }
            Err(msg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::expired_staging;

    #[test]
    fn staging_expires_at_the_cutoff_and_requires_a_finite_timestamp() {
        let cutoff = 2_000_000.0 - super::INSTALL_TIMEOUT_MS as f64;
        assert!(expired_staging(cutoff - 1.0, cutoff));
        assert!(expired_staging(cutoff, cutoff));
        assert!(!expired_staging(cutoff + 1.0, cutoff));
        for value in [f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
            assert!(!expired_staging(value, cutoff));
        }
    }
}
