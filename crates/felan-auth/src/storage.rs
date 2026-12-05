use crate::{Error, Result};
use serde_json::{Map, Value};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    future::Future,
    io::{self, Write},
    path::{Path, PathBuf},
};

mod lock;

#[derive(Debug)]
pub struct AuthStorage {
    path: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CredentialInfo {
    pub provider_id: String,
    pub credential_type: String,
}

impl AuthStorage {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Reads the stored credential without resolving API key templates or commands.
    pub async fn read(&self, provider: &str) -> Result<Option<Value>> {
        let file = self.lock().await?;
        file.lease
            .with_current(|| Ok(load(&file.path)?.swap_remove(provider)))
    }

    /// Reads only the legacy gateway configurations, without opening the store for writes.
    pub fn legacy_radius_configs(&self) -> Result<Map<String, Value>> {
        Ok(load(&self.path)?
            .into_iter()
            .filter_map(|(id, mut credential)| {
                if credential["type"] != "oauth" {
                    return None;
                }
                let config = credential.as_object_mut()?.shift_remove("gatewayConfig")?;
                config.is_object().then_some((id, config))
            })
            .collect())
    }

    pub async fn snapshot(&self) -> Result<Map<String, Value>> {
        let file = self.lock().await?;
        file.lease.with_current(|| load(&file.path))
    }

    pub async fn list(&self) -> Result<Vec<CredentialInfo>> {
        let file = self.lock().await?;
        file.lease.with_current(|| {
            load(&file.path)?
                .into_iter()
                .map(|(provider_id, value)| {
                    let credential_type = value["type"].as_str().ok_or_else(|| {
                        Error::msg("Invalid auth.json: expected a credential type")
                    })?;
                    Ok(CredentialInfo {
                        provider_id,
                        credential_type: credential_type.to_owned(),
                    })
                })
                .collect()
        })
    }

    /// Holds the file lock while the callback runs. `None` keeps and returns the current value.
    pub async fn modify<F, Fut>(&self, provider: &str, update: F) -> Result<Option<Value>>
    where
        F: FnOnce(Option<Value>) -> Fut,
        Fut: Future<Output = Result<Option<Value>>>,
    {
        let file = self.lock().await?;
        let mut data = file.lease.with_current(|| load(&file.path))?;
        let current = data.get(provider).cloned();
        let next = update(current.clone()).await?;
        file.lease.with_current(|| {
            if let Some(next) = next {
                data.insert(provider.to_owned(), next.clone());
                save(&file.path, data)?;
                if next["type"] == "api_key"
                    && let Some(key) = next["key"].as_str()
                {
                    crate::resolve::forget_command(key);
                }
                Ok(Some(next))
            } else {
                Ok(current)
            }
        })
    }

    pub async fn delete(&self, provider: &str) -> Result<()> {
        let file = self.lock().await?;
        file.lease.with_current(|| {
            let mut data = load(&file.path)?;
            data.shift_remove(provider);
            save(&file.path, data)
        })
    }

    async fn lock(&self) -> Result<LockedFile> {
        let path = std::path::absolute(&self.path)?;
        if let Some(parent) = path.parent() {
            let mut builder = DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(parent)?;
        }
        let initialize = !path.try_exists()?;
        if initialize {
            // Pi needs the file to exist to resolve its lock path. Never truncate before locking.
            write_options().append(true).open(&path)?;
        }
        let path = path.canonicalize()?;
        let lease = lock::Lease::acquire(&path).await?;
        if initialize {
            lease.with_current(|| {
                if fs::metadata(&path)?.len() == 0 {
                    write_options().append(true).open(&path)?.write_all(b"{}")?;
                }
                Ok(())
            })?;
        }
        Ok(LockedFile { path, lease })
    }
}

struct LockedFile {
    path: PathBuf,
    lease: lock::Lease,
}

fn load(path: &Path) -> Result<Map<String, Value>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(err) => return Err(err.into()),
    };
    if bytes.is_empty() {
        return Ok(Map::new());
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    match felan_json::parse(text)? {
        Value::Object(data) => Ok(data),
        _ => Err(Error::msg("Invalid auth.json: expected an object")),
    }
}

fn save(path: &Path, data: Map<String, Value>) -> Result<()> {
    let mut value = Value::Object(data);
    felan_json::order_keys(&mut value);
    let encoded = felan_json::to_string_pretty(&value);
    write_options()
        .truncate(true)
        .open(path)?
        .write_all(encoded.as_bytes())?;
    Ok(())
}

fn write_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}
