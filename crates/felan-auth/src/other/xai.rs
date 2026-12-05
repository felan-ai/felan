use serde_json::{Value, json};
use url::Url;

use crate::{Error, Flow, Result};

use super::{
    DEVICE_GRANT, Poll, expiration, optional_string, poll_device, positive_number, post_form,
};

const CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const SCOPE: &str = "openid profile email offline_access grok-cli:access api:access";
const DEVICE_CODE: &str = "https://auth.x.ai/oauth2/device/code";
const TOKEN: &str = "https://auth.x.ai/oauth2/token";

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let response = request(
        f,
        DEVICE_CODE,
        &[
            ("client_id", CLIENT_ID),
            ("scope", SCOPE),
            ("referrer", "pi"),
        ],
    )
    .await?;
    if !response.ok {
        return Err(response.failure("device authorization"));
    }
    let body = &response.body;
    let interval = positive_number(&body["interval"]);
    let complete = optional_string(&body["verification_uri_complete"])
        .map(verification_uri)
        .transpose()?;
    let code = required_string(body, "device_code")?;
    let user_code = required_string(body, "user_code")?;
    let uri = verification_uri(required_string(body, "verification_uri")?)?;
    let expires = required_positive(body, "expires_in")?;
    let mut event = json!({
        "type": "device_code",
        "userCode": user_code,
        "verificationUri": complete.as_ref().unwrap_or(&uri).as_str(),
    });
    if interval.is_some() {
        event["intervalSeconds"] = body["interval"].clone();
    }
    event["expiresInSeconds"] = body["expires_in"].clone();
    f.notify(event).await?;
    poll_device(f, expires, interval, true, || async {
        let response = request(
            f,
            TOKEN,
            &[
                ("grant_type", DEVICE_GRANT),
                ("client_id", CLIENT_ID),
                ("device_code", code),
            ],
        )
        .await?;
        if response.ok {
            return Ok(Poll::Complete(credentials(f, &response.body, None)?));
        }
        match response.body["error"].as_str() {
            Some("authorization_pending") => Ok(Poll::Pending),
            Some("slow_down") => Ok(Poll::SlowDown(positive_number(&response.body["interval"]))),
            Some("access_denied" | "authorization_denied") => {
                Err(Error::msg("xAI device authorization was denied"))
            }
            Some("expired_token") => Err(Error::msg("xAI device code expired")),
            _ => Err(response.failure("device token polling")),
        }
    })
    .await
}

pub(super) async fn refresh(f: &Flow<'_>, token: &str) -> Result<Value> {
    let response = request(
        f,
        TOKEN,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT_ID),
            ("refresh_token", token),
        ],
    )
    .await?;
    if !response.ok {
        return Err(response.failure("token refresh"));
    }
    credentials(f, &response.body, Some(token))
}

fn credentials(f: &Flow<'_>, body: &Value, previous_token: Option<&str>) -> Result<Value> {
    let access = required_string(body, "access_token")?;
    let refresh = match previous_token {
        Some(token) if !token.is_empty() && body.get("refresh_token").is_none() => token,
        _ => required_string(body, "refresh_token")?,
    };
    let expires = if body.get("expires_in").is_some() {
        required_positive(body, "expires_in")?
    } else {
        3_600.0
    };
    Ok(json!({
        "type": "oauth",
        "access": access,
        "refresh": refresh,
        "expires": expiration(f.now(), expires, 300_000.0),
    }))
}

fn verification_uri(value: &str) -> Result<Url> {
    Url::parse(value)
        .ok()
        .filter(|url| url.scheme() == "https")
        .ok_or_else(|| Error::msg("Untrusted verification URI in xAI OAuth response"))
}

fn required_string<'a>(body: &'a Value, field: &str) -> Result<&'a str> {
    optional_string(&body[field])
        .ok_or_else(|| Error::msg(format!("Invalid xAI OAuth response field: {field}")))
}

fn required_positive(body: &Value, field: &str) -> Result<f64> {
    positive_number(&body[field])
        .ok_or_else(|| Error::msg(format!("Invalid xAI OAuth response field: {field}")))
}

struct TokenResponse {
    ok: bool,
    status: u16,
    body: Value,
}

impl TokenResponse {
    fn failure(&self, action: &str) -> Error {
        let mut message = format!("xAI OAuth {action} failed (HTTP {})", self.status);
        for field in ["error", "error_description"] {
            if let Some(detail) = optional_string(&self.body[field]) {
                message.push_str(": ");
                message.push_str(detail);
            }
        }
        Error::msg(message)
    }
}

async fn request(f: &Flow<'_>, url: &str, fields: &[(&str, &str)]) -> Result<TokenResponse> {
    let response = post_form(f, url, fields).await?;
    let body = response.json().map_err(|_| {
        Error::msg(format!(
            "xAI OAuth returned invalid JSON (HTTP {})",
            response.status
        ))
    })?;
    Ok(TokenResponse {
        ok: response.ok(),
        status: response.status,
        body,
    })
}
