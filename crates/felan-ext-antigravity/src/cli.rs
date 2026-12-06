use crate::{contracts::js_space, models::Row};
use felan_extension::Result;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStdioProcess, ProcessReadOptions, StdioProcessOptions,
    TerminationSignal,
};
use indexmap::IndexMap;
use regex::Regex;
use std::{
    path::{Component, Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};

#[cfg(unix)]
async fn executable(path: &Path) -> bool {
    tokio::fs::metadata(path).await.is_ok_and(|m| m.is_file())
        && nix::unistd::access(path, nix::unistd::AccessFlags::X_OK).is_ok()
}
#[cfg(not(unix))]
async fn executable(_: &Path) -> bool {
    false
}

pub(crate) async fn find_command(
    name: &str,
    configured: Option<&str>,
    path: Option<&str>,
    cwd: &Path,
) -> Option<String> {
    if let Some(configured) = configured {
        return (Path::new(configured).is_absolute() && executable(Path::new(configured)).await)
            .then(|| configured.to_owned());
    }
    for dir in std::env::split_paths(path.unwrap_or_default()).filter(|p| !p.as_os_str().is_empty())
    {
        let candidate =
            cwd.join(dir)
                .join(name)
                .components()
                .fold(PathBuf::new(), |mut p, part| {
                    match part {
                        Component::ParentDir => {
                            p.pop();
                        }
                        Component::CurDir => {}
                        _ => p.push(part),
                    }
                    p
                });
        if executable(&candidate).await {
            return candidate.into_os_string().into_string().ok();
        }
    }
    None
}

const MAX_PROBE_OUTPUT: usize = 1024 * 1024;

pub(crate) fn host_cwd(runtime: &dyn AgentRuntime) -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| runtime.cwd().to_owned())
}

pub(crate) fn temp_root(runtime: &dyn AgentRuntime) -> PathBuf {
    ["TMPDIR", "TMP", "TEMP"]
        .into_iter()
        .find_map(|name| {
            runtime
                .get_environment_variable(name)
                .ok()
                .flatten()
                .filter(|s| !s.is_empty())
        })
        .map_or_else(
            || PathBuf::from("/tmp"),
            |path| host_cwd(runtime).join(path),
        )
}

async fn capture(
    process: &dyn AgentRuntimeStdioProcess,
    stderr: bool,
    prefix: &mut Vec<u8>,
) -> Option<i32> {
    let mut offset = 0;
    let options = ProcessReadOptions {
        wait_ms: i32::MAX as u64,
        ..Default::default()
    };
    loop {
        let snapshot = if stderr {
            process.read_stderr(offset, &options).await
        } else {
            process.read_stdout(offset, &options).await
        }
        .ok()?;
        if prefix.len() < MAX_PROBE_OUTPUT
            && snapshot.next_offset != offset + snapshot.output.len() as u64
        {
            return None;
        }
        offset = snapshot.next_offset;
        let keep = (MAX_PROBE_OUTPUT - prefix.len()).min(snapshot.output.len());
        prefix.extend_from_slice(&snapshot.output[..keep]);
        if !snapshot.running {
            return snapshot.exit_code;
        }
    }
}

fn decode_probe(mut prefix: Vec<u8>) -> String {
    if prefix.len() == MAX_PROBE_OUTPUT
        && let Err(e) = std::str::from_utf8(&prefix)
        && e.error_len().is_none()
    {
        prefix.truncate(e.valid_up_to());
    }
    String::from_utf8_lossy(&prefix).into_owned()
}

async fn probe(
    runtime: &dyn AgentRuntime,
    executable: &str,
    arg: &str,
    seconds: u64,
) -> (Option<i32>, String, String) {
    let result = async {
        let processes = runtime
            .processes()
            .ok_or("Antigravity requires runtime stdio process support")?;
        let process = processes
            .start_stdio(
                executable,
                &[arg.into()],
                &StdioProcessOptions {
                    cwd: Some(temp_root(runtime)),
                    unlisted: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        // A cancelled readiness caller must not leave the probe running.
        tokio::spawn(async move {
            let _ = process.close_input().await;
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            let output = tokio::time::timeout(Duration::from_secs(seconds), async {
                tokio::join!(
                    capture(process.as_ref(), false, &mut stdout),
                    capture(process.as_ref(), true, &mut stderr)
                )
            })
            .await;
            if output.is_err() {
                let _ = process.terminate(TerminationSignal::Kill).await;
            }
            let _ = process.dispose().await;
            let stdout = decode_probe(stdout);
            let mut stderr = decode_probe(stderr);
            let code = match output {
                Ok((code, _)) => code,
                Err(_) => {
                    if stderr.is_empty() {
                        stderr = "Command timed out".into();
                    }
                    None
                }
            };
            (code, stdout, stderr)
        })
        .await
        .map_err(|error| error.to_string())
    }
    .await;
    result.unwrap_or_else(|e| (None, String::new(), e))
}

static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+").unwrap());
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").unwrap());
pub(crate) fn auth_error(text: &str) -> bool {
    AUTH.is_match(text)
}

static AUTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    r"(?i-u:authenticat|\bauth\b)|(?i-u:sign|log)[\x09-\x0d \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}-]*(?i-u:in)|",
    r"(?i-u:logged)[\x09-\x0d \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}-]+(?i-u:in)"
)).unwrap()
});

pub(crate) async fn version(runtime: &dyn AgentRuntime, exe: &str) -> Option<String> {
    let (code, stdout, _) = probe(runtime, exe, "--version", 10).await;
    (code == Some(0))
        .then(|| {
            VERSION
                .find(stdout.trim_matches(js_space))
                .map(|m| m.as_str().into())
        })
        .flatten()
}

pub(crate) fn supported(version: &str) -> bool {
    if !VERSION
        .find(version)
        .is_some_and(|m| m.end() == version.len())
    {
        return false;
    }
    let mut fields = version
        .split('.')
        .map(|s| s.parse::<f64>().unwrap_or(f64::INFINITY));
    let major = fields.next().unwrap_or_default();
    major > 1.0 || (major == 1.0 && fields.next().unwrap_or_default() >= 5.0)
}

pub(crate) async fn list(runtime: &dyn AgentRuntime, exe: &str) -> Result<Vec<Row>> {
    let (code, stdout, stderr) = probe(runtime, exe, "models", 20).await;
    let mut rows = IndexMap::new();
    if code == Some(0) {
        for (id, name) in stdout.split('\n').filter_map(|s| s.split_once('\t')) {
            if ID.is_match(id) {
                rows.entry(id).or_insert_with(|| Row {
                    id: id.into(),
                    name: name.trim_matches(js_space).into(),
                });
            }
        }
        if !rows.is_empty() {
            return Ok(rows.into_values().collect());
        }
    }
    if auth_error(&stderr) {
        return Err("Could not list Antigravity models. Run `agy` and sign in.".into());
    }
    let message = if code == Some(0) {
        "agy models returned no valid model rows"
    } else {
        "agy models failed"
    };
    let detail = String::from_utf16_lossy(
        &stderr
            .trim_matches(js_space)
            .encode_utf16()
            .take(300)
            .collect::<Vec<_>>(),
    );
    Err(if detail.is_empty() {
        message.into()
    } else {
        format!("{message}: {detail}")
    })
}
