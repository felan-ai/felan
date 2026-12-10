use async_trait::async_trait;
use felan_auth::resolve::{ProcessContext, config_value, remember_command, remembered_command};
use felan_catalog::registry::ModelRegistry;
use felan_daemon::provider::LocalNativeModelProvider;
use felan_ext_discretestack::{
    Credential, CredentialLookup, LOGIN_NAME, create_discrete_stack_provider,
    data::{DISCRETESTACK_API_KEY_ENV, DISCRETESTACK_PROVIDER_ID, DISCRETESTACK_PROVIDER_NAME},
};
use felan_extension::{Extension, Init, Result};
use nix::{
    errno::Errno,
    fcntl::{OFlag, openat},
    libc,
    sys::stat::Mode,
};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::io::AsyncReadExt;

const MAX_BYTES: u64 = 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const READ_FAILED: &str = "Stored provider credentials could not be read.";
const INVALID: &str = "Stored provider credentials are invalid.";

pub(crate) struct StoredCredentials(Arc<File>);

pub(crate) struct DiscreteStackSessionProvider(pub Arc<StoredCredentials>);

#[async_trait]
impl Extension for DiscreteStackSessionProvider {
    fn name(&self) -> &str {
        "@felan-ai/ext-discretestack"
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let mut provider =
            create_discrete_stack_provider(init.api.runtime.clone(), Some(self.0.clone()));
        if let Some(catalog) = overlay_catalog(&Path::new(&init.api.agent_dir).join("models.json"))
        {
            let _ = provider.apply_model_overlays(&catalog);
        }
        init.api.registration.register_provider(Arc::new(provider))
    }
}

fn overlay_catalog(path: &Path) -> Option<ModelRegistry> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let plain = text.strip_prefix('\u{feff}').unwrap_or(&text);
    // The full loader also accepts comments and trailing commas. A failed parse cannot rule out an overlay.
    if felan_json::parse(plain)
        .is_ok_and(|config| config["providers"].get(DISCRETESTACK_PROVIDER_ID).is_none())
    {
        return None;
    }
    Some(ModelRegistry::from_json(&text, path))
}

pub(crate) fn discretestack_host_provider(
    credentials: Arc<StoredCredentials>,
) -> LocalNativeModelProvider {
    LocalNativeModelProvider {
        setting: DISCRETESTACK_PROVIDER_ID,
        name: DISCRETESTACK_PROVIDER_NAME,
        api_key_name: LOGIN_NAME,
        api_key_env: DISCRETESTACK_API_KEY_ENV,
        create: Arc::new(move |runtime| {
            Arc::new(create_discrete_stack_provider(
                runtime,
                Some(credentials.clone()),
            ))
        }),
    }
}

impl StoredCredentials {
    pub(crate) fn open(agent_dir: &Path) -> io::Result<Self> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(agent_dir)
            .map(|file| Self(Arc::new(file)))
    }
}

#[async_trait]
impl CredentialLookup for StoredCredentials {
    async fn read(&self) -> Result<Option<Credential>> {
        let directory = self.0.clone();
        let mut credential = tokio::task::spawn_blocking(move || read(&directory))
            .await
            .map_err(|_| READ_FAILED)??;
        if let Some(Credential::ApiKey { key, env }) = &mut credential {
            let resolved = match key.strip_prefix('!') {
                Some(command) => command_output(command).await,
                None => {
                    let overlay = serde_json::to_value(&*env).map_err(|_| INVALID)?;
                    config_value(key, &overlay, &ProcessContext).map_err(|_| INVALID)?
                }
            };
            *key = resolved.unwrap_or_default();
        }
        Ok(credential)
    }
}

/// The output of a key stored as `!command`. Pi runs such a command once per process with a
/// ten second limit and at most 1 MiB of output, and treats failure and empty output alike.
async fn command_output(command: &str) -> Option<String> {
    if let Some(result) = remembered_command(command) {
        return result;
    }
    let run = async {
        let mut child = tokio::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut bytes = Vec::new();
        child
            .stdout
            .take()?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        if bytes.len() as u64 > MAX_BYTES || !child.wait().await.ok()?.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    let output = tokio::time::timeout(COMMAND_TIMEOUT, run)
        .await
        .ok()
        .flatten();
    remember_command(command, output.as_deref())
}

fn read(directory: &File) -> Result<Option<Credential>> {
    let fd = match openat(
        directory,
        "auth.json",
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::ENOENT) => return Ok(None),
        Err(_) => return Err(READ_FAILED.into()),
    };
    let file = File::from(fd);
    let stat = file.metadata().map_err(|_| READ_FAILED)?;
    if !stat.is_file() || stat.nlink() != 1 || stat.len() > MAX_BYTES {
        return Err(READ_FAILED.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| READ_FAILED)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(READ_FAILED.into());
    }
    if bytes.is_empty() {
        return Ok(None);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| INVALID)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Value::Object(mut rows) = felan_json::parse(text).map_err(|_| INVALID)? else {
        return Err(INVALID.into());
    };
    let Some(row) = rows.swap_remove(DISCRETESTACK_PROVIDER_ID) else {
        return Ok(None);
    };
    serde_json::from_value(row)
        .map(Some)
        .map_err(|_| INVALID.into())
}

#[cfg(test)]
mod tests;
