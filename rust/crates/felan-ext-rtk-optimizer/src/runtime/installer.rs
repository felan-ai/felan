use super::{
    JS_SPACE, Status, hex_digest, js_space,
    path::{is_windows_runtime_path, join_runtime_path},
    take_utf16,
};
use felan_runtime::{
    AgentRuntime, CancellationToken, ExecOptions, ExecResult, FileReadOptions, StorageScope,
};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::{path::Path, sync::LazyLock, time::SystemTime};
use uuid::Uuid;

pub const MANAGED_RTK_VERSION: &str = "0.45.0";

const INSTALLER_URL: &str = "https://raw.githubusercontent.com/rtk-ai/rtk/b34be37caf3796b69a50952a28e60e32b5daad43/install.sh";
const INSTALLER_SHA256: &str = "d6eb73a772903e13ff34ee1be8a8b24e896ba9a978f20d2279a08b4083ea6f77";
const MAX_INSTALLER_BYTES: usize = 64 * 1024;

pub(super) fn managed_directory(runtime: &dyn AgentRuntime) -> String {
    join_runtime_path(
        &runtime
            .storage(StorageScope::Agent)
            .root()
            .to_string_lossy(),
        "rtk-optimizer/bin",
    )
}

pub(super) fn managed_executable(runtime: &dyn AgentRuntime) -> String {
    join_runtime_path(
        &managed_directory(runtime),
        if supports_managed_rtk(runtime) {
            "rtk"
        } else {
            "rtk.exe"
        },
    )
}

pub(super) fn supports_managed_rtk(runtime: &dyn AgentRuntime) -> bool {
    !is_windows_runtime_path(
        &runtime
            .storage(StorageScope::Agent)
            .root()
            .to_string_lossy(),
    )
}

pub(crate) async fn install_managed_rtk(
    runtime: &dyn AgentRuntime,
    on_status: &(dyn Fn(&str) + Send + Sync),
    signal: Option<&CancellationToken>,
) -> felan_runtime::Result<Status> {
    install_with_digest(runtime, on_status, signal, INSTALLER_SHA256).await
}

pub(super) async fn install_with_digest(
    runtime: &dyn AgentRuntime,
    on_status: &(dyn Fn(&str) + Send + Sync),
    signal: Option<&CancellationToken>,
    digest: &str,
) -> felan_runtime::Result<Status> {
    if !supports_managed_rtk(runtime) {
        return Ok(unavailable(
            "The official RTK installer supports Linux and macOS only; install rtk.exe on PATH manually.",
        ));
    }
    let storage = runtime.storage(StorageScope::Session);
    let relative_script = format!("rtk-optimizer/install-{}.sh", Uuid::new_v4());
    let script_path = join_runtime_path(&storage.root().to_string_lossy(), &relative_script);
    let relative_path = Path::new(&relative_script);
    storage.mkdir(Path::new("rtk-optimizer"), true).await?;

    let attempt = async {
        on_status("Downloading the pinned official RTK installer...");
        let downloaded = execute(runtime, "curl", &[
            "--proto".into(), "=https".into(), "--tlsv1.2".into(), "--fail".into(), "--silent".into(),
            "--show-error".into(), "--location".into(), "--max-filesize".into(), MAX_INSTALLER_BYTES.to_string(),
            INSTALLER_URL.into(), "--output".into(), script_path.clone(),
        ], 30_000, signal).await;
        if !downloaded.as_ref().is_ok_and(successful) {
            return unavailable(format!("Failed to download the official RTK installer: {}", diagnostic(downloaded)));
        }

        let installer = match storage.read_file(relative_path, &FileReadOptions { max_bytes: Some(MAX_INSTALLER_BYTES) }).await {
            Ok(bytes) => bytes,
            Err(error) if error.to_string() == format!("File exceeds maximum size of {MAX_INSTALLER_BYTES} bytes") => return oversized(),
            Err(error) => return unavailable(format!("Managed RTK installation failed: {}", trim_diagnostic(&error.to_string()))),
        };
        if installer.len() > MAX_INSTALLER_BYTES {
            return oversized();
        }
        if hex_digest(&Sha256::digest(&installer)) != digest {
            return unavailable("The RTK installer did not match the reviewed SHA-256 digest; refusing to execute it.");
        }

        on_status(&format!("Installing RTK {MANAGED_RTK_VERSION} in Felan agent storage..."));
        let installed = execute(runtime, "/usr/bin/env", &[
            format!("RTK_VERSION=v{MANAGED_RTK_VERSION}"), format!("RTK_INSTALL_DIR={}", managed_directory(runtime)),
            "/bin/sh".into(), script_path,
        ], 180_000, signal).await;
        if !installed.as_ref().is_ok_and(successful) {
            return unavailable(format!("The official RTK installer failed: {}", diagnostic(installed)));
        }

        let command = managed_executable(runtime);
        let verified = match execute(runtime, &command, &["--version".into()], 5_000, signal).await {
            Ok(verified) if successful(&verified) => verified,
            failed => return unavailable(format!("The managed RTK installation could not be verified: {}", diagnostic(failed))),
        };
        let output = format!("{}\n{}", verified.stdout, verified.stderr);
        let version = parse_version(&output).unwrap_or("no version");
        if version != MANAGED_RTK_VERSION {
            return unavailable(format!("Managed RTK reported {version} instead of {MANAGED_RTK_VERSION}."));
        }
        Status {
            available: true,
            checked_at: Some(SystemTime::now()),
            command: Some(command),
            source: Some("managed"),
            version: Some(trim_diagnostic(first_nonempty(&verified.stdout, &verified.stderr))),
            error: None,
        }
    }.await;
    let _ = storage.remove(relative_path, false).await;
    Ok(attempt)
}

async fn execute(
    runtime: &dyn AgentRuntime,
    command: &str,
    args: &[String],
    timeout: u64,
    signal: Option<&CancellationToken>,
) -> felan_runtime::Result<ExecResult> {
    runtime
        .exec(
            command,
            args,
            &ExecOptions {
                cwd: Some(runtime.cwd().into()),
                timeout: Some(timeout),
                signal: signal.cloned(),
                ..Default::default()
            },
        )
        .await
}

fn successful(result: &ExecResult) -> bool {
    !result.killed && result.code == 0
}

fn unavailable(reason: impl Into<String>) -> Status {
    Status {
        checked_at: Some(SystemTime::now()),
        error: Some(reason.into()),
        ..Default::default()
    }
}

fn oversized() -> Status {
    unavailable(format!(
        "The RTK installer exceeded {MAX_INSTALLER_BYTES} bytes; refusing to execute it."
    ))
}

fn diagnostic(result: felan_runtime::Result<ExecResult>) -> String {
    match result {
        Err(error) => trim_diagnostic(&error.to_string()),
        Ok(result) if result.killed => "command timed out or was terminated".into(),
        Ok(result) => {
            let detail = first_nonempty(&result.stderr, &result.stdout);
            if detail.is_empty() {
                format!("command exited with code {}", result.code)
            } else {
                trim_diagnostic(detail)
            }
        }
    }
}

fn first_nonempty<'a>(first: &'a str, second: &'a str) -> &'a str {
    if first.is_empty() { second } else { first }
}

fn parse_version(output: &str) -> Option<&str> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?:^|[{JS_SPACE}])v?([0-9]+\.[0-9]+\.[0-9]+)(?:[{JS_SPACE}]|$)"
        ))
        .expect("valid version pattern")
    });
    Some(VERSION.captures(output)?.get(1)?.as_str())
}

fn trim_diagnostic(value: &str) -> String {
    static CSI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").expect("valid ANSI CSI pattern"));
    let value = CSI.replace_all(value, "");
    let clean = value
        .split(|c| js_space(c) || matches!(c, '\x00'..='\x1f' | '\x7f'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if clean.is_empty() {
        "no diagnostic output".into()
    } else {
        take_utf16(&clean, 500).into()
    }
}
