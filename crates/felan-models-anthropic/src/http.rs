use crate::headers::sdk_body;
use felan_auth::federation::{FederationSession, OAUTH_BETA};
use felan_models::{Model, StreamOptions};
use indexmap::IndexMap;
use reqwest::{
    Client, Response,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

pub(crate) struct Failure {
    pub status: Option<u16>,
    pub body: Value,
    pub message: String,
}
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            status: None,
            body: Value::Null,
            message,
        }
    }
}
impl Failure {
    fn http(status: u16, text: &str) -> Self {
        let body = felan_json::parse(text).unwrap_or(Value::Null);
        let detail = match &body["message"] {
            Value::String(s) if !s.is_empty() => s.clone(),
            v if !v.is_null() && v != false && v != "" && v.as_f64() != Some(0.) => {
                felan_json::to_string(v)
            }
            _ if !body.is_null() => felan_json::to_string(&body),
            _ => text.into(),
        };
        let message = if detail.is_empty() {
            format!("{status} status code (no body)")
        } else {
            format!("{status} {detail}")
        };
        Self {
            status: Some(status),
            body,
            message,
        }
    }
    pub(crate) fn strict_limit(&self) -> bool {
        self.status == Some(400)
            && self.body["error"]["type"] == "invalid_request_error"
            && [
                "The compiled grammar is too large",
                "Too many strict tools (",
                "Schemas contains too many parameters with union types (",
            ]
            .iter()
            .any(|needle| self.message.contains(needle))
    }
}
pub(crate) fn client() -> Result<Client, String> {
    felan_tls::http_client_builder()
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() < 10
                && a.previous()
                    .first()
                    .is_some_and(|u| u.origin() == a.url().origin())
            {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()
        .map_err(|e| e.to_string())
}
fn retryable(h: &HeaderMap, status: Option<u16>) -> bool {
    match header(h, "x-should-retry") {
        Some("true") => true,
        Some("false") => false,
        _ => status.is_none_or(|s| matches!(s, 408 | 409 | 429) || s >= 500),
    }
}
fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}
fn number_prefix(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let bytes = s.as_bytes();
    let mut i = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let digits = |start: usize| {
        bytes[start..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let whole = digits(i);
    i += whole;
    let fraction = if bytes.get(i) == Some(&b'.') {
        i += 1;
        digits(i)
    } else {
        0
    };
    if whole + fraction == 0 {
        return None;
    }
    i += fraction;
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let exponent = i + 1 + usize::from(matches!(bytes.get(i + 1), Some(b'+' | b'-')));
        let count = digits(exponent);
        if count > 0 {
            i = exponent + count;
        }
    }
    s[..i].parse::<f64>().ok().filter(|n| n.is_finite())
}
fn delay(h: &HeaderMap, attempt: u32, limit: u64, message: &str) -> Result<Duration, String> {
    let server = header(h, "retry-after-ms")
        .and_then(number_prefix)
        .or_else(|| {
            header(h, "retry-after").and_then(|s| {
                number_prefix(s).map(|t| t * 1000.).or_else(|| {
                    httpdate::parse_http_date(s).ok().map(|t| {
                        t.duration_since(SystemTime::now())
                            .unwrap_or_default()
                            .as_secs_f64()
                            * 1000.
                    })
                })
            })
        });
    if let Some(ms) = server
        && limit > 0
        && ms > limit as f64
    {
        return Err(format!(
            "Server requested {}s retry delay (max: {}s). {message}",
            (ms / 1000.).ceil(),
            limit.div_ceil(1000)
        ));
    }
    let ms = server.unwrap_or_else(|| {
        (500. * 2f64.powi(attempt.min(4) as i32)) * (1. - rand::random::<f64>() * 0.25)
    });
    Ok(Duration::from_millis(ms.clamp(0., i32::MAX as f64) as u64))
}
pub(crate) async fn notify(
    o: &StreamOptions,
    m: &Model,
    response: &Response,
) -> Result<(), String> {
    if let Some(hook) = &o.on_response {
        let mut h = IndexMap::<String, String>::new();
        for (k, v) in response.headers() {
            let v = String::from_utf8_lossy(v.as_bytes());
            h.entry(k.to_string())
                .and_modify(|s| {
                    s.push_str(", ");
                    s.push_str(&v)
                })
                .or_insert_with(|| v.into_owned());
        }
        h.sort_keys();
        hook(response.status().as_u16(), h, m.clone()).await?;
    }
    Ok(())
}
pub(crate) struct Transport<'a> {
    pub client: Client,
    pub headers: HeaderMap,
    pub options: &'a StreamOptions,
    pub model: &'a Model,
    pub federation: Option<Arc<FederationSession>>,
}
impl Transport<'_> {
    pub async fn send(&self, params: Value) -> Result<Response, Failure> {
        let o = self.options;
        let mut headers = self.headers.clone();
        let body = sdk_body(&mut headers, params)?;
        let add_bearer = self.federation.is_some()
            && !headers.contains_key(AUTHORIZATION)
            && !o
                .headers
                .iter()
                .any(|(name, value)| name.eq_ignore_ascii_case("authorization") && value.is_none());
        if self.federation.is_some() {
            add_oauth_beta(&mut headers)?;
        }
        let base = &self.model.base_url;
        let url = format!(
            "{}/v1/messages?beta=true",
            base.strip_suffix('/').unwrap_or(base)
        );
        let req = self.client.post(url).headers(headers).body(body);
        let mut attempt = 0;
        loop {
            let mut builder = req
                .try_clone()
                .ok_or_else(|| "Could not repeat buffered Anthropic request".to_owned())?;
            let token = if let Some(session) = &self.federation {
                let token = tokio::select! {
                    biased;
                    _ = o.signal.cancelled() => return Err("Request aborted".to_owned().into()),
                    token = session.token() => token?,
                };
                if add_bearer {
                    let mut bearer = HeaderValue::from_str(&format!("Bearer {token}"))
                        .map_err(|_| "Invalid Anthropic access token header".to_owned())?;
                    bearer.set_sensitive(true);
                    builder = builder.header(AUTHORIZATION, bearer);
                }
                Some(token)
            } else {
                None
            };
            let send = tokio::time::timeout(
                Duration::from_millis(o.timeout_ms.unwrap_or(600000)),
                builder.send(),
            );
            let result = tokio::select! {biased;_=o.signal.cancelled()=>return Err("Request aborted".to_owned().into()),r=send=>r};
            let (h, failure) = match result {
                Ok(Ok(response)) => {
                    if response.status().is_success() {
                        return Ok(response);
                    }
                    let status = response.status().as_u16();
                    if status == 401
                        && let (Some(session), Some(token)) = (&self.federation, &token)
                    {
                        session.invalidate(token);
                    }
                    let h = response.headers().clone();
                    notify(o, self.model, &response).await?;
                    let text = tokio::select! {biased;_=o.signal.cancelled()=>return Err("Request aborted".to_owned().into()),b=response.text()=>b.unwrap_or_default()};
                    (h, Failure::http(status, &text))
                }
                Ok(Err(_)) => (HeaderMap::new(), "Connection error.".to_owned().into()),
                Err(_) => (HeaderMap::new(), "Request timed out.".to_owned().into()),
            };
            if attempt >= o.max_retries.unwrap_or(0) || !retryable(&h, failure.status) {
                return Err(failure);
            }
            let wait = delay(
                &h,
                attempt,
                o.max_retry_delay_ms.unwrap_or(60_000),
                &failure.message,
            )?;
            tokio::select! {biased;_=o.signal.cancelled()=>return Err("Request aborted".to_owned().into()),_=tokio::time::sleep(wait)=>{}}
            attempt += 1;
        }
    }
}

fn add_oauth_beta(headers: &mut HeaderMap) -> Result<(), String> {
    let name = "anthropic-beta";
    let mut betas: Vec<_> = header(headers, name)
        .map(|s| s.split(',').map(str::trim).collect())
        .unwrap_or_default();
    if !betas.contains(&OAUTH_BETA) {
        betas.push(OAUTH_BETA);
        let value = HeaderValue::from_str(&betas.join(","))
            .map_err(|_| "Invalid anthropic-beta header".to_owned())?;
        headers.insert(name, value);
    }
    Ok(())
}
