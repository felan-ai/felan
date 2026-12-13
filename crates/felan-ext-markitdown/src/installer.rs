use crate::{MarkitdownExtension, diagnostic};
use felan_extension::Result;
use felan_runtime::{AgentRuntime, ExecOptions, ExecResult, FileReadOptions, StorageScope};
use std::path::Path;
use uuid::Uuid;

const VERSION: &str = "0.1.7";
const PROBE: &[u8] = include_bytes!("probe.pdf");
const PROBE_MARKER: &str = "Felan MarkItDown PDF probe";

#[derive(Clone)]
pub(crate) struct Invocation {
    pub(crate) command: String,
    pub(crate) args: Vec<String>,
    pub(crate) source: &'static str,
    pub(crate) version: String,
}

fn windows(s: &str) -> bool {
    matches!(s.as_bytes(),[a,b':',b'/'|b'\\',..] if a.is_ascii_alphabetic())
        || s.starts_with("\\\\")
        || s.contains('\\') && !s.contains('/')
}

pub(crate) fn join(root: &str, segments: &[&str]) -> String {
    let sep = if windows(root) { "\\" } else { "/" };
    let root = root.replace(['/', '\\'], sep);
    let normalized = root.trim_end_matches(['/', '\\']);
    let mut path = if normalized.is_empty() && root.starts_with(sep) {
        sep.into()
    } else {
        normalized.to_owned()
    };
    for part in segments
        .iter()
        .flat_map(|s| s.split(['/', '\\']))
        .filter(|s| !s.is_empty())
    {
        if !path.is_empty() && !path.ends_with(sep) {
            path.push_str(sep);
        }
        path.push_str(part);
    }
    path
}

fn managed(runtime: &dyn AgentRuntime) -> (Invocation, String) {
    let root = runtime
        .storage(StorageScope::Agent)
        .root()
        .to_string_lossy();
    let venv = join(&root, &["markitdown/venv"]);
    let exe = if windows(&root) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    };
    (
        Invocation {
            command: join(&venv, &[exe]),
            args: vec!["-m".into(), "markitdown".into()],
            source: "managed",
            version: VERSION.into(),
        },
        venv,
    )
}

fn version(result: &ExecResult) -> Option<String> {
    format!("{}\n{}", result.stdout, result.stderr)
        .split(diagnostic::whitespace)
        .map(|p| p.strip_prefix('v').unwrap_or(p))
        .find(|v| {
            v.split('.').count() == 3
                && v.split('.')
                    .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_string)
}

async fn exec(
    runtime: &dyn AgentRuntime,
    command: &str,
    args: &[String],
    timeout: u64,
) -> Result<ExecResult> {
    let clean = |s: &str| diagnostic::clean(s, 500, "no diagnostic output");
    let r = runtime
        .exec(
            command,
            args,
            &ExecOptions {
                cwd: Some(runtime.cwd().into()),
                max_output_bytes: Some(64 * 1024),
                timeout: Some(timeout),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| clean(&e.to_string()))?;
    if r.killed {
        return Err("command timed out or was terminated".into());
    }
    if r.code != 0 {
        return Err(if !r.stderr.is_empty() {
            clean(&r.stderr)
        } else if !r.stdout.is_empty() {
            clean(&r.stdout)
        } else {
            format!("command exited with code {}", r.code)
        });
    }
    Ok(r)
}
async fn pdf_probe(runtime: &dyn AgentRuntime, i: &Invocation) -> Result<()> {
    let store = runtime.storage(StorageScope::Session);
    let root = store.root().to_string_lossy();
    let nonce = Uuid::new_v4();
    let input = format!("markitdown/probe/{nonce}.pdf");
    let output = format!("markitdown/probe/{nonce}.md");
    let probe = async {
        let error = |e: felan_runtime::Error| {
            diagnostic::clean(&e.to_string(), 500, "no diagnostic output")
        };
        store
            .mkdir(Path::new("markitdown/probe"), true)
            .await
            .map_err(error)?;
        store
            .write_file(Path::new(&input), PROBE)
            .await
            .map_err(error)?;
        let mut args = i.args.clone();
        args.extend(["-o".into(), join(&root, &[&output]), join(&root, &[&input])]);
        exec(runtime, &i.command, &args, 60_000).await?;
        let bytes = store
            .read_file(
                Path::new(&output),
                &FileReadOptions {
                    max_bytes: Some(64 * 1024),
                },
            )
            .await
            .map_err(error)?;
        if String::from_utf8_lossy(&bytes).contains(PROBE_MARKER) {
            Ok(())
        } else {
            Err("PDF capability probe returned unexpected output".into())
        }
    }
    .await;
    let _ = tokio::join!(
        store.remove(Path::new(&input), false),
        store.remove(Path::new(&output), false)
    );
    probe
}
async fn probe(runtime: &dyn AgentRuntime, i: Invocation, label: &str) -> Result<Invocation> {
    let mut args = i.args.clone();
    args.push("--version".into());
    let r = exec(runtime, &i.command, &args, 60_000)
        .await
        .map_err(|e| format!("{label} did not run successfully: {e}"))?;
    let v = version(&r).ok_or_else(|| format!("{label} did not report a semantic version"))?;
    if v != VERSION {
        return Err(format!(
            "{label} {v} does not match reviewed version {VERSION}"
        ));
    }
    pdf_probe(runtime, &i)
        .await
        .map_err(|e| format!("{label} lacks working PDF support: {e}"))?;
    Ok(i)
}
pub(crate) async fn detect(runtime: &dyn AgentRuntime) -> Result<Invocation> {
    if let Ok(i) = probe(runtime, managed(runtime).0, "managed MarkItDown").await {
        return Ok(i);
    }
    probe(runtime,Invocation{command:"markitdown".into(),args:vec![],source:"path",version:VERSION.into()},"MarkItDown from PATH").await.map_err(|_|format!("Reviewed MarkItDown {VERSION} is unavailable. Run /markitdown install or install that exact version on PATH."))
}
async fn python(runtime: &dyn AgentRuntime) -> Option<&'static str> {
    for command in ["python3", "python"] {
        if let Ok(r) = exec(runtime, command, &["--version".into()], 10_000).await
            && let Some(v) = version(&r)
        {
            let mut numbers = v.split('.').map(|n| n.parse::<f64>().unwrap_or(0.));
            let major = numbers.next()?;
            if major > 3. || major == 3. && numbers.next()? >= 10. {
                return Some(command);
            }
        }
    }
    None
}

impl MarkitdownExtension {
    pub async fn detect_version_and_source(
        runtime: &dyn AgentRuntime,
    ) -> Result<(String, &'static str)> {
        detect(runtime).await.map(|i| (i.version, i.source))
    }
    pub async fn install_managed(
        runtime: &dyn AgentRuntime,
        mut on_status: impl FnMut(&str) + Send,
    ) -> Result<String> {
        runtime
            .storage(StorageScope::Agent)
            .mkdir(Path::new("markitdown"), true)
            .await
            .map_err(|e| e.to_string())?;
        let (i, venv) = managed(runtime);
        if exec(runtime, &i.command, &["--version".into()], 10_000)
            .await
            .is_err()
        {
            on_status("Finding Python 3.10 or newer...");
            let python = python(runtime).await.ok_or(
                "Python 3.10 or newer was not found on PATH; MarkItDown was not installed.",
            )?;
            on_status("Creating the managed MarkItDown environment...");
            exec(runtime, python, &["-m".into(), "venv".into(), venv], 60_000)
                .await
                .map_err(|e| format!("Failed to create the managed MarkItDown environment: {e}"))?;
        }
        on_status(&format!(
            "Installing MarkItDown {VERSION} document support..."
        ));
        let args = [
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
            "--no-input",
            "--quiet",
            "markitdown[pdf,docx,pptx,xlsx,xls,outlook]==0.1.7",
        ]
        .map(str::to_owned);
        exec(runtime, &i.command, &args, 180_000)
            .await
            .map_err(|e| format!("Failed to install MarkItDown {VERSION}: {e}"))?;
        on_status("Verifying the managed MarkItDown environment...");
        probe(runtime, i, "managed MarkItDown")
            .await
            .map(|i| i.version)
            .map_err(|e| format!("MarkItDown installation could not be verified: {e}"))
    }
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod fixture;
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::Ordering;
    #[tokio::test]
    async fn replays_installer_and_runtime_paths() {
        let data = felan_json::parse(include_str!("../tests/installer/recorded.json")).unwrap();
        for path in data["paths"].as_array().unwrap() {
            let segments = path["segments"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                path["value"],
                join(path["root"].as_str().unwrap(), &segments)
            );
        }
        for row in data["cases"].as_array().unwrap() {
            let r = fixture::Runtime::new(row);
            let mut status = vec![];
            let outcome = if row["isInstall"] == true {
                MarkitdownExtension::install_managed(r.as_ref(), |s| status.push(s.to_string()))
                    .await
                    .map(|version| Invocation {
                        version,
                        ..managed(r.as_ref()).0
                    })
            } else {
                detect(r.as_ref()).await
            };
            let result = match outcome {
                Ok(i) => {
                    json!({"available":true,"invocation":{"command":i.command,"args":i.args,"source":i.source,"version":i.version}})
                }
                Err(e) => json!({"available":false,"reason":e}),
            };
            assert_eq!(result, row["result"]);
            assert_eq!(json!(status), row["status"]);
            assert_eq!(json!(*r.calls.lock().unwrap()), row["calls"]);
            assert_eq!(
                r.count.load(Ordering::SeqCst),
                row["commands"].as_array().unwrap().len()
            );
            assert_eq!(json!(r.session_files().len()), row["remaining"]);
        }
    }
}
