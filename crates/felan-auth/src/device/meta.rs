use super::{
    DEVICE_GRANT, Device, Error, Flow, Poll, Result, Value, json, nonempty_string, poll_device,
    positive_number, post_form, provider_json, text_suffix, timed_request, trusted_http_url,
};

const CLIENT_ID: &str = "1031625952748946";
const DEVICE_AUTHORIZATION_URL: &str = "https://auth.meta.com/oidc/device/authorization/";
const DEVICE_TOKEN_URL: &str = "https://auth.meta.com/oidc/device/token/";
const API_KEY_MINT_URL: &str = "https://api.meta.ai/muse-code/key";
const API_KEY_LIFETIME_MS: i64 = 24 * 60 * 60 * 1000;

fn error_detail(value: &Value) -> String {
    ["error_description", "detail", "message", "error"]
        .into_iter()
        .filter_map(|key| value[key].as_str())
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map_or_else(String::new, text_suffix)
}

fn device_authorization(value: &Value) -> Result<Device<'_>> {
    let uri = trusted_http_url(&value["verification_uri_complete"])
        .or_else(|| trusted_http_url(&value["verification_uri"]));
    if let (Some(code), Some(user_code), Some(verification_uri)) = (
        nonempty_string(&value["device_code"]),
        nonempty_string(&value["user_code"]),
        uri,
    ) {
        Ok(Device {
            code,
            user_code,
            verification_uri,
            interval: positive_number(&value["interval"]),
            expires_in: positive_number(&value["expires_in"]),
        })
    } else {
        Err(Error::msg(format!(
            "Invalid Meta device authorization response: {}",
            felan_json::to_string(value)
        )))
    }
}

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let response = post_form(f, DEVICE_AUTHORIZATION_URL, &[("client_id", CLIENT_ID)]).await?;
    let value = provider_json(&response);
    if !response.ok() {
        return Err(Error::msg(format!(
            "Meta device authorization failed with status {}{}",
            response.status,
            error_detail(&value)
        )));
    }
    let device = device_authorization(&value)?;
    device.notify(f).await?;
    let identity_token = poll_device(f, &device, || async {
        let response = post_form(
            f,
            DEVICE_TOKEN_URL,
            &[
                ("grant_type", DEVICE_GRANT),
                ("device_code", device.code),
                ("client_id", CLIENT_ID),
            ],
        )
        .await?;
        let value = provider_json(&response);
        if response.ok()
            && let Some(access) = nonempty_string(&value["access_token"])
        {
            return Ok(Poll::Complete(access.to_owned()));
        }
        match value["error"].as_str() {
            Some("authorization_pending") => Ok(Poll::Pending),
            Some("slow_down") => Ok(Poll::SlowDown(positive_number(&value["interval"]))),
            Some("access_denied") => Err(Error::msg("Meta login was denied.")),
            Some("expired_token") => Err(Error::msg(
                "Meta device authorization expired. Please restart login.",
            )),
            _ => Err(Error::msg(format!(
                "Meta device token request failed with status {}{}",
                response.status,
                error_detail(&value)
            ))),
        }
    })
    .await?;
    f.notify(json!({"type": "progress", "message": "Enabling Meta Model API access..."}))
        .await?;
    refresh(f, &identity_token).await
}

pub(super) async fn refresh(f: &Flow<'_>, identity_token: &str) -> Result<Value> {
    let response = timed_request(
        f,
        30_000,
        "POST",
        API_KEY_MINT_URL,
        &[
            ("Accept", "application/json"),
            ("Authorization", &format!("Bearer {identity_token}")),
            ("Content-Type", "application/json"),
            ("x-api-version", "1.0.0"),
        ],
        Some("{}".into()),
    )
    .await?;
    let value = provider_json(&response);
    if matches!(response.status, 401 | 403) {
        return Err(Error::msg(format!(
            "Meta session expired (status {}). Run `/login meta` to sign in again.{}",
            response.status,
            error_detail(&value)
        )));
    }
    if !response.ok() {
        return Err(Error::msg(format!(
            "Meta API key mint failed with status {}{}",
            response.status,
            error_detail(&value)
        )));
    }
    let Some(api_key) = nonempty_string(&value["api_key"]) else {
        let action = trusted_http_url(&value["action_url"])
            .map_or_else(String::new, |url| format!(" Complete setup at {url}"));
        return Err(Error::msg(format!(
            "Meta did not issue an API key.{action}"
        )));
    };
    Ok(json!({
        "type": "oauth",
        "refresh": identity_token,
        "access": api_key,
        "expires": f.now() + API_KEY_LIFETIME_MS,
    }))
}
