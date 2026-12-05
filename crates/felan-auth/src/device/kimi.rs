use super::{
    DEVICE_GRANT, Device, Error, Flow, Poll, Result, Value, json, json_number, nonempty_string,
    poll_device, positive_number, post_form, provider_json, text_suffix, trusted_http_url,
};

const CLIENT_ID: &str = "17e5f671-d194-4dfb-9706-5516cb48c098";
const REFRESH_MAX_RETRIES: u32 = 3;

fn oauth_host<'a>(f: &'a Flow<'_>) -> &'a str {
    let env = &f.options["env"];
    nonempty_string(&env["KIMI_CODE_OAUTH_HOST"])
        .or_else(|| nonempty_string(&env["KIMI_OAUTH_HOST"]))
        .unwrap_or("https://auth.kimi.com")
        .trim_end_matches('/')
}

fn device_authorization(value: &Value) -> Result<Device<'_>> {
    let device_code = value["device_code"].as_str();
    let user_code = value["user_code"].as_str();
    let uri = trusted_http_url(&value["verification_uri"]);
    let complete_uri = trusted_http_url(&value["verification_uri_complete"]);
    if let (Some(code), Some(user_code), Some(_), Some(verification_uri)) =
        (device_code, user_code, uri, complete_uri)
    {
        Ok(Device {
            code,
            user_code,
            verification_uri,
            interval: Some(positive_number(&value["interval"]).unwrap_or(5.0)),
            expires_in: Some(positive_number(&value["expires_in"]).unwrap_or(900.0)),
        })
    } else {
        Err(Error::msg(format!(
            "Invalid Kimi Code device authorization response: {}",
            felan_json::to_string(value)
        )))
    }
}

fn parse_token(value: &Value, operation: &str, now: i64) -> Result<Value> {
    if let (Some(access), Some(refresh), Some(expires)) = (
        nonempty_string(&value["access_token"]),
        nonempty_string(&value["refresh_token"]),
        positive_number(&value["expires_in"]),
    ) {
        Ok(json!({
            "type": "oauth",
            "access": access,
            "refresh": refresh,
            "expires": json_number(now as f64 + expires * 1000.0),
        }))
    } else {
        Err(Error::msg(format!(
            "Kimi Code token {operation} response missing fields: {}",
            felan_json::to_string(value)
        )))
    }
}

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let oauth_host = oauth_host(f);
    let response = post_form(
        f,
        &format!("{oauth_host}/api/oauth/device_authorization"),
        &[("client_id", CLIENT_ID)],
    )
    .await?;
    if !response.ok() {
        return Err(Error::msg(format!(
            "Kimi Code device authorization failed with status {}{}",
            response.status,
            text_suffix(&response.body)
        )));
    }
    let value = provider_json(&response);
    let device = device_authorization(&value)?;
    device.notify(f).await?;
    let token_url = format!("{oauth_host}/api/oauth/token");
    poll_device(f, &device, || async {
        let response = post_form(
            f,
            &token_url,
            &[
                ("client_id", CLIENT_ID),
                ("device_code", device.code),
                ("grant_type", DEVICE_GRANT),
            ],
        )
        .await?;
        if response.status >= 500 {
            return Err(Error::msg(format!(
                "Kimi Code device token request failed with status {}{}",
                response.status,
                text_suffix(&response.body)
            )));
        }
        let value = provider_json(&response);
        if response.ok() && value["access_token"].is_string() {
            return parse_token(&value, "poll", f.now()).map(Poll::Complete);
        }
        match value["error"].as_str() {
            Some("authorization_pending") => Ok(Poll::Pending),
            Some("slow_down") => Ok(Poll::SlowDown(positive_number(&value["interval"]))),
            Some("expired_token") => Err(Error::msg(
                "Kimi Code device authorization expired. Please restart login.",
            )),
            Some("access_denied") => Err(Error::msg("Kimi Code login was denied.")),
            error => {
                let detail = error.map_or_else(String::new, |error| {
                    format!(": {error}{}", error_description(&value))
                });
                Err(Error::msg(format!(
                    "Kimi Code device token request failed (status {}){detail}",
                    response.status
                )))
            }
        }
    })
    .await
}

fn error_description(value: &Value) -> String {
    value["error_description"]
        .as_str()
        .map_or_else(String::new, |description| format!(": {description}"))
}

pub(super) async fn refresh(f: &Flow<'_>, refresh_token: &str) -> Result<Value> {
    let token_url = format!("{}/api/oauth/token", oauth_host(f));
    for attempt in 0..=REFRESH_MAX_RETRIES {
        if attempt > 0 {
            f.sleep(1000 << (attempt - 1)).await;
        }
        let response = post_form(
            f,
            &token_url,
            &[
                ("client_id", CLIENT_ID),
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
            ],
        )
        .await;
        let last_attempt = attempt == REFRESH_MAX_RETRIES;
        let response = match response {
            Ok(response) => response,
            Err(_) if !last_attempt => continue,
            Err(error) => return Err(error),
        };
        let value = provider_json(&response);
        if response.ok() {
            return parse_token(&value, "refresh", f.now());
        }
        if matches!(response.status, 401 | 403) || value["error"] == "invalid_grant" {
            return Err(Error::msg(format!(
                "Kimi Code token refresh unauthorized (status {}){}",
                response.status,
                error_description(&value)
            )));
        }
        if last_attempt || (response.status != 429 && response.status < 500) {
            return Err(Error::msg(format!(
                "Kimi Code token refresh failed with status {}: {}",
                response.status,
                felan_json::to_string(&value)
            )));
        }
    }
    Err(Error::msg("Kimi Code token refresh failed"))
}
