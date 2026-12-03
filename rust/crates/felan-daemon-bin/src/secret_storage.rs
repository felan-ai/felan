use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    provider::{SecretBackend, SecretStorage},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

pub(crate) fn backend(fixture: bool) -> Arc<SecretBackend> {
    let storage: Arc<dyn SecretStorage> = if fixture {
        Arc::new(Fixture::default())
    } else {
        Arc::new(Native)
    };
    Arc::new(SecretBackend::new(storage))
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

#[derive(Default)]
struct Fixture(Mutex<HashMap<(String, String), String>>);

#[async_trait]
impl SecretStorage for Fixture {
    async fn read(
        &self,
        namespace: &str,
        key: &str,
        signal: CancellationToken,
    ) -> Result<Option<String>> {
        check(&signal)?;
        Ok(self
            .0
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
        self.0
            .lock()
            .map_err(|_| unavailable())?
            .insert((namespace.into(), key.into()), value);
        Ok(())
    }

    async fn remove(&self, namespace: &str, key: &str, signal: CancellationToken) -> Result<()> {
        check(&signal)?;
        self.0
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
