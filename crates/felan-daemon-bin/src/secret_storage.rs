use async_trait::async_trait;
use felan_daemon::{Error, Result, provider::SecretStorage};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

pub(crate) fn backend(fixture: bool, agent: &Path) -> Arc<dyn SecretStorage> {
    if fixture {
        let remote_file = (std::env::var_os("FELAN_DAEMON_FIXTURE_REMOTE_SECRET").as_deref()
            == Some("1".as_ref()))
        .then(|| agent.join("fixture-remote-credential"));
        Arc::new(Fixture {
            values: Mutex::default(),
            remote_file,
        })
    } else {
        Arc::new(Native)
    }
}

fn unavailable() -> Error {
    Error::new("unavailable", "Secret storage is unavailable.")
}

fn check(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        Err(unavailable())
    } else {
        Ok(())
    }
}

struct Fixture {
    values: Mutex<HashMap<(String, String), String>>,
    remote_file: Option<PathBuf>,
}
impl Fixture {
    fn remote_file(&self, namespace: &str, key: &str) -> Option<&Path> {
        if (namespace, key) == ("remote", "pat") {
            self.remote_file.as_deref()
        } else {
            None
        }
    }
}

#[async_trait]
impl SecretStorage for Fixture {
    async fn read(
        &self,
        namespace: &str,
        key: &str,
        signal: CancellationToken,
    ) -> Result<Option<String>> {
        check(&signal)?;
        if let Some(path) = self.remote_file(namespace, key) {
            return match std::fs::read_to_string(path) {
                Ok(value) => Ok(Some(value)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(_) => Err(unavailable()),
            };
        }
        Ok(self
            .values
            .lock()
            .map_err(|_| unavailable())?
            .get(&(namespace.into(), key.into()))
            .cloned())
    }

    async fn write(
        &self,
        namespace: &str,
        key: &str,
        value: String,
        signal: CancellationToken,
    ) -> Result<()> {
        check(&signal)?;
        if let Some(path) = self.remote_file(namespace, key) {
            use std::{io::Write, os::unix::fs::OpenOptionsExt};
            return std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(nix::libc::O_NOFOLLOW)
                .open(path)
                .and_then(|mut file| file.write_all(value.as_bytes()))
                .map_err(|_| unavailable());
        }
        self.values
            .lock()
            .map_err(|_| unavailable())?
            .insert((namespace.into(), key.into()), value);
        Ok(())
    }

    async fn remove(&self, namespace: &str, key: &str, signal: CancellationToken) -> Result<()> {
        check(&signal)?;
        if let Some(path) = self.remote_file(namespace, key) {
            return match std::fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(_) => Err(unavailable()),
            };
        }
        self.values
            .lock()
            .map_err(|_| unavailable())?
            .remove(&(namespace.into(), key.into()));
        Ok(())
    }
}

struct Native;

#[cfg(target_os = "macos")]
#[async_trait]
impl SecretStorage for Native {
    async fn read(
        &self,
        namespace: &str,
        key: &str,
        signal: CancellationToken,
    ) -> Result<Option<String>> {
        use security_framework::passwords::get_generic_password;
        keychain(
            namespace,
            key,
            signal,
            |service, key| match get_generic_password(service, key) {
                Ok(value) => String::from_utf8(value)
                    .map(Some)
                    .map_err(|_| unavailable()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                Err(_) => Err(unavailable()),
            },
        )
        .await
    }

    async fn write(
        &self,
        namespace: &str,
        key: &str,
        value: String,
        signal: CancellationToken,
    ) -> Result<()> {
        use security_framework::passwords::set_generic_password;
        keychain(namespace, key, signal, move |service, key| {
            set_generic_password(service, key, value.as_bytes()).map_err(|_| unavailable())
        })
        .await
    }

    async fn remove(&self, namespace: &str, key: &str, signal: CancellationToken) -> Result<()> {
        use security_framework::passwords::delete_generic_password;
        keychain(
            namespace,
            key,
            signal,
            |service, key| match delete_generic_password(service, key) {
                Ok(()) => Ok(()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
                Err(_) => Err(unavailable()),
            },
        )
        .await
    }
}

#[cfg(target_os = "macos")]
const ITEM_NOT_FOUND: i32 = -25300;

#[cfg(target_os = "macos")]
async fn keychain<T: Send + 'static>(
    namespace: &str,
    key: &str,
    signal: CancellationToken,
    operation: impl FnOnce(&str, &str) -> Result<T> + Send + 'static,
) -> Result<T> {
    let service = format!("felan.{namespace}");
    let key = key.to_owned();
    tokio::task::spawn_blocking(move || {
        check(&signal)?;
        let result = operation(&service, &key)?;
        check(&signal)?;
        Ok(result)
    })
    .await
    .map_err(|_| unavailable())?
}

#[cfg(not(target_os = "macos"))]
#[async_trait]
impl SecretStorage for Native {
    async fn read(&self, _: &str, _: &str, _: CancellationToken) -> Result<Option<String>> {
        Err(unavailable())
    }
    async fn write(&self, _: &str, _: &str, _: String, _: CancellationToken) -> Result<()> {
        Err(unavailable())
    }
    async fn remove(&self, _: &str, _: &str, _: CancellationToken) -> Result<()> {
        Err(unavailable())
    }
}
