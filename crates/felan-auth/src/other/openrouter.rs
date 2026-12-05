use std::time::Duration;

use serde_json::{Value, json};
use url::Url;

use crate::{Error, Flow, Result, form};

use super::{optional_string, param, uuid_v4};

const AUTHORIZE: &str = "https://openrouter.ai/auth";
const TOKEN: &str = "https://openrouter.ai/api/v1/auth/keys";

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let (verifier, challenge) = f.pkce()?;
    let host = optional_string(&f.options["env"]["PI_OAUTH_CALLBACK_HOST"]).unwrap_or("127.0.0.1");
    let host = match host {
        "localhost" | "127.0.0.1" => host,
        "::1" => "[::1]",
        _ => return Err(Error::msg("Unexpected OAuth callback URL")),
    };
    let requested = format!("http://{host}:0/oauth/callback/{}", uuid_v4(f)?);
    let redirect = f.prepare_callback(&requested).await?;
    let authorize = format!(
        "{AUTHORIZE}?{}",
        form(&[
            ("callback_url", &redirect),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]),
    );
    f.notify(json!({
        "type": "progress",
        "message": format!("Listening for OpenRouter OAuth callback on {redirect}"),
    }))
    .await?;
    f.notify(json!({
        "type": "auth_url",
        "url": authorize,
        "instructions": "Complete sign-in in your browser. If the browser is on another machine, paste the final redirect URL here.",
    }))
    .await?;
    let prompt = json!({
        "type": "manual_code",
        "message": "Complete sign-in in your browser, or paste the authorization code / redirect URL here:",
        "placeholder": redirect,
    });
    let input = tokio::time::timeout(Duration::from_secs(300), f.callback(&redirect, "", prompt))
        .await
        .map_err(|_| Error::msg("OpenRouter sign-in timed out"))??;
    let input =
        input.trim_matches(|c: char| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()));
    let is_callback = f.answered_by_callback();
    let code = if let Ok(url) = Url::parse(input) {
        if is_callback && let Some(error) = param(&url, "error").filter(|error| !error.is_empty()) {
            let detail = param(&url, "error_description").unwrap_or(error);
            return Err(Error::msg(format!(
                "OpenRouter authorization failed: {detail}"
            )));
        }
        param(&url, "code")
    } else if input.contains("code=") {
        url::form_urlencoded::parse(input.strip_prefix('?').unwrap_or(input).as_bytes())
            .find_map(|(key, value)| (key == "code").then(|| value.into_owned()))
    } else {
        Some(input.to_owned())
    };
    let code = code
        .filter(|code| !code.is_empty())
        .ok_or_else(|| Error::msg("Missing authorization code"))?;
    if !is_callback {
        f.notify(json!({
            "type": "progress",
            "message": "Exchanging authorization code for an API key...",
        }))
        .await?;
    }
    exchange(f, &code, &verifier).await
}

async fn exchange(f: &Flow<'_>, code: &str, verifier: &str) -> Result<Value> {
    let body = felan_json::to_string(&json!({
        "code": code,
        "code_verifier": verifier,
        "code_challenge_method": "S256",
    }));
    let response = tokio::time::timeout(
        Duration::from_secs(30),
        f.request(
            "POST",
            TOKEN,
            &[
                ("accept", "application/json"),
                ("content-type", "application/json"),
            ],
            Some(body),
        ),
    )
    .await
    .map_err(|_| Error::msg("OpenRouter OAuth token exchange timed out"))??;
    if !response.ok() {
        let body = response.json().unwrap_or(Value::Null);
        let mut message = format!(
            "OpenRouter OAuth key exchange failed (HTTP {})",
            response.status
        );
        let detail = body["error_description"]
            .as_str()
            .or_else(|| body["message"].as_str())
            .or_else(|| body["error"].as_str())
            .or_else(|| body["error"]["message"].as_str());
        if let Some(detail) = detail.filter(|detail| !detail.is_empty()) {
            message.push_str(": ");
            message.push_str(detail);
        }
        return Err(Error::msg(message));
    }
    let body = response
        .json()
        .map_err(|_| Error::msg("OpenRouter OAuth returned invalid JSON"))?;
    let key = optional_string(&body["key"])
        .ok_or_else(|| Error::msg("OpenRouter OAuth response carries no \"key\""))?;
    Ok(json!({
        "type": "oauth",
        "access": key,
        "refresh": "",
        "expires": 9_007_199_254_740_991_i64,
    }))
}
