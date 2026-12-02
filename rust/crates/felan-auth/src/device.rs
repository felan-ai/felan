use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};
use url::Url;

use crate::{Error, Flow, Response, Result, form};

mod copilot;
mod kimi;
mod meta;

pub(crate) use copilot::copilot_base_url;

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const FORM_HEADERS: &[(&str, &str)] = &[
    ("Content-Type", "application/x-www-form-urlencoded"),
    ("Accept", "application/json"),
];

pub(crate) async fn login(id: &str, f: &Flow<'_>) -> Result<Value> {
    match id {
        "github-copilot" => copilot::login(f).await,
        "kimi-coding" => kimi::login(f).await,
        "meta" => meta::login(f).await,
        _ => Err(Error::msg(format!("Unknown OAuth provider: {id}"))),
    }
}

pub(crate) async fn refresh(id: &str, f: &Flow<'_>, credential: &Value) -> Result<Value> {
    let refresh_token = credential["refresh"]
        .as_str()
        .ok_or_else(|| Error::msg("Missing OAuth refresh token"))?;
    match id {
        "github-copilot" => copilot::refresh(f, refresh_token, credential).await,
        "kimi-coding" => kimi::refresh(f, refresh_token).await,
        "meta" => meta::refresh(f, refresh_token).await,
        _ => Err(Error::msg(format!("Unknown OAuth provider: {id}"))),
    }
}

struct Device<'a> {
    code: &'a str,
    user_code: &'a str,
    verification_uri: Url,
    interval: Option<f64>,
    expires_in: Option<f64>,
}

impl Device<'_> {
    async fn notify(&self, f: &Flow<'_>) -> Result<()> {
        let mut event = json!({
            "type": "device_code",
            "userCode": self.user_code,
            "verificationUri": self.verification_uri.as_str(),
        });
        if let Some(interval) = self.interval {
            event["intervalSeconds"] = json_number(interval);
        }
        if let Some(expires_in) = self.expires_in {
            event["expiresInSeconds"] = json_number(expires_in);
        }
        f.notify(event).await
    }
}

enum Poll<T> {
    Complete(T),
    Pending,
    SlowDown(Option<f64>),
}

async fn poll_device<T, F, Fut>(f: &Flow<'_>, device: &Device<'_>, mut poll: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Poll<T>>>,
{
    let deadline = device
        .expires_in
        .map_or(f64::INFINITY, |seconds| f.now() as f64 + seconds * 1000.0);
    let remaining_ms = || deadline - f.now() as f64;
    let mut interval = interval_ms(device.interval.unwrap_or(5.0));
    let mut slowed = false;
    loop {
        let remaining = remaining_ms();
        if remaining <= 0.0 {
            break;
        }
        f.sleep(interval.min(remaining) as u64).await;
        if remaining_ms() <= 0.0 {
            break;
        }
        match poll().await? {
            Poll::Complete(value) => return Ok(value),
            Poll::Pending => {}
            Poll::SlowDown(server_interval) => {
                slowed = true;
                interval = server_interval
                    .filter(|interval| interval.is_finite() && *interval > 0.0)
                    .map_or(interval + 5_000.0, interval_ms);
            }
        }
    }
    Err(Error::msg(if slowed {
        "Device flow timed out after one or more slow_down responses. This is often caused by clock drift in WSL or VM environments. Please sync or restart the VM clock and try again."
    } else {
        "Device flow timed out"
    }))
}

fn interval_ms(seconds: f64) -> f64 {
    (seconds * 1000.0).floor().max(1000.0)
}

fn trusted_http_url(value: &Value) -> Option<Url> {
    let url = Url::parse(value.as_str()?).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn nonempty_string(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| !value.is_empty())
}

fn positive_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite() && *n > 0.0)
}

fn json_number(number: f64) -> Value {
    if number.fract() == 0.0 && number >= i64::MIN as f64 && number < i64::MAX as f64 {
        json!(number as i64)
    } else {
        json!(number)
    }
}

fn provider_json(response: &Response) -> Value {
    response
        .json()
        .ok()
        .filter(|value| value.is_object() || value.is_array())
        .unwrap_or(Value::Null)
}

async fn timed_request(
    f: &Flow<'_>,
    timeout_ms: u64,
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<String>,
) -> Result<Response> {
    tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        f.request(method, url, headers, body),
    )
    .await
    .map_err(|_| Error::msg("The operation was aborted due to timeout"))?
}

async fn post_form(f: &Flow<'_>, url: &str, fields: &[(&str, &str)]) -> Result<Response> {
    timed_request(f, 30_000, "POST", url, FORM_HEADERS, Some(form(fields))).await
}

fn text_suffix(text: &str) -> String {
    if text.is_empty() {
        String::new()
    } else {
        format!(": {text}")
    }
}
