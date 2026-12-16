use super::{RemoteVoiceEngine, connect_control};
use crate::{
    VoiceError, VoiceResult,
    endpoint::{ControlTarget, absolute, path_stat},
    error,
};
use async_trait::async_trait;
use nix::{fcntl::OFlag, unistd::geteuid};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    sync::Arc,
    time::Duration,
};

#[async_trait]
pub trait Launcher: Send + Sync {
    async fn launch(&self, agent_dir: &Path, log: File) -> VoiceResult<()>;
}
pub fn open_voice_log(agent_dir: &Path) -> VoiceResult<File> {
    let directory = agent_dir.join("logs");
    let path = directory.join("voice.log");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .map_err(error)?;
    let stat = fs::symlink_metadata(&directory).map_err(error)?;
    if !stat.is_dir() || stat.uid() != geteuid().as_raw() || stat.mode() & 0o022 != 0 {
        return Err(VoiceError(
            "Voice log directory must be owned and not writable by other users.".into(),
        ));
    }
    let valid = |stat: &fs::Metadata| {
        stat.is_file() && stat.nlink() == 1 && stat.uid() == geteuid().as_raw()
    };
    if path_stat(&path)?.as_ref().is_some_and(|s| !valid(s)) {
        return Err(VoiceError(
            "Voice log must be an owned regular file with one link.".into(),
        ));
    }
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits())
        .open(path)
        .map_err(error)?;
    if !valid(&file.metadata().map_err(error)?) {
        return Err(VoiceError(
            "Voice log must be an owned regular file with one link.".into(),
        ));
    }
    Ok(file)
}
pub async fn ensure_engine(
    target: &ControlTarget,
    launcher: &dyn Launcher,
) -> VoiceResult<Arc<RemoteVoiceEngine>> {
    ensure_engine_with_timeout(target, launcher, Duration::from_secs(10)).await
}
pub async fn ensure_engine_with_timeout(
    target: &ControlTarget,
    launcher: &dyn Launcher,
    timeout: Duration,
) -> VoiceResult<Arc<RemoteVoiceEngine>> {
    let agent_dir = absolute(&target.agent_dir)?;
    let log_path = agent_dir.join("logs/voice.log");
    let deadline = tokio::time::Instant::now() + timeout;
    let result = async {
        let mut target = target.clone();
        target.agent_dir = agent_dir;
        target.handshake_timeout = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .max(Duration::from_millis(1));
        if let Some(engine) = connect_control(&target).await? {
            return Ok(Some(engine));
        }
        launcher
            .launch(&target.agent_dir, open_voice_log(&target.agent_dir)?)
            .await?;
        while tokio::time::Instant::now() < deadline {
            target.handshake_timeout = deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .max(Duration::from_millis(1));
            if let Some(engine) = connect_control(&target).await? {
                return Ok(Some(engine));
            }
            tokio::time::sleep_until(
                deadline.min(tokio::time::Instant::now() + Duration::from_millis(50)),
            )
            .await;
        }
        Ok::<_, VoiceError>(None)
    }
    .await;
    match result {
        Ok(Some(engine)) => Ok(engine),
        Ok(None) => Err(VoiceError(format!(
            "Voice engine did not become ready within {} ms. See {}.",
            timeout.as_millis(),
            log_path.display()
        ))),
        Err(_) => Err(VoiceError(format!(
            "Could not start or connect to the voice engine. See {}.",
            log_path.display()
        ))),
    }
}
