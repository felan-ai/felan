use std::future::Future;

use serde_json::{Value, json};
use url::Url;

use crate::{Error, Flow, Response, Result, form};

mod openrouter;
mod radius;
mod xai;

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const FORM_HEADERS: &[(&str, &str)] = &[
    ("accept", "application/json"),
    ("content-type", "application/x-www-form-urlencoded"),
];

pub(crate) async fn login(id: &str, f: &Flow<'_>) -> Result<Value> {
    match id {
        "openrouter" => openrouter::login(f).await,
        "radius" => radius::login(f).await,
        "xai" => xai::login(f).await,
        _ => Err(Error::msg(format!("Unknown OAuth provider: {id}"))),
    }
}

pub(crate) async fn refresh(id: &str, f: &Flow<'_>, credential: &Value) -> Result<Value> {
    match id {
        "openrouter" => Ok(credential.clone()),
        "radius" | "xai" => {
            let token = credential["refresh"]
                .as_str()
                .ok_or_else(|| Error::msg("Missing OAuth refresh token"))?;
            if id == "radius" {
                radius::refresh(f, token).await
            } else {
                xai::refresh(f, token).await
            }
        }
        _ => Err(Error::msg(format!("Unknown OAuth provider: {id}"))),
    }
}

async fn post_form(f: &Flow<'_>, url: &str, fields: &[(&str, &str)]) -> Result<Response> {
    f.request("POST", url, FORM_HEADERS, Some(form(fields)))
        .await
}

fn optional_string(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| !value.is_empty())
}

fn positive_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite() && *n > 0.0)
}

fn expiration(now: i64, valid_seconds: f64, skew_ms: f64) -> Value {
    let ms = now as f64 + valid_seconds * 1_000.0 - skew_ms;
    if ms.fract() == 0.0 && ms >= i64::MIN as f64 && ms < i64::MAX as f64 {
        json!(ms as i64)
    } else {
        json!(ms)
    }
}

fn uuid_v4(f: &Flow<'_>) -> Result<String> {
    let mut bytes: [u8; 16] = f
        .random(16)?
        .try_into()
        .map_err(|_| Error::msg("Expected 16 random bytes for OAuth UUID"))?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] = bytes;
    Ok(format!(
        "{a:02x}{b:02x}{c:02x}{d:02x}-{e:02x}{f:02x}-{g:02x}{h:02x}-{i:02x}{j:02x}-{k:02x}{l:02x}{m:02x}{n:02x}{o:02x}{p:02x}"
    ))
}

fn callback_matches(url: &Url, redirect: &Url) -> bool {
    url.origin() == redirect.origin()
        && url.path() == redirect.path()
        && url.username().is_empty()
        && url.password().is_none()
}

fn param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find_map(|(key, value)| (key == name).then(|| value.into_owned()))
}

enum Poll {
    Complete(Value),
    Pending,
    SlowDown(Option<f64>),
}

async fn poll_device<F, Fut>(
    f: &Flow<'_>,
    expires: f64,
    interval: Option<f64>,
    wait_before_first_poll: bool,
    mut poll: F,
) -> Result<Value>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Poll>>,
{
    let deadline = f.now() as f64 + expires * 1_000.0;
    let remaining_ms = || deadline - f.now() as f64;
    let interval_ms = |seconds: f64| (seconds * 1_000.0).floor().max(1_000.0);
    let mut interval = interval_ms(interval.unwrap_or(5.0));
    let mut slowed = false;
    let mut wait = wait_before_first_poll;
    while remaining_ms() > 0.0 {
        if wait {
            f.sleep(interval.min(remaining_ms()) as u64).await;
            if remaining_ms() <= 0.0 {
                break;
            }
        }
        wait = true;
        match poll().await? {
            Poll::Complete(credential) => return Ok(credential),
            Poll::Pending => {}
            Poll::SlowDown(server_interval) => {
                slowed = true;
                interval = server_interval.map_or(interval + 5_000.0, interval_ms);
            }
        }
    }
    Err(Error::msg(if slowed {
        "Device flow timed out after one or more slow_down responses. This is often caused by clock drift in WSL or VM environments. Please sync or restart the VM clock and try again."
    } else {
        "Device flow timed out"
    }))
}
