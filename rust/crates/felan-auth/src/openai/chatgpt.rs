use std::io::ErrorKind;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use url::Url;

use super::{
    Error, Flow, Result, Value, exchanging_code, form, js_trim, js_whitespace, json, json_number,
    post_form, query_param, refresh_token, status_text,
};

const DYNAMIC_CLIENT_ID: &str = "dynamic_agent_client";
const AUTHORIZE_URL: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
const RESOURCE: &str = "https://api.openai.com/v1";
const REDIRECT_URI: &str = "http://127.0.0.1:1455/auth/callback";
const DIRECT_TOKEN_SCOPE: &str = "chatgpt.tokens.use.direct";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const HEADERS: &[(&str, &str)] = &[
    ("Accept", "application/json"),
    ("Content-Type", "application/x-www-form-urlencoded"),
];

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let device_id = f.options["deviceId"]
        .as_str()
        .filter(|id| is_uuid(id))
        .ok_or_else(|| {
            Error::msg("Sign in with ChatGPT requires a device ID (UUID) for this installation")
        })?;
    let host_id = format!("urn:uuid:{}", device_id.to_ascii_lowercase());
    let (verifier, challenge) = f.pkce()?;
    let state = URL_SAFE_NO_PAD.encode(f.random(32)?);
    let nonce = URL_SAFE_NO_PAD.encode(f.random(32)?);
    f.prepare_callback(REDIRECT_URI).await.map_err(|error| match error {
        Error::Io(ref io) if io.kind() == ErrorKind::AddrInUse => Error::msg(
            "Port 1455 is in use, probably by an unfinished login in another pi session or by the Codex CLI. Cancel that login and try again.",
        ),
        _ => error,
    })?;
    let params = form(&[
        ("client_id", DYNAMIC_CLIENT_ID),
        (
            "agent_name_hint",
            f.options["agentName"].as_str().unwrap_or("Pi"),
        ),
        ("ext_agent_host_id", &host_id),
        ("response_type", "code"),
        ("redirect_uri", REDIRECT_URI),
        ("resource", RESOURCE),
        ("scope", SCOPE),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("nonce", &nonce),
    ]);
    f.notify(json!({
        "type": "auth_url",
        "url": format!("{AUTHORIZE_URL}?{params}"),
        "instructions": "Complete sign-in in your browser. If the callback does not complete, paste the final redirect URL here.",
    })).await?;
    let input = f
        .callback(
            REDIRECT_URI,
            &state,
            json!({
                "type": "manual_code",
                "message": "Complete login in your browser, or paste the final redirect URL here:",
                "placeholder": REDIRECT_URI,
            }),
        )
        .await?;
    let (code, client_id) = parse_callback(&input, &state)?;
    exchanging_code(f).await?;
    let token = request_token(
        f,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", REDIRECT_URI),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    if token_string(&token["id_token"]).is_none() {
        return Err(Error::msg(
            "OpenAI OAuth token response did not contain an ID token",
        ));
    }
    credential(f, &token, &client_id)
}

pub(super) async fn refresh(f: &Flow<'_>, stored: &Value) -> Result<Value> {
    let client_id = token_string(&stored["clientId"]).ok_or_else(|| Error::msg(
        "Stored OpenAI OAuth credential does not contain an issued client ID; reconnect ChatGPT",
    ))?;
    let token = request_token(
        f,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("refresh_token", refresh_token(stored)?),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    credential(f, &token, client_id)
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn parse_callback(input: &str, expected_state: &str) -> Result<(String, String)> {
    let url = Url::parse(js_trim(input))
        .map_err(|_| Error::msg("Paste the full callback URL from the browser"))?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port() != Some(1455)
        || url.path() != "/auth/callback"
    {
        return Err(Error::msg(format!(
            "The pasted callback URL must start with {REDIRECT_URI}"
        )));
    }
    if let Some(error) = query_param(&url, "error").filter(|error| !error.is_empty()) {
        return Err(Error::msg(format!("ChatGPT authorization failed: {error}")));
    }
    let code = query_param(&url, "code")
        .filter(|code| !code.is_empty())
        .ok_or_else(|| Error::msg("Missing authorization code"))?;
    let state = query_param(&url, "state")
        .filter(|state| !state.is_empty())
        .ok_or_else(|| Error::msg("Missing OAuth state"))?;
    if state != expected_state {
        return Err(Error::msg("OAuth state mismatch"));
    }
    let client_id = query_param(&url, "client_id")
        .map(|id| js_trim(&id).to_owned())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            Error::msg("OpenAI OAuth registration callback did not contain an issued client ID")
        })?;
    Ok((code, client_id))
}

async fn request_token(f: &Flow<'_>, fields: &[(&str, &str)]) -> Result<Value> {
    let response = post_form(f, TOKEN_URL, HEADERS, fields).await?;
    if !response.ok() {
        return Err(Error::msg(format!(
            "OpenAI OAuth token request failed ({}): {}",
            response.status,
            status_text(response.status)
        )));
    }
    let token = response.json()?;
    if !token.is_object() {
        return Err(Error::msg("OpenAI OAuth token response must be an object"));
    }
    Ok(token)
}

fn token_string(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| !js_trim(value).is_empty())
}

fn required_token_string<'a>(token: &'a Value, field: &str) -> Result<&'a str> {
    token_string(&token[field])
        .ok_or_else(|| Error::msg(format!("OpenAI OAuth token response has invalid {field}")))
}

fn credential(f: &Flow<'_>, token: &Value, client_id: &str) -> Result<Value> {
    let access = required_token_string(token, "access_token")?;
    let refresh = required_token_string(token, "refresh_token")?;
    let scope = required_token_string(token, "scope")?;
    let expires = token["expires_in"]
        .as_f64()
        .filter(|seconds| *seconds > 0.0 && seconds.is_finite())
        .map(|seconds| f.now() as f64 + seconds * 1000.0 - 180_000.0)
        .filter(|expires| expires.is_finite())
        .ok_or_else(|| Error::msg("OpenAI OAuth token response has invalid expires_in"))?;
    let scopes: Vec<_> = scope
        .split(js_whitespace)
        .filter(|scope| !scope.is_empty())
        .collect();
    if !scopes.contains(&DIRECT_TOKEN_SCOPE) {
        return Err(Error::msg(format!(
            "OpenAI OAuth grant did not include {DIRECT_TOKEN_SCOPE}"
        )));
    }
    Ok(json!({
        "type": "oauth",
        "access": access,
        "refresh": refresh,
        "expires": json_number(expires),
        "clientId": client_id,
        "scopes": scopes,
    }))
}
