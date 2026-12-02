use crate::{Error, Result};
use async_trait::async_trait;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, watch};

#[derive(Clone)]
pub struct Cancellation {
    tx: watch::Sender<bool>,
}
impl Default for Cancellation {
    fn default() -> Self {
        let (tx, _) = watch::channel(false);
        Self { tx }
    }
}
impl Cancellation {
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::msg("Secret request aborted."))
        } else {
            Ok(())
        }
    }
    pub(crate) fn check_credential(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::msg("Credential storage request aborted."))
        } else {
            Ok(())
        }
    }
    async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        while !*rx.borrow_and_update() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    }
}

#[async_trait]
pub trait SecretStorage: Send + Sync {
    async fn read(
        &self,
        namespace: &str,
        key: &str,
        cancel: &Cancellation,
    ) -> Result<Option<String>>;
    async fn write(
        &self,
        namespace: &str,
        key: &str,
        value: &str,
        cancel: &Cancellation,
    ) -> Result<()>;
    async fn remove(&self, namespace: &str, key: &str, cancel: &Cancellation) -> Result<()>;
}

#[derive(Clone, Eq, PartialEq)]
pub struct SecretRecord {
    pub value: String,
    pub version: String,
}

type AddressLocks = HashMap<(String, String), Weak<AsyncMutex<()>>>;

impl std::fmt::Debug for SecretRecord {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("SecretRecord").finish_non_exhaustive()
    }
}

pub struct SecretBackend {
    storage: Arc<dyn SecretStorage>,
    salt: [u8; 32],
    locks: Mutex<AddressLocks>,
}
impl SecretBackend {
    pub fn new(storage: Arc<dyn SecretStorage>) -> Arc<Self> {
        let mut salt = [0; 32];
        rand::fill(&mut salt);
        Arc::new(Self {
            storage,
            salt,
            locks: Mutex::new(HashMap::new()),
        })
    }
    async fn lock(
        &self,
        namespace: &str,
        key: &str,
        cancel: &Cancellation,
    ) -> Result<OwnedMutexGuard<()>> {
        let lock = {
            let mut locks = self.locks.lock().map_err(|_| unavailable())?;
            locks.retain(|_, value| value.strong_count() > 0);
            let weak = locks
                .entry((namespace.to_owned(), key.to_owned()))
                .or_default();
            match weak.upgrade() {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(AsyncMutex::new(()));
                    *weak = Arc::downgrade(&lock);
                    lock
                }
            }
        };
        cancel.check()?;
        tokio::select! { biased; _ = cancel.cancelled() => Err(Error::msg("Secret request aborted.")), guard = lock.lock_owned() => { cancel.check()?; Ok(guard) } }
    }
    fn version(&self, namespace: &str, key: &str, value: &str) -> String {
        let message = felan_json::to_string(&serde_json::json!([namespace, key, value]));
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.salt).expect("HMAC accepts a 32-byte key");
        mac.update(message.as_bytes());
        let digest = mac.finalize().into_bytes();
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }
}

pub struct SecretsService {
    backend: Arc<SecretBackend>,
    namespaces: HashSet<String>,
}
impl SecretsService {
    pub fn new(backend: Arc<SecretBackend>, namespaces: &[String]) -> Result<Self> {
        let set: HashSet<_> = namespaces.iter().cloned().collect();
        if namespaces.len() > 64
            || set.len() != namespaces.len()
            || namespaces.iter().any(|n| !valid_identifier(n, 64))
        {
            return Err(invalid());
        }
        Ok(Self {
            backend,
            namespaces: set,
        })
    }
    fn validate(&self, namespace: &str, key: &str, cancel: &Cancellation) -> Result<()> {
        cancel.check()?;
        if !valid_identifier(namespace, 64) || !valid_identifier(key, 128) {
            return Err(invalid());
        }
        if !self.namespaces.contains(namespace) {
            return Err(unavailable());
        }
        Ok(())
    }
    async fn stored(
        &self,
        namespace: &str,
        key: &str,
        cancel: &Cancellation,
    ) -> Result<Option<String>> {
        let result = self.backend.storage.read(namespace, key, cancel).await;
        cancel.check()?;
        let value = result.map_err(|_| unavailable())?;
        if value.as_ref().is_some_and(|v| v.len() > 64 * 1024) {
            return Err(unavailable());
        }
        Ok(value)
    }
    pub async fn read(
        &self,
        namespace: &str,
        key: &str,
        cancel: &Cancellation,
    ) -> Result<Option<SecretRecord>> {
        self.validate(namespace, key, cancel)?;
        let _guard = self.backend.lock(namespace, key, cancel).await?;
        Ok(self
            .stored(namespace, key, cancel)
            .await?
            .map(|value| SecretRecord {
                version: self.backend.version(namespace, key, &value),
                value,
            }))
    }
    pub async fn write(
        &self,
        namespace: &str,
        key: &str,
        value: &str,
        expected_version: Option<&str>,
        cancel: &Cancellation,
    ) -> Result<SecretRecord> {
        self.validate(namespace, key, cancel)?;
        if value.len() > 64 * 1024 || expected_version.is_some_and(|v| !valid_version(v)) {
            return Err(invalid());
        }
        let _guard = self.backend.lock(namespace, key, cancel).await?;
        let current = self.stored(namespace, key, cancel).await?;
        if match (expected_version, current) {
            (None, None) => false,
            (Some(expected), Some(current)) => {
                self.backend.version(namespace, key, &current) != expected
            }
            _ => true,
        } {
            return Err(conflict());
        }
        cancel.check()?;
        let record = SecretRecord {
            value: value.to_owned(),
            version: self.backend.version(namespace, key, value),
        };
        let result = self
            .backend
            .storage
            .write(namespace, key, value, cancel)
            .await;
        if result.is_err() {
            cancel.check()?;
            return Err(unavailable());
        }
        Ok(record)
    }
    pub async fn remove(
        &self,
        namespace: &str,
        key: &str,
        expected_version: &str,
        cancel: &Cancellation,
    ) -> Result<()> {
        self.validate(namespace, key, cancel)?;
        if !valid_version(expected_version) {
            return Err(invalid());
        }
        let _guard = self.backend.lock(namespace, key, cancel).await?;
        let current = self.stored(namespace, key, cancel).await?;
        if current
            .as_ref()
            .is_none_or(|value| self.backend.version(namespace, key, value) != expected_version)
        {
            return Err(conflict());
        }
        cancel.check()?;
        let result = self.backend.storage.remove(namespace, key, cancel).await;
        if result.is_err() {
            cancel.check()?;
            return Err(unavailable());
        }
        Ok(())
    }
}
fn valid_identifier(value: &str, limit: usize) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() > limit
        || !bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        || !bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        || value.contains("..")
    {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    !lower.contains("__proto__")
        && !lower
            .split(['.', '_', '-'])
            .any(|s| matches!(s, "constructor" | "prototype"))
}
fn valid_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
pub enum SecretError {
    #[error("Secret request is invalid.")]
    Invalid,
    #[error("Secret storage is unavailable.")]
    Unavailable,
    #[error("Secret version conflict.")]
    Conflict,
}
impl SecretError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Unavailable => "unavailable",
            Self::Conflict => "conflict",
        }
    }
}
fn invalid() -> Error {
    SecretError::Invalid.into()
}
fn unavailable() -> Error {
    SecretError::Unavailable.into()
}
fn conflict() -> Error {
    SecretError::Conflict.into()
}
