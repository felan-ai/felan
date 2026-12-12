use crate::{Error, Result};
use felan_protocol::wire;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    })
}
pub fn retry_delay(attempt: u32) -> Duration {
    let ceiling = (1000_u64 << attempt.min(30)).min(60000);
    Duration::from_millis(((ceiling as f64) * (0.5 + rand::random::<f64>() * 0.5)).ceil() as u64)
}
pub fn endpoint(value: &str) -> Result<String> {
    let err =
        || Error::msg("Remote API URL must use HTTPS (HTTP is allowed only for local hosts).");
    if value
        .chars()
        .any(|c| c == '\\' || c <= ' ' || c.is_control())
    {
        return Err(err());
    }
    let u = Url::parse(value).map_err(|_| err())?;
    if u.host().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || !(u.scheme() == "https"
            || u.scheme() == "http"
                && matches!(
                    u.host_str(),
                    Some("localhost" | "127.0.0.1" | "[::1]" | "host.docker.internal")
                ))
    {
        return Err(err());
    }
    Ok(u.as_str().trim_end_matches('/').to_owned())
}
pub fn host_request(install_id: &str, name: &str, daemon_version: &str) -> Result<Value> {
    let name = &name[..name.floor_char_boundary(name.len().min(128))];
    Ok(wire::parse_host_token_request(
        &json!({"installId":install_id,"name":name,"daemonVersion":daemon_version,"protocol":1,"rowSchemaVersion":1}),
    )?)
}
pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    felan_tls::http_client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
}
pub(crate) async fn body(mut r: reqwest::Response, limit: usize) -> Result<Value> {
    let mut buf = Vec::new();
    while let Some(chunk) = r.chunk().await? {
        if chunk.len() > limit.saturating_sub(buf.len()) {
            return Err(Error::msg("Remote response exceeds its size limit."));
        }
        buf.extend_from_slice(&chunk);
    }
    if buf.is_empty() {
        return Ok(Value::Null);
    }
    felan_json::parse(
        std::str::from_utf8(&buf).map_err(|_| Error::msg("Invalid remote response."))?,
    )
    .map_err(Into::into)
}
pub(crate) fn retry_after(r: &reqwest::Response, now: i64) -> Option<i64> {
    let text = r.headers().get("retry-after")?.to_str().ok()?.trim();
    if let Ok(sec) = text.parse::<f64>()
        && sec.is_finite()
        && sec >= 0.
    {
        return Some((sec * 1000.).min(60000.).ceil() as i64);
    }
    let ts = time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc2822)
        .ok()?
        .unix_timestamp()
        * 1000;
    Some((ts - now).clamp(0, 60000))
}

pub struct HostTokenSource {
    api: String,
    pat: String,
    request: Value,
    pub(crate) http: Client,
    clock: Clock,
    response: Option<Value>,
    error: Option<Error>,
    retry_at: i64,
    attempt: u32,
    stopped: bool,
}
impl HostTokenSource {
    pub fn new(api: &str, pat: String, request: Value, clock: Clock) -> Result<Self> {
        Self::with_http(api, pat, request, clock, client_builder().build()?)
    }
    pub(crate) fn with_http(
        api: &str,
        pat: String,
        request: Value,
        clock: Clock,
        http: Client,
    ) -> Result<Self> {
        Ok(Self {
            api: endpoint(api)?,
            pat,
            request: wire::parse_host_token_request(&request)?,
            http,
            clock,
            response: None,
            error: None,
            retry_at: 0,
            attempt: 0,
            stopped: false,
        })
    }
    pub fn current(&self) -> Option<&Value> {
        self.response.as_ref()
    }
    pub fn refresh_at(&self) -> Option<i64> {
        if self.error.is_some() {
            (self.retry_at != i64::MAX).then_some(self.retry_at)
        } else {
            self.response.as_ref()?.get("refreshAt")?.as_i64()
        }
    }
    pub fn invalidate(&mut self) {
        self.response = None;
        self.error = None;
        self.retry_at = 0;
        self.attempt = 0;
    }
    pub fn stop(&mut self) {
        self.invalidate();
        self.stopped = true;
    }
    pub async fn token(&mut self) -> Result<&str> {
        let now = (self.clock)();
        if self.stopped {
            return Err(Error::msg("Host token source is stopped."));
        }
        if let Some(e) = &self.error
            && self.retry_at > now
            && (self.retry_at == i64::MAX
                || self
                    .response
                    .as_ref()
                    .is_none_or(|r| r["expiresAt"].as_i64().unwrap_or(0) <= now))
        {
            return Err(e.clone());
        }
        if self
            .response
            .as_ref()
            .is_none_or(|r| r["refreshAt"].as_i64().unwrap_or(0) <= now)
            && now >= self.retry_at
        {
            let mut retry = 0;
            match self.exchange(&mut retry).await {
                Ok(r) => {
                    self.invalidate();
                    self.response = Some(r);
                }
                Err(e) => {
                    let terminal = matches!(
                        e.code.as_str(),
                        "invalid_pat" | "not_a_member" | "host_revoked" | "unsupported_schema"
                    );
                    self.retry_at = if terminal {
                        i64::MAX
                    } else {
                        (self.clock)() + retry.max(retry_delay(self.attempt).as_millis() as i64)
                    };
                    self.attempt = self.attempt.saturating_add(1);
                    self.error = Some(e.clone());
                    if terminal
                        || self
                            .response
                            .as_ref()
                            .is_none_or(|r| r["expiresAt"].as_i64().unwrap_or(0) <= (self.clock)())
                    {
                        return Err(e);
                    }
                }
            }
        }
        self.response
            .as_ref()
            .and_then(|r| r["token"].as_str())
            .ok_or_else(|| Error::msg("Invalid host token response."))
    }
    async fn exchange(&self, retry: &mut i64) -> Result<Value> {
        let r = self
            .http
            .post(format!("{}/api/v1/hosts/token", self.api))
            .bearer_auth(&self.pat)
            .header("content-type", "application/json")
            .body(felan_json::to_string(&self.request))
            .send()
            .await
            .map_err(|_| Error::new("retry", "Host token exchange is temporarily unavailable."))?;
        let status = r.status();
        *retry = retry_after(&r, (self.clock)()).unwrap_or(0);
        let v = body(r, 65536).await.unwrap_or_default();
        if status != StatusCode::OK {
            let parsed = felan_protocol::parse_named("HostTokenErrorSchema", &v).ok();
            let code = parsed
                .as_ref()
                .and_then(|v| v["code"].as_str())
                .unwrap_or_default();
            return Err(match status.as_u16() {
                401 => Error::new(
                    "invalid_pat",
                    "Personal access token is invalid or revoked.",
                ),
                403 if code == "not_a_member" => {
                    Error::new(code, "Host owner is no longer a team member.")
                }
                403 if code == "host_revoked" => Error::new(code, "Host has been revoked."),
                426 => {
                    let mut e = Error::new(
                        "unsupported_schema",
                        "Remote publication requires a supported schema version.",
                    );
                    e.supported = parsed
                        .and_then(|mut p| p.as_object_mut()?.shift_remove("supported"))
                        .map(Box::new);
                    e
                }
                429 | 500..=599 => {
                    let mut e =
                        Error::new("retry", "Host token exchange is temporarily unavailable.");
                    e.rate_limited = status == StatusCode::TOO_MANY_REQUESTS;
                    e
                }
                _ => Error::msg("Host token exchange was refused."),
            });
        }
        let err = || Error::msg("Invalid host token response.");
        let value = wire::parse_host_token_response(&v).map_err(|_| err())?;
        if value["expiresAt"]
            .as_i64()
            .is_none_or(|t| t <= (self.clock)())
            || endpoint(value["supabase"]["url"].as_str().unwrap_or_default()).is_err()
        {
            return Err(err());
        }
        Ok(value)
    }
}
