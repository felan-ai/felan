use std::fmt::Write as _;

use base64::{
    Engine as _, alphabet,
    engine::{
        DecodePaddingMode,
        general_purpose::{GeneralPurpose, GeneralPurposeConfig},
    },
};

use super::{
    Error, FORM_HEADERS, Flow, JSON_HEADERS, Response, Result, Value, authorization_input, form,
    json, json_number, manual_or_callback, nonempty_string, numeric_string, post_form, post_json,
    prepare_optional, select_method, status_text,
};

const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
const DEVICE_USER_CODE_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/usercode";
const DEVICE_TOKEN_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/token";
const DEVICE_VERIFICATION_URI: &str = "https://auth.openai.com/codex/device";
const DEVICE_REDIRECT_URI: &str = "https://auth.openai.com/deviceauth/callback";
const DEVICE_TIMEOUT_SECONDS: i64 = 15 * 60;
const SCOPE: &str = "openid profile email offline_access";
const JWT_CLAIM_PATH: &str = "https://api.openai.com/auth";

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let method = select_method(
        f,
        "OpenAI Codex",
        "device_code",
        "Device code login (headless)",
    )
    .await?;
    match method.as_str() {
        "browser" => login_browser(f).await,
        "device_code" => login_device(f).await,
        _ => Err(Error::msg(format!(
            "Unknown OpenAI Codex login method: {method}"
        ))),
    }
}

async fn login_browser(f: &Flow<'_>) -> Result<Value> {
    let (verifier, challenge) = f.pkce()?;
    let bytes = f.random(16)?;
    let mut state = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(state, "{byte:02x}");
    }
    let params = form(&[
        ("response_type", "code"),
        ("client_id", CLIENT_ID),
        ("redirect_uri", REDIRECT_URI),
        ("scope", SCOPE),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
        ("id_token_add_organizations", "true"),
        ("codex_cli_simplified_flow", "true"),
        (
            "originator",
            f.options["agentName"].as_str().unwrap_or("pi"),
        ),
    ]);
    let listening = prepare_optional(f, REDIRECT_URI).await?.is_some();
    f.notify(json!({
        "type": "auth_url",
        "url": format!("{AUTHORIZE_URL}?{params}"),
        "instructions": "A browser window should open. Complete login to finish.",
    }))
    .await?;
    let input = manual_or_callback(f, REDIRECT_URI, &state, listening).await?;
    let (code, returned_state) = authorization_input(&input);
    if returned_state
        .as_deref()
        .is_some_and(|returned| !returned.is_empty() && returned != state)
    {
        return Err(Error::msg("State mismatch"));
    }
    let code = code
        .filter(|code| !code.is_empty())
        .ok_or_else(|| Error::msg("Missing authorization code"))?;
    exchange_code(f, &code, &verifier, REDIRECT_URI).await
}

async fn login_device(f: &Flow<'_>) -> Result<Value> {
    let response = post_json(
        f,
        DEVICE_USER_CODE_URL,
        JSON_HEADERS,
        json!({ "client_id": CLIENT_ID }),
    )
    .await?;
    if response.status == 404 {
        return Err(Error::msg(
            "OpenAI Codex device code login is not enabled for this server. Use browser login or verify the server URL.",
        ));
    }
    if !response.ok() {
        return Err(Error::msg(format!(
            "OpenAI Codex device code request failed with status {}",
            response.status
        )));
    }
    let data = response.json()?;
    let invalid = || Error::msg("Invalid OpenAI Codex device code response");
    let device_auth_id = nonempty_string(&data["device_auth_id"]).ok_or_else(invalid)?;
    let user_code = nonempty_string(&data["user_code"]).ok_or_else(invalid)?;
    let interval = &data["interval"];
    let interval = interval
        .as_f64()
        .or_else(|| numeric_string(interval.as_str()?))
        .filter(|interval| interval.is_finite() && *interval >= 0.0)
        .ok_or_else(invalid)?;
    f.notify(json!({
        "type": "device_code",
        "userCode": user_code,
        "verificationUri": DEVICE_VERIFICATION_URI,
        "intervalSeconds": json_number(interval),
        "expiresInSeconds": DEVICE_TIMEOUT_SECONDS,
    }))
    .await?;

    let deadline = f.now().saturating_add(DEVICE_TIMEOUT_SECONDS * 1000);
    let mut interval_ms = (interval * 1000.0).floor().max(1000.0) as u64;
    let mut slowed = false;
    while f.now() < deadline {
        let response = post_json(
            f,
            DEVICE_TOKEN_URL,
            JSON_HEADERS,
            json!({
                "device_auth_id": device_auth_id,
                "user_code": user_code,
            }),
        )
        .await?;
        if response.ok() {
            let data = response.json()?;
            let invalid = || Error::msg("Invalid OpenAI Codex device auth token response");
            let code = nonempty_string(&data["authorization_code"]).ok_or_else(invalid)?;
            let verifier = nonempty_string(&data["code_verifier"]).ok_or_else(invalid)?;
            return exchange_code(f, code, verifier, DEVICE_REDIRECT_URI).await;
        }
        if !matches!(response.status, 403 | 404) {
            let body = response.json().unwrap_or(Value::Null);
            let error = &body["error"];
            match error.as_str().or_else(|| error["code"].as_str()) {
                Some("deviceauth_authorization_pending") => {}
                Some("slow_down") => {
                    slowed = true;
                    interval_ms = interval_ms.saturating_add(5000);
                }
                _ => {
                    return Err(Error::msg(format!(
                        "OpenAI Codex device auth failed with status {}",
                        response.status
                    )));
                }
            }
        }
        let remaining = deadline.saturating_sub(f.now());
        if remaining <= 0 {
            break;
        }
        f.sleep(interval_ms.min(remaining as u64)).await;
    }
    Err(Error::msg(if slowed {
        "Device flow timed out after one or more slow_down responses. This is often caused by clock drift in WSL or VM environments. Please sync or restart the VM clock and try again."
    } else {
        "Device flow timed out"
    }))
}

async fn exchange_code(
    f: &Flow<'_>,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> Result<Value> {
    let response = post_form(
        f,
        TOKEN_URL,
        FORM_HEADERS,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT_ID),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect_uri),
        ],
    )
    .await?;
    token(f, response, "exchange")
}

pub(super) async fn refresh(f: &Flow<'_>, refresh: &str) -> Result<Value> {
    let response = post_form(
        f,
        TOKEN_URL,
        FORM_HEADERS,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", CLIENT_ID),
        ],
    )
    .await
    .map_err(|error| Error::msg(format!("OpenAI Codex token refresh error: {error}")))?;
    token(f, response, "refresh")
}

fn token(f: &Flow<'_>, response: Response, operation: &str) -> Result<Value> {
    if !response.ok() {
        return Err(Error::msg(format!(
            "OpenAI Codex token {operation} failed ({}): {}",
            response.status,
            status_text(response.status)
        )));
    }
    let token = response.json()?;
    let missing = || {
        Error::msg(format!(
            "OpenAI Codex token {operation} response missing fields"
        ))
    };
    let access = nonempty_string(&token["access_token"]).ok_or_else(missing)?;
    let refresh = nonempty_string(&token["refresh_token"]).ok_or_else(missing)?;
    let expires = token["expires_in"]
        .as_f64()
        .map(|seconds| f.now() as f64 + seconds * 1000.0)
        .filter(|expires| expires.is_finite())
        .ok_or_else(missing)?;
    let account_id =
        account_id(access).ok_or_else(|| Error::msg("Failed to extract accountId from token"))?;
    Ok(json!({
        "type": "oauth",
        "access": access,
        "refresh": refresh,
        "expires": json_number(expires),
        "accountId": account_id,
    }))
}

fn account_id(token: &str) -> Option<String> {
    let mut parts = token.split('.');
    let payload = parts.nth(1)?;
    let _ = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let payload: Vec<u8> = payload
        .bytes()
        .filter(|&byte| !matches!(byte, b'\t' | b'\n' | b'\x0c' | b'\r' | b' '))
        .collect();
    let decoder = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let decoded: String = decoder
        .decode(payload)
        .ok()?
        .into_iter()
        .map(char::from)
        .collect();
    let claims = felan_json::parse(&decoded).ok()?;
    nonempty_string(&claims[JWT_CLAIM_PATH]["chatgpt_account_id"]).map(str::to_owned)
}
