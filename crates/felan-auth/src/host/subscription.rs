use crate::Result;
use async_trait::async_trait;
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex as AsyncMutex;

const CODEX_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const APPS_URL: &str = "https://chatgpt.com/backend-api/wham/usage/chatpass/apps";
const MAX_BODY: usize = 256 * 1024;

#[derive(Clone)]
pub struct Auth {
    pub source: String,
    pub api_key: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub base_url: Option<String>,
}
#[async_trait]
pub trait ModelRuntime: Send + Sync {
    fn is_using_subscription(&self, provider: &str) -> bool;
    async fn current_subscription(&self, provider: &str) -> Result<bool> {
        Ok(self.is_using_subscription(provider))
    }
    fn model_base_url(&self, provider: &str, model: &str) -> Option<String>;
    async fn auth(&self, provider: &str, model: Option<&str>) -> Result<Option<Auth>>;
}
pub struct UsageRequest {
    pub url: &'static str,
    pub headers: BTreeMap<String, String>,
    pub reject_redirects: bool,
    pub max_body_bytes: Option<usize>,
}
pub struct UsageResponse {
    pub status: u16,
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}
#[async_trait]
pub trait UsageHttp: Send + Sync {
    async fn get(&self, request: UsageRequest) -> Result<UsageResponse>;
}
#[derive(Clone, Debug, PartialEq)]
pub enum UsageResult {
    Success(Value),
    Failure {
        code: &'static str,
        http_status: Option<u16>,
        retry_after_ms: Option<u64>,
    },
}
fn failure(code: &'static str) -> UsageResult {
    UsageResult::Failure {
        code,
        http_status: None,
        retry_after_ms: None,
    }
}
fn response_failure(code: &'static str, response: &UsageResponse, now: u64) -> UsageResult {
    UsageResult::Failure {
        code,
        http_status: Some(response.status),
        retry_after_ms: response
            .retry_after
            .as_deref()
            .and_then(|v| parse_retry_after(v, now)),
    }
}
fn parse_retry_after(value: &str, now: u64) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|c| c.is_ascii_digit()) {
        return crate::http_date_ms(value).map(|date| date.saturating_sub(now));
    }
    value.parse::<u64>().ok().map(|n| n.saturating_mul(1000))
}
fn token(auth: &Auth) -> Option<&str> {
    auth.api_key
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
}
fn payload(token: &str) -> Option<Value> {
    let encoded = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .or_else(|_| URL_SAFE.decode(encoded))
        .ok()?;
    felan_json::parse(std::str::from_utf8(&bytes).ok()?).ok()
}
fn account_id(token: &str) -> Option<String> {
    let value = payload(token)?;
    value
        .get("https://api.openai.com/auth")
        .and_then(|v| v.get("chatgpt_account_id"))
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .or_else(|| {
            [
                "account_id",
                "accountId",
                "chatgpt_account_id",
                "chatgptAccountId",
            ]
            .iter()
            .find_map(|k| {
                value
                    .get(k)
                    .and_then(Value::as_str)
                    .filter(|v| !v.is_empty())
            })
        })
        .map(str::to_owned)
}
fn native_identity(token: &str) -> Option<String> {
    let value = payload(token)?;
    let id = value.get("client_id")?.as_str()?;
    if id.trim().is_empty()
        || id.encode_utf16().count() > 512
        || !value
            .get("scope")?
            .as_str()?
            .split_whitespace()
            .any(|v| v == "chatgpt.tokens.use.direct")
    {
        return None;
    }
    Some(id.to_owned())
}
fn unique_registration(value: &Value, id: &str) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "items" | "has_more" | "next_cursor"))
        || obj.get("has_more").is_some_and(|v| v != false)
        || obj.get("next_cursor").is_some_and(|v| !v.is_null())
    {
        return false;
    }
    let Some(items) = obj.get("items").and_then(Value::as_array) else {
        return false;
    };
    if items.len() > 128 {
        return false;
    }
    let mut count = 0;
    for item in items {
        let Some(item_id) = item.get("id").and_then(Value::as_str) else {
            return false;
        };
        if item_id.trim().is_empty() || item_id.encode_utf16().count() > 512 {
            return false;
        }
        if item_id == id {
            count += 1;
        }
    }
    count == 1
}
fn shared_windows(value: &Value) -> bool {
    let Some(rate) = value.get("rate_limit").and_then(Value::as_object) else {
        return false;
    };
    let windows: Vec<_> = ["primary_window", "secondary_window"]
        .iter()
        .filter_map(|k| rate.get(*k))
        .collect();
    !windows.is_empty()
        && windows.iter().all(|window| {
            let Some(obj) = window.as_object() else {
                return false;
            };
            let in_range = |key: &str, min: f64, max: f64| {
                obj.get(key)
                    .and_then(Value::as_f64)
                    .is_some_and(|n| n.is_finite() && n >= min && n <= max)
            };
            in_range("used_percent", 0.0, 100.0)
                && in_range("limit_window_seconds", f64::MIN_POSITIVE, 315_360_000.0)
                && (!obj.contains_key("reset_at") || in_range("reset_at", 0.0, 8_640_000_000_000.0))
                && (!obj.contains_key("reset_after_seconds")
                    || in_range("reset_after_seconds", 0.0, 8_000_000_000_000.0))
        })
}
fn json(response: &UsageResponse, bounded: bool) -> Option<Value> {
    if bounded && response.body.len() > MAX_BODY {
        return None;
    }
    let text = String::from_utf8_lossy(&response.body);
    felan_json::parse(text.trim_start_matches('\u{feff}')).ok()
}
fn headers(token: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("Authorization".into(), format!("Bearer {token}")),
        ("Accept".into(), "application/json".into()),
    ])
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub async fn fetch_usage(
    runtime: &dyn ModelRuntime,
    http: &dyn UsageHttp,
    provider: &str,
    model_provider: &str,
    model_id: Option<&str>,
) -> UsageResult {
    try_fetch_usage(runtime, http, provider, model_provider, model_id)
        .await
        .unwrap_or_else(|_| failure("FETCH_FAILED"))
}

pub async fn try_fetch_usage(
    runtime: &dyn ModelRuntime,
    http: &dyn UsageHttp,
    provider: &str,
    model_provider: &str,
    model_id: Option<&str>,
) -> Result<UsageResult> {
    let expected = match provider {
        "codex" => "openai-codex",
        "openai" => "openai",
        "anthropic" => "anthropic",
        "xai" => "xai",
        _ => return Ok(failure("NO_CREDENTIALS")),
    };
    if model_provider != expected || !runtime.current_subscription(expected).await? {
        return Ok(failure("NO_CREDENTIALS"));
    }
    if provider == "openai" {
        return fetch_openai(runtime, http, model_id).await;
    }
    let auth = match runtime.auth(expected, None).await {
        Ok(Some(auth)) => auth,
        Ok(None) => return Ok(failure("NO_CREDENTIALS")),
        Err(_) => return Ok(failure("FETCH_FAILED")),
    };
    let Some(token) = token(&auth) else {
        return Ok(failure("NO_CREDENTIALS"));
    };
    let mut headers = headers(token);
    let url = match provider {
        "codex" => {
            if let Some(id) = account_id(token) {
                headers.insert("ChatGPT-Account-Id".into(), id);
            }
            CODEX_URL
        }
        "xai" => {
            headers.insert("X-XAI-Token-Auth".into(), "xai-grok-cli".into());
            "https://cli-chat-proxy.grok.com/v1/billing?format=credits"
        }
        _ => {
            headers.insert("anthropic-beta".into(), "oauth-2025-04-20".into());
            "https://api.anthropic.com/api/oauth/usage"
        }
    };
    Ok(
        match http
            .get(UsageRequest {
                url,
                headers,
                reject_redirects: false,
                max_body_bytes: None,
            })
            .await
        {
            Ok(response) if !(200..300).contains(&response.status) => {
                response_failure("HTTP_ERROR", &response, now())
            }
            Ok(response) => {
                json(&response, false).map_or_else(|| failure("FETCH_FAILED"), UsageResult::Success)
            }
            Err(_) => failure("FETCH_FAILED"),
        },
    )
}
async fn fetch_openai(
    runtime: &dyn ModelRuntime,
    http: &dyn UsageHttp,
    model_id: Option<&str>,
) -> Result<UsageResult> {
    let Some(model_id) = model_id.filter(|v| !v.is_empty()) else {
        return Ok(failure("NO_CREDENTIALS"));
    };
    if runtime.model_base_url("openai", model_id).as_deref() != Some("https://api.openai.com/v1") {
        return Ok(failure("NO_CREDENTIALS"));
    }
    let native = match runtime.auth("openai", Some(model_id)).await {
        Ok(Some(a)) => a,
        Ok(None) => return Ok(failure("NO_CREDENTIALS")),
        Err(_) => return Ok(failure("FETCH_FAILED")),
    };
    if native.source != "OAuth"
        || native.base_url.is_some()
        || native
            .headers
            .keys()
            .any(|key| key.eq_ignore_ascii_case("authorization"))
    {
        return Ok(failure("NO_CREDENTIALS"));
    }
    let Some(native_token) = token(&native) else {
        return Ok(failure("NO_CREDENTIALS"));
    };
    let Some(id) = native_identity(native_token) else {
        return Ok(failure("COMPANION_UNAVAILABLE"));
    };
    if !runtime.current_subscription("openai-codex").await? {
        return Ok(failure("COMPANION_UNAVAILABLE"));
    }
    let companion = match runtime.auth("openai-codex", None).await {
        Ok(Some(a)) if a.source == "OAuth" => a,
        _ => return Ok(failure("COMPANION_UNAVAILABLE")),
    };
    let Some(companion_token) = token(&companion) else {
        return Ok(failure("COMPANION_UNAVAILABLE"));
    };
    let mut headers = headers(companion_token);
    if let Some(id) = account_id(companion_token) {
        headers.insert("ChatGPT-Account-Id".into(), id);
    }
    for url in [APPS_URL, CODEX_URL] {
        let response = match http
            .get(UsageRequest {
                url,
                headers: headers.clone(),
                reject_redirects: true,
                max_body_bytes: Some(MAX_BODY),
            })
            .await
        {
            Ok(r) => r,
            Err(_) => return Ok(failure("COMPANION_UNAVAILABLE")),
        };
        if !(200..300).contains(&response.status) {
            return Ok(response_failure("COMPANION_UNAVAILABLE", &response, now()));
        }
        let Some(data) = json(&response, true) else {
            return Ok(failure("COMPANION_UNAVAILABLE"));
        };
        if url == APPS_URL {
            if !unique_registration(&data, &id) {
                return Ok(failure("COMPANION_UNAVAILABLE"));
            }
        } else if shared_windows(&data) {
            return Ok(UsageResult::Success(data));
        } else {
            return Ok(failure("COMPANION_UNAVAILABLE"));
        }
    }
    Ok(failure("COMPANION_UNAVAILABLE"))
}

#[derive(Clone, Debug)]
pub struct CachedUsage {
    pub result: UsageResult,
    pub success: Option<(Value, u64)>,
}
#[derive(Default)]
struct Entry {
    result: Option<UsageResult>,
    success: Option<(Value, u64)>,
    refresh_at: u64,
    rate_limits: u32,
}
pub struct UsageCache {
    entries: Mutex<HashMap<String, Arc<AsyncMutex<Entry>>>>,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
}
impl Default for UsageCache {
    fn default() -> Self {
        Self::new(Arc::new(now))
    }
}
impl UsageCache {
    pub fn new(clock: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            clock,
        }
    }
    pub async fn read(
        &self,
        runtime: &dyn ModelRuntime,
        http: &dyn UsageHttp,
        provider: &str,
        model: &str,
    ) -> CachedUsage {
        self.try_read(runtime, http, provider, model)
            .await
            .unwrap_or_else(|_| CachedUsage {
                result: failure("FETCH_FAILED"),
                success: None,
            })
    }

    pub async fn try_read(
        &self,
        runtime: &dyn ModelRuntime,
        http: &dyn UsageHttp,
        provider: &str,
        model: &str,
    ) -> Result<CachedUsage> {
        let provider_name = if provider == "openai-codex" {
            "codex"
        } else {
            provider
        };
        if !matches!(provider_name, "codex" | "openai" | "anthropic" | "xai") {
            return Ok(CachedUsage {
                result: failure("NO_CREDENTIALS"),
                success: None,
            });
        }
        let key = if provider_name == "openai" {
            format!("{provider_name}/{model}")
        } else {
            provider_name.to_owned()
        };
        let entry = match self.entries.lock() {
            Ok(mut entries) => entries.entry(key).or_default().clone(),
            Err(_) => {
                return Ok(CachedUsage {
                    result: failure("FETCH_FAILED"),
                    success: None,
                });
            }
        };
        let mut entry = entry.lock().await;
        if entry.result.is_none() || (self.clock)() >= entry.refresh_at {
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                try_fetch_usage(runtime, http, provider_name, provider, Some(model)),
            )
            .await
            .unwrap_or_else(|_| Ok(failure("FETCH_FAILED")))?;
            let limited = matches!(
                &result,
                UsageResult::Failure {
                    http_status: Some(429),
                    ..
                }
            );
            entry.rate_limits = if limited {
                entry.rate_limits.saturating_add(1)
            } else {
                0
            };
            let backoff = if limited {
                60_000_u64
                    .saturating_mul(1_u64 << entry.rate_limits.saturating_sub(1).min(5))
                    .min(1_800_000)
            } else {
                60_000
            };
            let retry = match &result {
                UsageResult::Failure { retry_after_ms, .. } => retry_after_ms.unwrap_or(0),
                _ => 0,
            };
            entry.refresh_at = (self.clock)().saturating_add(backoff.max(retry));
            match &result {
                UsageResult::Success(data) => entry.success = Some((data.clone(), (self.clock)())),
                UsageResult::Failure {
                    code: "NO_CREDENTIALS",
                    ..
                } => entry.success = None,
                _ => {}
            }
            entry.result = Some(result);
        }
        Ok(CachedUsage {
            result: entry
                .result
                .clone()
                .unwrap_or_else(|| failure("FETCH_FAILED")),
            success: entry.success.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Runtime {
        fail_provider: &'static str,
        calls: AtomicUsize,
    }
    #[async_trait]
    impl ModelRuntime for Runtime {
        fn is_using_subscription(&self, _: &str) -> bool {
            true
        }
        async fn current_subscription(&self, provider: &str) -> Result<bool> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if provider == self.fail_provider {
                Err(crate::Error::msg(provider))
            } else {
                Ok(true)
            }
        }
        fn model_base_url(&self, _: &str, _: &str) -> Option<String> {
            Some("https://api.openai.com/v1".into())
        }
        async fn auth(&self, _: &str, _: Option<&str>) -> Result<Option<Auth>> {
            Ok(Some(Auth {
                source: "OAuth".into(),
                api_key: Some(format!(
                    "x.{}.x",
                    URL_SAFE_NO_PAD
                        .encode(br#"{"client_id":"fixture","scope":"chatgpt.tokens.use.direct"}"#)
                )),
                headers: BTreeMap::new(),
                base_url: None,
            }))
        }
    }
    struct NoHttp;
    #[async_trait]
    impl UsageHttp for NoHttp {
        async fn get(&self, _: UsageRequest) -> Result<UsageResponse> {
            panic!("A failed subscription check must not request usage");
        }
    }

    #[tokio::test]
    async fn usage_preserves_primary_and_companion_check_errors() {
        for (provider, model_provider, fail_provider) in [
            ("codex", "openai-codex", "openai-codex"),
            ("openai", "openai", "openai"),
            ("openai", "openai", "openai-codex"),
        ] {
            let runtime = Runtime {
                fail_provider,
                calls: AtomicUsize::new(0),
            };
            let error = try_fetch_usage(&runtime, &NoHttp, provider, model_provider, Some("model"))
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), fail_provider);
        }
    }

    #[tokio::test]
    async fn subscription_check_errors_are_not_cached_as_missing_credentials() {
        let runtime = Runtime {
            fail_provider: "openai-codex",
            calls: AtomicUsize::new(0),
        };
        let cache = UsageCache::new(Arc::new(|| 0));
        for _ in 0..2 {
            let error = cache
                .try_read(&runtime, &NoHttp, "openai-codex", "model")
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), runtime.fail_provider);
        }
        assert_eq!(runtime.calls.load(Ordering::SeqCst), 2);
    }
}
