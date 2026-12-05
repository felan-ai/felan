//! Anthropic workload identity token exchange and refresh.

use crate::{HttpRuntime, OAuthRuntime, Request, Response};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use tokio::sync::watch;
use url::Url;

pub const OAUTH_BETA: &str = "oauth-2025-04-20";
const FEDERATION_BETA: &str = "oidc-federation-2026-04-01";
const MAX_ASSERTION_UNITS: usize = 16 * 1024;
const MAX_TOKEN_RESPONSE_BYTES: usize = 1 << 20;
const REQUIRED_ENV: [&str; 3] = [
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
    "ANTHROPIC_IDENTITY_TOKEN_FILE",
];
const OPTIONAL_ENV: [&str; 2] = ["ANTHROPIC_SERVICE_ACCOUNT_ID", "ANTHROPIC_WORKSPACE_ID"];

#[derive(PartialEq, Eq)]
pub struct FederationConfig {
    base_url: String,
    federation_rule_id: String,
    organization_id: String,
    identity_token_file: PathBuf,
    service_account_id: Option<String>,
    workspace_id: Option<String>,
}

impl FederationConfig {
    pub fn from_env<'a>(base_url: &str, env: impl Fn(&str) -> Option<&'a str>) -> Option<Self> {
        let get = |name| env(name).filter(|s| !s.is_empty());
        Some(Self {
            base_url: base_url.into(),
            federation_rule_id: get(REQUIRED_ENV[0])?.into(),
            organization_id: get(REQUIRED_ENV[1])?.into(),
            identity_token_file: get(REQUIRED_ENV[2])?.into(),
            service_account_id: get(OPTIONAL_ENV[0]).map(str::to_owned),
            workspace_id: get(OPTIONAL_ENV[1]).map(str::to_owned),
        })
    }

    async fn exchange(&self, runtime: &dyn OAuthRuntime) -> Result<Token, String> {
        let base = self.base_url.trim_end_matches('/');
        let endpoint = Url::parse(base)
            .map_err(|_| "Invalid token endpoint base URL: TypeError: Invalid URL".to_owned())?;
        if !endpoint.username().is_empty() || endpoint.password().is_some() {
            return Err("Token endpoint base URL must not contain credentials".into());
        }
        let loopback = matches!(
            endpoint.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        );
        if endpoint.scheme() != "https" && !(loopback && endpoint.scheme() == "http") {
            return Err(format!(
                "Refusing to send credential over non-https token endpoint \"{base}\""
            ));
        }
        let path = self.identity_token_file.display();
        let content = tokio::fs::read(&self.identity_token_file)
            .await
            .map_err(|err| format!("Failed to read identity token file at {path}: {err}"))?;
        let content = String::from_utf8_lossy(&content);
        let assertion = content.trim_matches(|c: char| {
            matches!(c, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
        });
        if assertion.is_empty() {
            return Err(format!("Identity token file at {path} is empty"));
        }
        let units = assertion.encode_utf16().count();
        if units > MAX_ASSERTION_UNITS {
            return Err(format!(
                "Identity token is {} KiB, exceeds the 16 KiB assertion limit",
                units.div_ceil(1024)
            ));
        }
        let mut body = json!({
            "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
            "assertion": assertion,
            "federation_rule_id": self.federation_rule_id,
            "organization_id": self.organization_id,
        });
        if let Some(id) = &self.service_account_id {
            body["service_account_id"] = json!(id);
        }
        if let Some(id) = &self.workspace_id {
            body["workspace_id"] = json!(id);
        }
        let url = format!("{base}/v1/oauth/token");
        let response = runtime
            .request(Request {
                method: "POST".into(),
                url: url.clone(),
                headers: [
                    ("content-type".into(), "application/json".into()),
                    (
                        "anthropic-beta".into(),
                        format!("{OAUTH_BETA},{FEDERATION_BETA}"),
                    ),
                    ("user-agent".into(), "Anthropic/JS 0.129.0".into()),
                ]
                .into(),
                body: Some(felan_json::to_string(&body)),
            })
            .await
            .map_err(|err| {
                redact_text(
                    &format!("Failed to reach token endpoint {url}: {err}"),
                    assertion,
                    None,
                )
            })?;
        let (token, expires_in) = parse_token(response, self.workspace_id.is_some(), assertion)?;
        Ok(Token {
            bearer: Arc::from(token),
            expires_at: now(runtime) + expires_in,
        })
    }
}

fn now(runtime: &dyn OAuthRuntime) -> f64 {
    runtime.now().div_euclid(1000) as f64
}

fn redact_text(text: &str, assertion: &str, token: Option<&str>) -> String {
    let redacted = text.replace(assertion, "[redacted]");
    if let Some(token) = token.filter(|s| !s.is_empty()) {
        return redacted.replace(token, "[redacted]");
    }
    redacted
}

fn redact(data: &Value, assertion: &str) -> Value {
    let token = data["access_token"].as_str();
    match data {
        Value::Object(v) => Value::Object(
            v.iter()
                .filter_map(|(k, v)| {
                    if !matches!(k.as_str(), "error" | "error_description" | "error_uri") {
                        return None;
                    }
                    Some((k.clone(), json!(redact_text(v.as_str()?, assertion, token))))
                })
                .collect(),
        ),
        Value::Array(_) => Value::Null,
        Value::String(value) => json!(redact_text(value, assertion, None)),
        _ => data.clone(),
    }
}

fn error_body(body: &str, assertion: &str) -> String {
    if let Ok(data) = felan_json::parse(body) {
        return felan_json::to_string(&redact(&data, assertion));
    }
    let body = redact_text(body, assertion, None);
    let len = body.encode_utf16().count();
    if len <= 2000 {
        return body;
    }
    let prefix = String::from_utf16_lossy(&body.encode_utf16().take(2000).collect::<Vec<_>>());
    format!("{prefix}... <{} more chars>", len - 2000)
}

fn parse_token(
    response: Response,
    workspace: bool,
    assertion: &str,
) -> Result<(String, f64), String> {
    if !response.ok() {
        let id = response
            .header("request-id")
            .filter(|s| !s.is_empty())
            .map(|s| format!(" (request-id {})", redact_text(s, assertion, None)))
            .unwrap_or_default();
        let status = response.status;
        let detail = error_body(&response.body, assertion);
        let mut error = format!("Token exchange failed with status {status}{id}: {detail}");
        if status == 401 {
            error.push_str(" Ensure your federation rule matches your identity token. ");
            if !workspace {
                error.push_str("If your federation rule is scoped to multiple workspaces, set the ANTHROPIC_WORKSPACE_ID environment variable, the 'workspace_id' config key, or the `workspaceId` option. ");
            }
            error.push_str("View your authentication events in the Workload identity page of Claude Console for more details.");
        }
        return Err(error);
    }
    let data = (response.body.len() <= MAX_TOKEN_RESPONSE_BYTES)
        .then(|| felan_json::parse(&response.body).ok())
        .flatten()
        .ok_or_else(|| {
            format!(
                "Token endpoint returned non-JSON response (status {})",
                response.status
            )
        })?;
    let detail = || felan_json::to_string(&redact(&data, assertion));
    let token = data["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Token endpoint response missing access_token: {}", detail()))?;
    match &data["token_type"] {
        Value::String(kind) if !kind.is_empty() && !kind.eq_ignore_ascii_case("bearer") => {
            return Err(format!(
                "Token endpoint response: unsupported token_type \"{}\" (want Bearer)",
                redact_text(kind, assertion, Some(token))
            ));
        }
        Value::String(_) | Value::Null | Value::Bool(false) => {}
        Value::Number(number) if number.as_f64() == Some(0.) => {}
        _ => return Err("data.token_type.toLowerCase is not a function".into()),
    }
    let expires_in = match data.get("expires_in") {
        Some(Value::String(s)) if s.trim().is_empty() => Some(0.),
        Some(Value::String(s)) => s.trim().parse().ok(),
        Some(Value::Null) => Some(0.),
        Some(Value::Bool(v)) => Some(f64::from(u8::from(*v))),
        Some(v) => v.as_f64(),
        None => None,
    }
    .filter(|n| n.is_finite())
    .ok_or_else(|| {
        format!(
            "Token endpoint response missing required fields: {}",
            detail()
        )
    })?;
    Ok((token.into(), expires_in))
}

#[derive(Default)]
pub struct FederationCache {
    runtime: OnceLock<Result<Arc<dyn OAuthRuntime>, String>>,
    current: Mutex<Option<Arc<FederationSession>>>,
}

impl FederationCache {
    pub fn with_runtime(runtime: Arc<dyn OAuthRuntime>) -> Self {
        Self {
            runtime: OnceLock::from(Ok(runtime)),
            ..Self::default()
        }
    }

    pub fn session(&self, config: FederationConfig) -> Arc<FederationSession> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(session) = &*current
            && session.config == config
        {
            return session.clone();
        }
        let runtime = self.runtime.get_or_init(|| {
            HttpRuntime::new()
                .map(|http| Arc::new(http) as Arc<dyn OAuthRuntime>)
                .map_err(|err| err.to_string())
        });
        let session = Arc::new(FederationSession {
            config,
            runtime: runtime.clone(),
            state: Mutex::default(),
        });
        *current = Some(session.clone());
        session
    }
}

#[derive(Clone)]
struct Token {
    bearer: Arc<str>,
    expires_at: f64,
}

type Refresh = Result<Token, String>;

#[derive(Default)]
struct State {
    cached: Option<Token>,
    pending: Option<watch::Receiver<Option<Refresh>>>,
    last_advisory_error: Option<f64>,
}

pub struct FederationSession {
    config: FederationConfig,
    runtime: Result<Arc<dyn OAuthRuntime>, String>,
    state: Mutex<State>,
}

impl FederationSession {
    pub async fn token(self: &Arc<Self>) -> Result<Arc<str>, String> {
        let runtime = self.runtime.as_ref().map_err(Clone::clone)?;
        let mut pending = {
            let mut state = self.lock();
            let now = now(runtime.as_ref());
            if let Some(cached) = &state.cached {
                let remaining = cached.expires_at - now;
                if remaining > 30. {
                    let bearer = cached.bearer.clone();
                    if remaining <= 120.
                        && state.pending.is_none()
                        && state.last_advisory_error.is_none_or(|t| now - t >= 5.)
                    {
                        self.refresh(&mut state, runtime.clone(), true);
                    }
                    return Ok(bearer);
                }
            }
            state
                .pending
                .clone()
                .unwrap_or_else(|| self.refresh(&mut state, runtime.clone(), false))
        };
        let result = pending
            .wait_for(Option::is_some)
            .await
            .map_err(|_| "Token exchange stopped".to_owned())?;
        match &*result {
            Some(Ok(token)) => Ok(token.bearer.clone()),
            Some(Err(error)) => Err(error.clone()),
            None => Err("Token exchange stopped".into()),
        }
    }

    pub fn invalidate(&self, bearer: &Arc<str>) {
        let mut state = self.lock();
        if state
            .cached
            .as_ref()
            .is_some_and(|cached| Arc::ptr_eq(&cached.bearer, bearer))
        {
            state.cached = None;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn refresh(
        self: &Arc<Self>,
        state: &mut State,
        runtime: Arc<dyn OAuthRuntime>,
        advisory: bool,
    ) -> watch::Receiver<Option<Refresh>> {
        let (send, receive) = watch::channel(None);
        state.pending = Some(receive.clone());
        let session = self.clone();
        tokio::spawn(async move {
            let result = session.config.exchange(runtime.as_ref()).await;
            let mut state = session.lock();
            match &result {
                Ok(token) => state.cached = Some(token.clone()),
                Err(_) if advisory => state.last_advisory_error = Some(now(runtime.as_ref())),
                Err(_) => {}
            }
            state.pending = None;
            send.send_replace(Some(result));
        });
        receive
    }
}
