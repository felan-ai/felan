use async_trait::async_trait;
use felan_daemon::{Error, Result, provider::SecretStorage};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

pub(crate) fn backend(
    fixture: bool,
    agent: &Path,
    trial_namespace: Option<String>,
) -> Arc<dyn SecretStorage> {
    if fixture {
        let remote_file = (std::env::var_os("FELAN_DAEMON_FIXTURE_REMOTE_SECRET").as_deref()
            == Some("1".as_ref()))
        .then(|| agent.join("fixture-remote-credential"));
        Arc::new(Fixture {
            values: Mutex::default(),
            remote_file,
        })
    } else {
        #[cfg(not(target_os = "macos"))]
        let _ = trial_namespace;
        Arc::new(Native {
            #[cfg(target_os = "macos")]
            trial_namespace,
        })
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

struct Native {
    #[cfg(target_os = "macos")]
    trial_namespace: Option<String>,
}

#[cfg(any(test, target_os = "macos"))]
fn service_name(trial_namespace: Option<&str>, namespace: &str) -> String {
    match trial_namespace {
        // A colon cannot occur in a credential namespace accepted by TypeScript or a Rust fixture.
        Some(trial) => format!("felan.{trial}:{namespace}"),
        None => format!("felan.{namespace}"),
    }
}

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
            service_name(self.trial_namespace.as_deref(), namespace),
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
        keychain(
            service_name(self.trial_namespace.as_deref(), namespace),
            key,
            signal,
            move |service, key| {
                set_generic_password(service, key, value.as_bytes()).map_err(|_| unavailable())
            },
        )
        .await
    }

    async fn remove(&self, namespace: &str, key: &str, signal: CancellationToken) -> Result<()> {
        use security_framework::passwords::delete_generic_password;
        keychain(
            service_name(self.trial_namespace.as_deref(), namespace),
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
    service: String,
    key: &str,
    signal: CancellationToken,
    operation: impl FnOnce(&str, &str) -> Result<T> + Send + 'static,
) -> Result<T> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use felan_daemon::target::resolve_trial_target;

    #[test]
    fn trial_services_are_separate_from_recorded_typescript_addresses() {
        let cases = felan_json::parse(include_str!("../tests/trial/services.json")).unwrap();
        let fixture = tempfile::tempdir_in("/tmp").unwrap();
        let a = fixture.path().join("a");
        let b = fixture.path().join("b");
        let alias = fixture.path().join("alias");
        std::fs::create_dir(&a).unwrap();
        std::os::unix::fs::symlink(&a, &alias).unwrap();
        let namespace = |p: &Path| resolve_trial_target(p).unwrap().namespace_id().to_owned();
        let trial_a = namespace(&a);
        assert_eq!(trial_a, namespace(&alias));
        let trial_b = namespace(&b);
        assert_ne!(trial_a, trial_b);
        for case in cases.as_array().unwrap() {
            let namespace = case["namespace"].as_str().unwrap();
            let entries = case["entries"].as_array().unwrap();
            if entries.is_empty() {
                assert!(namespace.contains(':') && case["error"].is_string());
            } else {
                assert_eq!(entries[0]["service"], service_name(None, namespace));
                assert_eq!(entries[0]["account"], case["account"]);
                let a = service_name(Some(&trial_a), namespace);
                assert!(a.contains(':'));
                assert_ne!(a, service_name(Some(&trial_b), namespace));
                assert_ne!(a, entries[0]["service"].as_str().unwrap());
            }
        }
    }
}
