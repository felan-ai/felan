#[cfg(unix)]
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

pub const OWNER_ENTRY_ARG: &str = "--internal-voice-owner";

#[cfg(unix)]
pub struct VoiceLauncher {
    pub runtime: Option<PathBuf>,
}

#[cfg(unix)]
#[async_trait::async_trait]
impl felan_voice_runtime::control::Launcher for VoiceLauncher {
    async fn launch(
        &self,
        agent_dir: &Path,
        log: std::fs::File,
    ) -> felan_voice_protocol::VoiceResult<()> {
        let error = |error: std::io::Error| felan_voice_protocol::VoiceError(error.to_string());
        let mut command = tokio::process::Command::new(std::env::current_exe().map_err(error)?);
        command.args([OWNER_ENTRY_ARG, "voice", "--background"]);
        if let Some(runtime) = &self.runtime {
            command.arg("--daemon-runtime").arg(runtime);
        }
        command
            .env("FELAN_AGENT_DIR", agent_dir)
            .env_remove("FELAN_RESTART_DAEMON")
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(error)?)
            .stderr(log);
        let mut child = command.spawn().map_err(error)?;
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(())
    }
}
