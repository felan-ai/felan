use super::*;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

#[async_trait]
pub trait SecretStorage: Send + Sync {
    async fn read(
        &self,
        namespace: &str,
        key: &str,
        signal: CancellationToken,
    ) -> Result<Option<String>>;
    async fn write(
        &self,
        namespace: &str,
        key: &str,
        value: String,
        signal: CancellationToken,
    ) -> Result<()>;
    async fn remove(&self, namespace: &str, key: &str, signal: CancellationToken) -> Result<()>;
}
pub struct SecretBackend {
    storage: Arc<dyn SecretStorage>,
    salt: [u8; 32],
    writes: tokio::sync::Mutex<()>,
}
pub(super) fn secret_error(code: &'static str) -> Error {
    Error::new(
        code,
        match code {
            "conflict" => "Secret version conflict.",
            "unavailable" => "Secret storage is unavailable.",
            _ => "Secret request is invalid.",
        },
    )
}
pub(super) fn valid_identifier(s: &str, limit: usize) -> bool {
    let bytes = s.as_bytes();
    !s.is_empty()
        && s.len() <= limit
        && bytes[0].is_ascii_alphanumeric()
        && bytes[s.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
        && !s.contains("..")
        && !s.to_ascii_lowercase().contains("__proto__")
        && !s
            .split(['.', '_', '-'])
            .any(|s| s.eq_ignore_ascii_case("constructor") || s.eq_ignore_ascii_case("prototype"))
}
impl SecretBackend {
    pub fn new(storage: Arc<dyn SecretStorage>) -> Self {
        Self {
            storage,
            salt: rand::random(),
            writes: Default::default(),
        }
    }
    fn version(&self, namespace: &str, key: &str, value: &str) -> String {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.salt).expect("HMAC accepts a 32-byte key");
        mac.update(felan_json::to_string(&json!([namespace, key, value])).as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }
    pub(super) async fn request(
        &self,
        op: &str,
        p: Value,
        namespaces: Option<&Value>,
        signal: CancellationToken,
    ) -> Result<Value> {
        let invalid = || secret_error("invalid");
        let unavailable = || secret_error("unavailable");
        let ns = p["address"]["namespace"]
            .as_str()
            .filter(|s| valid_identifier(s, 64))
            .ok_or_else(invalid)?;
        let key = p["address"]["key"]
            .as_str()
            .filter(|s| valid_identifier(s, 128))
            .ok_or_else(invalid)?;
        if !namespaces
            .and_then(|o| o["namespaces"].as_array())
            .map_or(ns == "mcp.oauth", |a| a.iter().any(|n| n == ns))
        {
            return Err(unavailable());
        }
        let v = if op == "write" {
            Some(
                p["record"]["value"]
                    .as_str()
                    .filter(|s| s.len() <= 65536)
                    .ok_or_else(invalid)?,
            )
        } else {
            None
        };
        let expected = match op {
            "read" => None,
            "write" => Some(p["record"].get("expectedVersion").ok_or_else(invalid)?),
            "remove" => Some(p.get("expectedVersion").ok_or_else(invalid)?),
            _ => return Err(invalid()),
        };
        if let Some(e) = expected
            && !(op == "write" && e.is_null())
            && !e.as_str().is_some_and(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
        {
            return Err(invalid());
        }
        let _lock = tokio::select! {_=signal.cancelled()=>return Err(unavailable()),l=self.writes.lock()=>l};
        let current = self
            .storage
            .read(ns, key, signal.clone())
            .await
            .map_err(|_| unavailable())?;
        if current.as_ref().is_some_and(|s| s.len() > 65536) || signal.is_cancelled() {
            return Err(unavailable());
        }
        let version = current.as_ref().map(|s| self.version(ns, key, s));
        if op == "read" {
            return Ok(match current {
                Some(value) => json!({"value":value,"version":version}),
                None => Value::Null,
            });
        }
        if expected.and_then(Value::as_str) != version.as_deref() {
            return Err(secret_error("conflict"));
        }
        if let Some(value) = v {
            let version = self.version(ns, key, value);
            self.storage
                .write(ns, key, value.into(), signal)
                .await
                .map_err(|_| unavailable())?;
            Ok(json!({"value":value,"version":version}))
        } else {
            self.storage
                .remove(ns, key, signal)
                .await
                .map_err(|_| unavailable())?;
            Ok(Value::Null)
        }
    }
}
