use async_trait::async_trait;
use felan_auth::{
    Error, Result,
    host::{
        credential_storage::{CredentialEntry, CredentialFactory, CredentialStorage},
        secrets::{Cancellation, SecretBackend, SecretStorage, SecretsService},
        subscription::{
            Auth, CachedUsage, ModelRuntime, UsageCache, UsageHttp, UsageRequest, UsageResponse,
            UsageResult, fetch_usage,
        },
    },
};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

#[derive(Default)]
struct Memory {
    values: Mutex<HashMap<(String, String), String>>,
}
#[async_trait]
impl SecretStorage for Memory {
    async fn read(&self, n: &str, k: &str, _: &Cancellation) -> Result<Option<String>> {
        Ok(self
            .values
            .lock()
            .unwrap()
            .get(&(n.into(), k.into()))
            .cloned())
    }
    async fn write(&self, n: &str, k: &str, value: &str, _: &Cancellation) -> Result<()> {
        self.values
            .lock()
            .unwrap()
            .insert((n.into(), k.into()), value.into());
        Ok(())
    }
    async fn remove(&self, n: &str, k: &str, _: &Cancellation) -> Result<()> {
        self.values.lock().unwrap().remove(&(n.into(), k.into()));
        Ok(())
    }
}
#[tokio::test]
async fn secret_compare_and_swap_shared_across_services() {
    let backend = SecretBackend::new(Arc::new(Memory::default()));
    let a = SecretsService::new(backend.clone(), &["mcp.oauth".into()]).unwrap();
    let b = SecretsService::new(backend, &["mcp.oauth".into()]).unwrap();
    let cancel = Cancellation::default();
    let first = a
        .write("mcp.oauth", "entry", "one", None, &cancel)
        .await
        .unwrap();
    assert_eq!(
        b.read("mcp.oauth", "entry", &cancel).await.unwrap(),
        Some(first.clone())
    );
    let (one, two) = tokio::join!(
        a.write("mcp.oauth", "entry", "two", Some(&first.version), &cancel),
        b.write("mcp.oauth", "entry", "three", Some(&first.version), &cancel)
    );
    assert_eq!(usize::from(one.is_ok()) + usize::from(two.is_ok()), 1);
    let current = a
        .read("mcp.oauth", "entry", &cancel)
        .await
        .unwrap()
        .unwrap();
    b.remove("mcp.oauth", "entry", &current.version, &cancel)
        .await
        .unwrap();
    assert_eq!(a.read("mcp.oauth", "entry", &cancel).await.unwrap(), None);
    assert_eq!(
        a.read("other", "entry", &cancel)
            .await
            .unwrap_err()
            .to_string(),
        "Secret storage is unavailable."
    );
    assert_eq!(
        a.read("mcp.oauth", "bad..key", &cancel)
            .await
            .unwrap_err()
            .to_string(),
        "Secret request is invalid."
    );
    cancel.cancel();
    assert_eq!(
        a.read("mcp.oauth", "entry", &cancel)
            .await
            .unwrap_err()
            .to_string(),
        "Secret request aborted."
    );
}
struct BadFactory {
    calls: AtomicUsize,
}
#[async_trait]
impl CredentialFactory for BadFactory {
    async fn create(&self, _: &str, _: &str) -> Result<Box<dyn CredentialEntry>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(Error::msg("credential material"))
    }
}
#[tokio::test]
async fn credential_validation_and_errors_do_not_leak() {
    let factory = Arc::new(BadFactory {
        calls: AtomicUsize::new(0),
    });
    let store = CredentialStorage::new(factory.clone());
    let cancel = Cancellation::default();
    assert_eq!(
        store
            .read("mcp.oauth", "../bad", &cancel)
            .await
            .unwrap_err()
            .to_string(),
        "Credential storage read failed."
    );
    assert_eq!(factory.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        store
            .write("mcp.oauth", "entry", "x", &cancel)
            .await
            .unwrap_err()
            .to_string(),
        "Credential storage write failed."
    );
    assert_eq!(factory.calls.load(Ordering::SeqCst), 1);
}
struct Runtime;
#[async_trait]
impl ModelRuntime for Runtime {
    fn is_using_subscription(&self, _: &str) -> bool {
        true
    }
    fn model_base_url(&self, _: &str, _: &str) -> Option<String> {
        Some("https://api.openai.com/v1".into())
    }
    async fn auth(&self, _: &str, _: Option<&str>) -> Result<Option<Auth>> {
        Ok(Some(Auth {
            source: "OAuth".into(),
            api_key: Some("fixture".into()),
            headers: BTreeMap::new(),
            base_url: None,
        }))
    }
}
struct Http {
    calls: AtomicUsize,
}
#[async_trait]
impl UsageHttp for Http {
    async fn get(&self, request: UsageRequest) -> Result<UsageResponse> {
        assert_eq!(
            request.headers.get("anthropic-beta").map(String::as_str),
            Some("oauth-2025-04-20")
        );
        let count = self.calls.fetch_add(1, Ordering::SeqCst);
        if count == 0 {
            Ok(UsageResponse {
                status: 200,
                retry_after: None,
                body: br#"{"used":1}"#.to_vec(),
            })
        } else {
            Ok(UsageResponse {
                status: 429,
                retry_after: Some("120".into()),
                body: vec![],
            })
        }
    }
}
#[tokio::test]
async fn cache_shares_results_and_retains_success_across_rate_limits() {
    let clock = Arc::new(AtomicU64::new(1));
    let c = clock.clone();
    let cache = UsageCache::new(Arc::new(move || c.load(Ordering::SeqCst)));
    let http = Http {
        calls: AtomicUsize::new(0),
    };
    let first = cache.read(&Runtime, &http, "anthropic", "m1").await;
    assert_eq!(first.result, UsageResult::Success(json!({"used":1})));
    cache.read(&Runtime, &http, "anthropic", "m2").await;
    assert_eq!(http.calls.load(Ordering::SeqCst), 1);
    clock.store(60_001, Ordering::SeqCst);
    let CachedUsage { result, success } = cache.read(&Runtime, &http, "anthropic", "m1").await;
    assert_eq!(
        result,
        UsageResult::Failure {
            code: "HTTP_ERROR",
            http_status: Some(429),
            retry_after_ms: Some(120_000)
        }
    );
    assert_eq!(success, Some((json!({"used":1}), 1)));
    clock.store(180_000, Ordering::SeqCst);
    cache.read(&Runtime, &http, "anthropic", "m1").await;
    assert_eq!(http.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        fetch_usage(&Runtime, &http, "codex", "other", None).await,
        UsageResult::Failure {
            code: "NO_CREDENTIALS",
            http_status: None,
            retry_after_ms: None
        }
    );
}

struct OpenAiRuntime;
#[async_trait]
impl ModelRuntime for OpenAiRuntime {
    fn is_using_subscription(&self, _: &str) -> bool {
        true
    }
    fn model_base_url(&self, _: &str, _: &str) -> Option<String> {
        Some("https://api.openai.com/v1".into())
    }
    async fn auth(&self, provider: &str, _: Option<&str>) -> Result<Option<Auth>> {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        let payload = if provider == "openai" {
            json!({"client_id":"client-1","scope":"chatgpt.tokens.use.direct"})
        } else {
            json!({"account_id":"account-1"})
        };
        let token = format!(
            "x.{}.x",
            URL_SAFE_NO_PAD.encode(felan_json::to_string(&payload))
        );
        Ok(Some(Auth {
            source: "OAuth".into(),
            api_key: Some(token),
            headers: BTreeMap::new(),
            base_url: None,
        }))
    }
}
struct OpenAiHttp {
    calls: AtomicUsize,
    duplicate: bool,
}
#[async_trait]
impl UsageHttp for OpenAiHttp {
    async fn get(&self, request: UsageRequest) -> Result<UsageResponse> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(
            request
                .headers
                .get("ChatGPT-Account-Id")
                .map(String::as_str),
            Some("account-1")
        );
        assert!(request.reject_redirects);
        assert_eq!(request.max_body_bytes, Some(256 * 1024));
        let data = if call == 0 {
            if self.duplicate {
                json!({"items":[{"id":"client-1"},{"id":"client-1"}]})
            } else {
                json!({"items":[{"id":"client-1"}]})
            }
        } else {
            json!({"rate_limit":{"primary_window":{"used_percent":12,"limit_window_seconds":3600}}})
        };
        Ok(UsageResponse {
            status: 200,
            retry_after: None,
            body: felan_json::to_string(&data).into_bytes(),
        })
    }
}
#[tokio::test]
async fn openai_requires_unique_registration_and_valid_shared_usage() {
    let good = OpenAiHttp {
        calls: AtomicUsize::new(0),
        duplicate: false,
    };
    assert!(matches!(
        fetch_usage(&OpenAiRuntime, &good, "openai", "openai", Some("model")).await,
        UsageResult::Success(_)
    ));
    assert_eq!(good.calls.load(Ordering::SeqCst), 2);
    let duplicate = OpenAiHttp {
        calls: AtomicUsize::new(0),
        duplicate: true,
    };
    assert_eq!(
        fetch_usage(
            &OpenAiRuntime,
            &duplicate,
            "openai",
            "openai",
            Some("model")
        )
        .await,
        UsageResult::Failure {
            code: "COMPANION_UNAVAILABLE",
            http_status: None,
            retry_after_ms: None
        }
    );
    assert_eq!(duplicate.calls.load(Ordering::SeqCst), 1);
}
