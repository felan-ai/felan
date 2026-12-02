use serde_json::{Value, json};
use url::Url;

use crate::{Error, Flow, Response, Result, form};

use super::{
    DEVICE_GRANT, Poll, callback_matches, expiration, optional_string, param, poll_device,
    positive_number, post_form, uuid_v4,
};

const DEFAULT_GATEWAY: &str = "https://radius.pi.dev";
const CLIENT_ID: &str = "pi-gateway";
const SCOPE: &str = "gateway offline_access";
const REDIRECT: &str = "http://127.0.0.1:1456/oauth/callback";
const TOKEN_PATH: &str = "/v1/oauth/token";

pub(super) async fn login(f: &Flow<'_>) -> Result<Value> {
    let name = f.options["name"].as_str().unwrap_or("Radius");
    let gateway = configured_gateway(f);
    let method = f.prompt(json!({
        "type": "select",
        "message": format!("Sign in to {name}:"),
        "options": [
            { "id": "browser", "label": "Sign in with browser (recommended)" },
            { "id": "device-code", "label": "Sign in with device code (when signing in from another device)" },
        ],
    })).await?;
    match method.as_str() {
        "browser" => login_browser(f, &gateway).await,
        "device-code" => login_device(f, &gateway).await,
        _ => Err(Error::msg(format!(
            "Unknown {name} sign-in method: {method}"
        ))),
    }
}

pub(super) async fn refresh(f: &Flow<'_>, token: &str) -> Result<Value> {
    let endpoint = endpoint(&configured_gateway(f), TOKEN_PATH)?;
    token_exchange(
        f,
        &endpoint,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT_ID),
            ("refresh_token", token),
        ],
    )
    .await
}

fn configured_gateway(f: &Flow<'_>) -> String {
    let configured = f.options["gateway"].as_str().unwrap_or(DEFAULT_GATEWAY);
    let with_scheme = configured
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        || configured
            .get(..7)
            .is_some_and(|s| s.eq_ignore_ascii_case("http://"));
    let gateway = configured.trim_end_matches('/');
    if with_scheme {
        gateway.to_owned()
    } else {
        format!("https://{gateway}")
    }
}

fn endpoint(gateway: &str, path: &str) -> Result<Url> {
    Url::parse(gateway)
        .and_then(|url| url.join(path))
        .map_err(|_| Error::msg("Invalid URL"))
}

fn trusted_http_url(value: &Value) -> Option<Url> {
    let url = Url::parse(value.as_str()?).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

async fn login_browser(f: &Flow<'_>, gateway: &str) -> Result<Value> {
    let discovery = endpoint(gateway, "/v1/oauth")?;
    let response = f
        .request(
            "GET",
            discovery.as_str(),
            &[("accept", "application/json")],
            None,
        )
        .await?;
    if !response.ok() {
        return Err(Error::msg(format!(
            "Could not load Radius OAuth config from {gateway}: {} {}",
            response.status, response.body
        )));
    }
    let body = response.json()?;
    let mut authorize = trusted_http_url(&body["authorizationEndpoint"])
        .ok_or_else(|| Error::msg(format!("Invalid Radius OAuth config from {gateway}")))?;

    let (verifier, challenge) = f.pkce()?;
    let state = uuid_v4(f)?;
    let redirect = f.prepare_callback(REDIRECT).await?;
    authorize.set_query(Some(&form(&[
        ("response_type", "code"),
        ("client_id", CLIENT_ID),
        ("redirect_uri", &redirect),
        ("scope", SCOPE),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("handoff", "url"),
        ("state", &state),
    ])));
    f.notify(json!({
        "type": "progress",
        "message": format!("Listening for OAuth callback on {redirect}"),
    }))
    .await?;
    f.notify(json!({
        "type": "auth_url",
        "url": authorize.as_str(),
        "instructions": "Continue in your browser.",
    }))
    .await?;
    let prompt = json!({
        "type": "manual_code",
        "message": "Continue in your browser.",
        "placeholder": redirect,
    });
    let input = f.callback(&redirect, &state, prompt).await?;
    let expected = Url::parse(&redirect).map_err(|_| Error::msg("Invalid OAuth callback URL"))?;
    let actual = Url::parse(&input)
        .ok()
        .filter(|url| callback_matches(url, &expected))
        .ok_or_else(|| Error::msg("OAuth callback did not complete."))?;
    if param(&actual, "state").as_deref() != Some(state.as_str()) {
        return Err(Error::msg("State mismatch."));
    }
    if let Some(error) = param(&actual, "error").filter(|error| !error.is_empty()) {
        let detail = param(&actual, "error_description").unwrap_or(error);
        return Err(Error::msg(format!("Radius authorization failed: {detail}")));
    }
    let code = param(&actual, "code")
        .filter(|code| !code.is_empty())
        .ok_or_else(|| Error::msg("Missing authorization code."))?;
    token_exchange(
        f,
        &endpoint(gateway, TOKEN_PATH)?,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT_ID),
            ("redirect_uri", &redirect),
            ("code", &code),
            ("code_verifier", &verifier),
        ],
    )
    .await
}

async fn login_device(f: &Flow<'_>, gateway: &str) -> Result<Value> {
    let device_endpoint = endpoint(gateway, "/v1/oauth/device")?;
    let response = post_form(
        f,
        device_endpoint.as_str(),
        &[("client_id", CLIENT_ID), ("scope", SCOPE)],
    )
    .await?;
    if !response.ok() {
        return Err(OAuthFailure::read(&response).error("Radius OAuth device authorization failed"));
    }
    let body = response.json()?;
    let missing =
        || Error::msg("Radius OAuth device authorization response is missing required fields");
    let code = optional_string(&body["device_code"]).ok_or_else(missing)?;
    let user_code = optional_string(&body["user_code"]).ok_or_else(missing)?;
    let expires = positive_number(&body["expires_in"]).ok_or_else(missing)?;
    if body["verification_uri"].is_null() || body["verification_uri"].as_str() == Some("") {
        return Err(missing());
    }
    let uri = trusted_http_url(&body["verification_uri"]).ok_or_else(|| {
        Error::msg("Untrusted verification_uri in Radius OAuth device authorization response")
    })?;
    let mut event = json!({
        "type": "device_code",
        "userCode": user_code,
        "verificationUri": uri.as_str(),
    });
    if let Some(interval) = body.get("interval") {
        event["intervalSeconds"] = interval.clone();
    }
    event["expiresInSeconds"] = body["expires_in"].clone();
    f.notify(event).await?;
    let interval = body["interval"].as_f64();
    let token_endpoint = endpoint(gateway, TOKEN_PATH)?;
    poll_device(f, expires, interval, false, || async {
        let response = post_form(
            f,
            token_endpoint.as_str(),
            &[
                ("grant_type", DEVICE_GRANT),
                ("client_id", CLIENT_ID),
                ("device_code", code),
            ],
        )
        .await?;
        if response.ok() {
            return Ok(Poll::Complete(credentials(f, response.json()?)?));
        }
        let failure = OAuthFailure::read(&response);
        match failure.code.as_deref() {
            Some("authorization_pending") => Ok(Poll::Pending),
            Some("slow_down") => Ok(Poll::SlowDown(None)),
            Some("expired_token") => Err(Error::msg("Device authorization expired.")),
            Some("access_denied") => Err(Error::msg("Device authorization was denied.")),
            _ => Err(failure.error("Radius OAuth token request failed")),
        }
    })
    .await
}

async fn token_exchange(f: &Flow<'_>, endpoint: &Url, fields: &[(&str, &str)]) -> Result<Value> {
    let response = post_form(f, endpoint.as_str(), fields).await?;
    if !response.ok() {
        return Err(OAuthFailure::read(&response).error("Radius OAuth token request failed"));
    }
    credentials(f, response.json()?)
}

fn credentials(f: &Flow<'_>, body: Value) -> Result<Value> {
    let required =
        |field: &str| Error::msg(format!("Invalid Radius OAuth response field: {field}"));
    let access = optional_string(&body["access_token"]).ok_or_else(|| required("access_token"))?;
    let refresh =
        optional_string(&body["refresh_token"]).ok_or_else(|| required("refresh_token"))?;
    let expires = positive_number(&body["expires_in"]).ok_or_else(|| required("expires_in"))?;
    let mut credential = json!({
        "type": "oauth",
        "access": access,
        "refresh": refresh,
        "expires": expiration(f.now(), expires, 60_000.0),
    });
    if let Some(scope) = body.get("scope") {
        credential["scope"] = scope.clone();
    }
    Ok(credential)
}

struct OAuthFailure {
    status: u16,
    code: Option<String>,
    description: Option<String>,
}

impl OAuthFailure {
    fn read(response: &Response) -> Self {
        let (code, description) = match response.json() {
            Ok(body) if !body.is_null() => (
                optional_string(&body["error"]).map(str::to_owned),
                optional_string(&body["error_description"]).map(str::to_owned),
            ),
            _ => (
                None,
                (!response.body.is_empty()).then(|| response.body.clone()),
            ),
        };
        Self {
            status: response.status,
            code,
            description,
        }
    }

    fn error(self, action: &str) -> Error {
        let detail = match (self.code, self.description) {
            (Some(code), Some(description)) => format!("{code}: {description}"),
            (Some(detail), None) | (None, Some(detail)) => detail,
            (None, None) => self.status.to_string(),
        };
        Error::msg(format!("{action}: {detail}"))
    }
}
