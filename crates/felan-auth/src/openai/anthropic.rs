use std::time::Duration;

use super::{
    Error, Flow, Result, Value, authorization_input, exchanging_code, form, json, json_number,
    manual_or_callback, nonempty_string, numeric_string, post_json, prepare_optional,
    select_method,
};

const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const AUTHORIZE_URL: &str = "https://claude.ai/oauth/authorize";
const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const REDIRECT_URI: &str = "http://localhost:53692/callback";
const EPHEMERAL_REDIRECT_URI: &str = "http://localhost:0/callback";
const COPY_CODE_REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
const SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";
const HEADERS: &[(&str, &str)] = &[
    ("Content-Type", "application/json"),
    ("Accept", "application/json"),
];

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let method = select_method(f, "Anthropic", "copy_code", "Copy code login (headless)").await?;
    let copy_code = match method.as_str() {
        "copy_code" => true,
        "browser" => false,
        _ => {
            return Err(Error::msg(format!(
                "Unknown Anthropic login method: {method}"
            )));
        }
    };
    let (verifier, challenge) = f.pkce()?;
    let callback = if copy_code {
        None
    } else if let Some(bound) = prepare_optional(f, REDIRECT_URI).await? {
        Some(bound)
    } else {
        prepare_optional(f, EPHEMERAL_REDIRECT_URI).await?
    };
    let redirect_uri = if copy_code {
        COPY_CODE_REDIRECT_URI
    } else {
        callback.as_deref().unwrap_or(REDIRECT_URI)
    };
    let params = form(&[
        ("code", "true"),
        ("client_id", CLIENT_ID),
        ("response_type", "code"),
        ("redirect_uri", redirect_uri),
        ("scope", SCOPES),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", &verifier),
    ]);
    let instructions = if copy_code {
        "Complete login in your browser, then copy the code Anthropic shows and paste it here."
    } else {
        "Complete login in your browser. If the browser is on another machine, paste the final redirect URL here."
    };
    f.notify(json!({
        "type": "auth_url",
        "url": format!("{AUTHORIZE_URL}?{params}"),
        "instructions": instructions,
    }))
    .await?;

    let input = if copy_code {
        f.prompt(json!({
            "type": "manual_code",
            "message": "Paste the code Anthropic shows after you sign in:",
            "placeholder": "code#state",
        }))
        .await?
    } else {
        manual_or_callback(f, redirect_uri, &verifier, callback.is_some()).await?
    };
    let (code, state) = authorization_input(&input);
    if state
        .as_deref()
        .is_some_and(|state| !state.is_empty() && state != verifier)
    {
        return Err(Error::msg("OAuth state mismatch"));
    }
    let code = code
        .filter(|code| !code.is_empty())
        .ok_or_else(|| Error::msg("Missing authorization code"))?;
    exchanging_code(f).await?;
    token(
        f,
        json!({
            "grant_type": "authorization_code",
            "client_id": CLIENT_ID,
            "code": code,
            "state": state.as_deref().unwrap_or(&verifier),
            "redirect_uri": redirect_uri,
            "code_verifier": verifier,
        }),
        Some(redirect_uri),
    )
    .await
}

pub(super) async fn refresh(f: &Flow<'_>, refresh: &str) -> Result<Value> {
    token(
        f,
        json!({
            "grant_type": "refresh_token",
            "client_id": CLIENT_ID,
            "refresh_token": refresh,
        }),
        None,
    )
    .await
}

async fn token(f: &Flow<'_>, body: Value, redirect_uri: Option<&str>) -> Result<Value> {
    let request_error = |detail: &str| {
        Error::msg(match redirect_uri {
            Some(uri) => format!(
                "Token exchange request failed. url={TOKEN_URL}; redirect_uri={uri}; response_type=authorization_code; details={detail}"
            ),
            None => {
                format!("Anthropic token refresh request failed. url={TOKEN_URL}; details={detail}")
            }
        })
    };
    let response = tokio::time::timeout(
        Duration::from_secs(30),
        post_json(f, TOKEN_URL, HEADERS, body),
    )
    .await
    .map_err(|_| request_error("The operation was aborted due to timeout"))?
    .map_err(|error| request_error(&error.to_string()))?;
    if !response.ok() {
        return Err(request_error(&format!(
            "Error: HTTP request failed. status={}; url={TOKEN_URL}",
            response.status
        )));
    }
    let token = response.json().map_err(|_| {
        Error::msg(match redirect_uri {
            Some(_) => format!("Token exchange returned invalid JSON. url={TOKEN_URL}"),
            None => format!("Anthropic token refresh returned invalid JSON. url={TOKEN_URL}"),
        })
    })?;
    let invalid = |field: &str| {
        Error::msg(format!(
            "Anthropic OAuth token response has invalid {field}"
        ))
    };
    let refresh =
        nonempty_string(&token["refresh_token"]).ok_or_else(|| invalid("refresh_token"))?;
    let access = nonempty_string(&token["access_token"]).ok_or_else(|| invalid("access_token"))?;
    let expires_in = &token["expires_in"];
    let duration = expires_in
        .as_f64()
        .or_else(|| numeric_string(expires_in.as_str()?))
        .ok_or_else(|| invalid("expires_in"))?
        * 1000.0;
    let expires = f.now() as f64 + duration - 300_000.0;
    if !expires.is_finite() {
        return Err(invalid("expires_in"));
    }
    Ok(json!({
        "type": "oauth",
        "refresh": refresh,
        "access": access,
        "expires": json_number(expires),
    }))
}
