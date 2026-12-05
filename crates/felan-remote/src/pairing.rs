use crate::{
    Error, Result,
    token::{self, Clock},
};
use felan_protocol::wire;
use serde_json::{Value, json};
use std::time::Duration;
pub struct HostPairing {
    api: String,
    http: reqwest::Client,
    request: Value,
    clock: Clock,
}
impl HostPairing {
    pub fn new(api: &str, request: &Value, clock: Clock) -> Result<Self> {
        Self::with_http(api, request, clock, token::client_builder().build()?)
    }
    pub(crate) fn with_http(
        api: &str,
        request: &Value,
        clock: Clock,
        http: reqwest::Client,
    ) -> Result<Self> {
        Ok(Self {
            api: token::endpoint(api)?,
            http,
            request: wire::parse_host_pairing_start_request(request)?,
            clock,
        })
    }
    async fn post(&self, path: &str, data: &Value) -> Result<(u16, Option<i64>, Value)> {
        let r = self
            .http
            .post(format!("{}/api/v1/hosts/pairings{path}", self.api))
            .header("content-type", "application/json")
            .body(felan_json::to_string(data))
            .send()
            .await?;
        let status = r.status().as_u16();
        let after = token::retry_after(&r, (self.clock)());
        Ok((
            status,
            after,
            token::body(r, 65536).await.unwrap_or_default(),
        ))
    }
    pub async fn start(&self) -> Result<Value> {
        let (status, _, v) = self
            .post("", &self.request)
            .await
            .map_err(|_| Error::msg("Browser pairing could not reach Felan."))?;
        if status == 426 {
            return Err(unsupported(
                wire::parse_host_pairing_error(&v).ok().as_ref(),
            ));
        }
        if status != 200 {
            return Err(Error::msg("Browser pairing is temporarily unavailable."));
        }
        let start = wire::parse_host_pairing_start_response(&v)
            .map_err(|_| Error::msg("Invalid browser pairing response."))?;
        if start["expiresAt"].as_i64().unwrap_or(0) <= (self.clock)() {
            return Err(Error::msg("Invalid browser pairing response."));
        }
        Ok(start)
    }
    pub async fn wait(&self, start: &Value) -> Result<Value> {
        let start = wire::parse_host_pairing_start_response(start)?;
        let mut interval = start["interval"].as_i64().unwrap_or(1) * 1000;
        let mut delay = interval;
        let expires = start["expiresAt"].as_i64().unwrap_or(0);
        loop {
            let remaining = expires - (self.clock)();
            if remaining <= 0 {
                return Err(expired());
            }
            tokio::time::sleep(Duration::from_millis(delay.min(remaining) as u64)).await;
            if (self.clock)() >= expires {
                return Err(expired());
            }
            delay = interval;
            let Ok((status, after, v)) = self
                .post("/poll", &json!({"deviceCode":start["deviceCode"]}))
                .await
            else {
                continue;
            };
            if status == 200 {
                return wire::parse_host_pairing_poll_response(&v)
                    .map_err(|_| Error::msg("Invalid browser pairing response."));
            }
            let err = wire::parse_host_pairing_error(&v).ok();
            match err.as_ref().and_then(|r| r["code"].as_str()) {
                Some("authorization_pending") => {}
                Some("slow_down") => {
                    interval += 5000;
                    delay = interval;
                }
                Some("access_denied") => {
                    return Err(Error::new("denied", "Browser pairing was denied."));
                }
                Some("expired_token") => return Err(expired()),
                Some("unsupported_schema") => return Err(unsupported(err.as_ref())),
                Some("rate_limited") => delay = after.unwrap_or(interval),
                _ if status == 429 => delay = after.unwrap_or(interval),
                _ if status >= 500 => {}
                _ => return Err(Error::msg("Browser pairing was refused.")),
            }
        }
    }
}
fn expired() -> Error {
    Error::new("expired", "Browser pairing expired before it was approved.")
}
fn unsupported(body: Option<&Value>) -> Error {
    let mut error = Error::new(
        "unsupported_schema",
        "Remote publication requires a supported schema version.",
    );
    error.supported = body
        .and_then(|body| body.get("supported"))
        .cloned()
        .map(Box::new);
    error
}
