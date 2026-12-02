use std::path::Path;

use felan_runtime::{
    AgentRuntime, ExecOptions, ExecResult, FileReadOptions, ShellFlavor, ShellOptions, StorageScope,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    client::{CODEBASE_MEMORY_VERSION, Invocation, MAX_OUTPUT_BYTES, detect},
    runtime_path::{BIN_PATH, join_runtime_path, shell_quote, truncate_utf16},
};

const INSTALLER_URL: &str = "https://raw.githubusercontent.com/DeusData/codebase-memory-mcp/8972ea69c6ad94b1ef1d4ffbf0a92d78d2db1798/install.sh";
const INSTALLER_SHA256: &str = "13049c7cc51bc508d68b8ecb8a9fd9574ecb7c6f2c9dd5a19bf7d4c187321145";
const INSTALLER_LIMIT: usize = 128 * 1024;

pub async fn install_managed_codebase_memory(
    runtime: &dyn AgentRuntime,
    mut on_status: impl FnMut(&str),
) -> Result<Invocation, String> {
    let session = runtime.storage(StorageScope::Session);
    let agent = runtime.storage(StorageScope::Agent);
    let install_id = Uuid::new_v4();
    let relative_script = format!("codebase-memory/install-{install_id}.sh");
    let relative_home = format!("codebase-memory/install-home-{install_id}");
    let session_root = session.root().to_string_lossy();
    let script = join_runtime_path(&session_root, &relative_script);
    let home = join_runtime_path(&session_root, &relative_home);
    let bin = join_runtime_path(&agent.root().to_string_lossy(), BIN_PATH);

    let result = async {
        session.mkdir(Path::new("codebase-memory"), true).await.map_err(|error| error.to_string())?;
        session.mkdir(Path::new(&relative_home), true).await.map_err(|error| error.to_string())?;
        agent.mkdir(Path::new(BIN_PATH), true).await.map_err(|error| error.to_string())?;
        on_status("Downloading the pinned Codebase Memory installer...");
        let downloaded = runtime.exec("curl", &[
            "--proto".into(), "=https".into(), "--tlsv1.2".into(), "--fail".into(),
            "--silent".into(), "--show-error".into(), "--location".into(),
            "--max-filesize".into(), INSTALLER_LIMIT.to_string(), INSTALLER_URL.into(),
            "--output".into(), script.clone(),
        ], &ExecOptions {
            cwd: Some(runtime.cwd().to_path_buf()),
            timeout: Some(30_000),
            max_output_bytes: Some(64 * 1024),
            ..ExecOptions::default()
        }).await.map_err(|error| error.to_string())?;
        require_success(downloaded, "download failed")?;
        let bytes = session.read_file(Path::new(&relative_script), &FileReadOptions {
            max_bytes: Some(INSTALLER_LIMIT + 1),
        }).await.map_err(|error| error.to_string())?;
        if bytes.len() > INSTALLER_LIMIT || hex::encode(Sha256::digest(&bytes)) != INSTALLER_SHA256 {
            return Err("Installer SHA-256 mismatch; refusing to execute it.".into());
        }
        on_status(&format!("Installing Codebase Memory {CODEBASE_MEMORY_VERSION} in Felan agent storage..."));
        let installed = runtime.shell(&format!("/bin/bash {} --dir {} --skip-config", shell_quote(&script), shell_quote(&bin)), &ShellOptions {
            exec: ExecOptions {
                cwd: Some(runtime.cwd().to_path_buf()),
                timeout: Some(180_000),
                max_output_bytes: Some(MAX_OUTPUT_BYTES),
                ..ExecOptions::default()
            },
            env: [
                ("CBM_CACHE_DIR".into(), join_runtime_path(&home, "cache")),
                ("CBM_DOWNLOAD_URL".into(), format!("https://github.com/DeusData/codebase-memory-mcp/releases/download/v{CODEBASE_MEMORY_VERSION}")),
                ("HOME".into(), home),
            ].into(),
            shell_flavor: ShellFlavor::Posix,
        }).await.map_err(|error| error.to_string())?;
        require_success(installed, "installer failed")
    }.await;

    let _ = tokio::join!(
        session.remove(Path::new(&relative_script), false),
        session.remove(Path::new(&relative_home), true),
    );
    result.map_err(|reason| {
        format!(
            "Managed Codebase Memory installation failed: {}",
            truncate_utf16(&reason, 500)
        )
    })?;
    detect(runtime).await
}

fn require_success(result: ExecResult, fallback: &str) -> Result<(), String> {
    if result.code == 0 && !result.killed {
        Ok(())
    } else if !result.stderr.is_empty() {
        Err(result.stderr)
    } else if !result.stdout.is_empty() {
        Err(result.stdout)
    } else {
        Err(fallback.into())
    }
}
