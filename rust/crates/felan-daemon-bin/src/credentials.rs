use async_trait::async_trait;
use felan_auth::resolve::{ProcessContext, config_value};
use felan_ext_discretestack::{Credential, CredentialLookup, data::DISCRETESTACK_PROVIDER_ID};
use felan_extension::Result;
use nix::{
    errno::Errno,
    fcntl::{OFlag, openat},
    libc,
    sys::stat::Mode,
};
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::Arc,
};

const MAX_BYTES: u64 = 1024 * 1024;
const READ_FAILED: &str = "Stored provider credentials could not be read.";
const INVALID: &str = "Stored provider credentials are invalid.";

pub(crate) struct StoredCredentials(Arc<File>);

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
        tokio::task::spawn_blocking(move || read(&directory))
            .await
            .map_err(|_| READ_FAILED)?
    }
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
    let mut credential: Credential = serde_json::from_value(row).map_err(|_| INVALID)?;
    if let Credential::ApiKey { key, env } = &mut credential {
        let overlay = serde_json::to_value(env).map_err(|_| INVALID)?;
        *key = config_value(key, &overlay, &ProcessContext)
            .map_err(|_| INVALID)?
            .unwrap_or_default();
    }
    Ok(Some(credential))
}

#[cfg(test)]
mod tests;
