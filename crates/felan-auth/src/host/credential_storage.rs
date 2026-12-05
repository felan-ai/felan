use std::sync::Arc;

use async_trait::async_trait;

use super::secrets::{Cancellation, SecretStorage};
use crate::{Error, Result};

#[async_trait]
pub trait CredentialEntry: Send + Sync {
    async fn read(&self, cancel: &Cancellation) -> Result<Option<String>>;
    async fn write(&self, value: &str, cancel: &Cancellation) -> Result<()>;
    async fn remove(&self, cancel: &Cancellation) -> Result<()>;
}

#[async_trait]
pub trait CredentialFactory: Send + Sync {
    async fn create(&self, service: &str, account: &str) -> Result<Box<dyn CredentialEntry>>;
}

pub struct CredentialStorage {
    factory: Arc<dyn CredentialFactory>,
}

impl CredentialStorage {
    pub fn new(factory: Arc<dyn CredentialFactory>) -> Self {
        Self { factory }
    }

    async fn entry(
        &self,
        namespace: &str,
        key: &str,
        cancel: &Cancellation,
    ) -> Result<Box<dyn CredentialEntry>> {
        cancel.check_credential()?;
        if !valid_identifier(namespace, 128) || !valid_identifier(key, 256) {
            return Err(Error::msg("Invalid credential storage address."));
        }
        let entry = self
            .factory
            .create(&format!("felan.{namespace}"), key)
            .await?;
        cancel.check_credential()?;
        Ok(entry)
    }
}

fn valid_identifier(value: &str, limit: usize) -> bool {
    value.len() <= limit
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && !matches!(value, "constructor" | "prototype" | "__proto__")
}

#[async_trait]
impl SecretStorage for CredentialStorage {
    async fn read(
        &self,
        namespace: &str,
        key: &str,
        cancel: &Cancellation,
    ) -> Result<Option<String>> {
        let result: Result<Option<String>> = async {
            let value = self
                .entry(namespace, key, cancel)
                .await?
                .read(cancel)
                .await?;
            cancel.check_credential()?;
            Ok(value)
        }
        .await;
        result.map_err(|_| {
            if cancel.is_cancelled() {
                Error::msg("Credential storage request aborted.")
            } else {
                Error::msg("Credential storage read failed.")
            }
        })
    }

    async fn write(
        &self,
        namespace: &str,
        key: &str,
        value: &str,
        cancel: &Cancellation,
    ) -> Result<()> {
        let result = async {
            if value.len() > 64 * 1024 {
                return Err(Error::msg("Invalid credential storage value."));
            }
            self.entry(namespace, key, cancel)
                .await?
                .write(value, cancel)
                .await
        }
        .await;
        result.map_err(|_| {
            if cancel.is_cancelled() {
                Error::msg("Credential storage request aborted.")
            } else {
                Error::msg("Credential storage write failed.")
            }
        })
    }

    async fn remove(&self, namespace: &str, key: &str, cancel: &Cancellation) -> Result<()> {
        let result = async {
            self.entry(namespace, key, cancel)
                .await?
                .remove(cancel)
                .await
        }
        .await;
        result.map_err(|_| {
            if cancel.is_cancelled() {
                Error::msg("Credential storage request aborted.")
            } else {
                Error::msg("Credential storage removal failed.")
            }
        })
    }
}
