use crate::{
    authorization,
    config::{LocalOAuthConfig, ServerConfig},
    http,
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use felan_agent::CancellationToken;
use felan_extension::{
    services::{SecretAddress, SecretsService, ServiceContract},
    ui::ExtensionUi,
};
use felan_runtime::AgentRuntime;
use reqwest::{Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};
use tokio::sync::watch;
use url::Url;

pub struct OAuthCallbackResult {
    pub code: String,
    pub issuer: Option<String>,
}

/// Why a reservation ended without an authorization code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthCallbackError {
    /// The `error` value of the callback, when the authorization server sent one.
    pub code: Option<String>,
    pub message: String,
}
impl From<String> for OAuthCallbackError {
    fn from(message: String) -> Self {
        Self {
            code: None,
            message,
        }
    }
}
impl From<&str> for OAuthCallbackError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

#[async_trait]
pub trait OAuthCallbackReservation: Send + Sync {
    fn redirect_uri(&self) -> &str;
    async fn wait(&self) -> Result<OAuthCallbackResult, OAuthCallbackError>;
    fn release(&self);
}

#[async_trait]
pub trait McpOAuthCallbackService: Send + Sync {
    async fn reserve(
        &self,
        redirect_uri: &str,
        state: &str,
        signal: &CancellationToken,
        timeout_ms: Option<u64>,
    ) -> Result<Arc<dyn OAuthCallbackReservation>, String>;
    async fn open_authorization_url(
        &self,
        _url: &str,
        _signal: &CancellationToken,
    ) -> Result<(), String> {
        Err("MCP authorization URL opener is unavailable.".into())
    }
}

pub static MCP_OAUTH_CALLBACK_SERVICE: LazyLock<ServiceContract<dyn McpOAuthCallbackService>> =
    LazyLock::new(|| {
        ServiceContract::new("felan.mcp.oauth-callback", 1)
            .expect("static MCP OAuth callback service key")
    });

#[derive(Clone)]
pub(crate) struct Authentication {
    pub(crate) status: &'static str,
    pub(crate) message: String,
}

impl Authentication {
    fn cancelled(name: &str) -> Self {
        Self {
            status: "cancelled",
            message: format!("OAuth authentication for {name} was cancelled."),
        }
    }
}

type AuthenticationResult = Result<Authentication, String>;
type Authentications = Mutex<HashMap<String, Arc<ActiveAuthentication>>>;

#[derive(Default)]
struct ActiveAuthentication {
    cancelled: CancellationToken,
    result: watch::Sender<Option<AuthenticationResult>>,
}

impl ActiveAuthentication {
    async fn wait(&self) -> AuthenticationResult {
        self.result
            .subscribe()
            .wait_for(Option::is_some)
            .await
            .map_err(|_| aborted())?
            .clone()
            .unwrap_or_else(|| Err(aborted()))
    }
}

struct AuthenticationGuard<'a> {
    sessions: &'a Authentications,
    name: &'a str,
    active: Arc<ActiveAuthentication>,
}

impl Drop for AuthenticationGuard<'_> {
    fn drop(&mut self) {
        self.active.result.send_if_modified(|result| {
            if result.is_none() {
                *result = Some(Err(aborted()));
                true
            } else {
                false
            }
        });
        self.sessions.lock().unwrap().remove(self.name);
    }
}

struct Repository {
    namespace: String,
    secrets: Arc<dyn SecretsService>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    version: u8,
    server_url: String,
    oauth_profile: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_information: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens: Option<Value>,
}

impl Stored {
    fn parse(value: &str) -> Result<Self, String> {
        let invalid = || "Stored MCP OAuth credentials are invalid".to_owned();
        let v = felan_json::parse(value).map_err(|_| invalid())?;
        let valid = |record: &Value, required: &[&str], optional: &[&str]| {
            record.is_object()
                && required
                    .iter()
                    .all(|key| record.get(key).is_some_and(Value::is_string))
                && optional
                    .iter()
                    .all(|key| record.get(key).is_none_or(Value::is_string))
        };
        if v["version"].as_f64() != Some(1.0)
            || !v["serverUrl"].is_string()
            || !v["oauthProfile"].is_string()
            || v.get("clientInformation")
                .is_some_and(|c| !valid(c, &["client_id"], &["client_secret", "issuer"]))
            || v.get("tokens").is_some_and(|t| {
                !valid(
                    t,
                    &["access_token", "token_type"],
                    &["refresh_token", "issuer"],
                )
            })
        {
            return Err(invalid());
        }
        serde_json::from_value(v).map_err(|_| invalid())
    }
}

type AccountLocks = Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>;
static LOCKS: LazyLock<AccountLocks> = LazyLock::new(Mutex::default);
fn account_lock(key: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = LOCKS.lock().unwrap();
    if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
        return lock;
    }
    locks.retain(|_, lock| lock.strong_count() > 0);
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(key.into(), Arc::downgrade(&lock));
    lock
}

impl Repository {
    fn address(&self, name: &str) -> SecretAddress {
        let mut hash = Sha256::new();
        hash.update(self.namespace.as_bytes());
        hash.update([0]);
        hash.update(name.as_bytes());
        SecretAddress {
            namespace: "mcp.oauth".into(),
            key: format!("sha256-{}", hex::encode(hash.finalize())),
        }
    }

    async fn read(
        &self,
        address: &SecretAddress,
        server: &ServerConfig,
        signal: &CancellationToken,
    ) -> Result<(Option<Stored>, Option<String>), String> {
        let record = self
            .secrets
            .read(address, Some(signal))
            .await
            .map_err(|e| e.to_string())?;
        check_signal(signal)?;
        let Some(record) = record else {
            return Ok((None, None));
        };
        let stored = Stored::parse(&record.value)?;
        Ok((
            (stored.server_url == server.url).then_some(stored),
            Some(record.version),
        ))
    }
}

pub(crate) struct OAuthSession {
    repository: Repository,
    runtime: Arc<dyn AgentRuntime>,
    callback: Option<Arc<dyn McpOAuthCallbackService>>,
    ui: Arc<dyn ExtensionUi>,
    signal: CancellationToken,
    http: tokio::sync::OnceCell<Client>,
    authentications: Authentications,
}

impl OAuthSession {
    pub(crate) fn new(
        namespace: String,
        runtime: Arc<dyn AgentRuntime>,
        secrets: Arc<dyn SecretsService>,
        ui: Arc<dyn ExtensionUi>,
        callback: Option<Arc<dyn McpOAuthCallbackService>>,
        signal: CancellationToken,
    ) -> Self {
        Self {
            repository: Repository { namespace, secrets },
            runtime,
            callback,
            ui,
            signal,
            http: Default::default(),
            authentications: Default::default(),
        }
    }

    pub(crate) async fn close(&self) {
        self.signal.cancel();
        let pending: Vec<_> = self
            .authentications
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect();
        for active in pending {
            let _ = active.wait().await;
        }
    }

    pub(crate) async fn authenticate(
        &self,
        name: &str,
        server: &ServerConfig,
        signal: Option<&CancellationToken>,
    ) -> AuthenticationResult {
        self.with_signal(signal, |signal| async move {
            let unavailable = || Authentication { status: "unavailable", message: format!("OAuth authentication for {name} requires a configured host authorization console.") };
            check_signal(&signal)?;
            let Some(callback) = self.callback.as_ref() else { return Ok(unavailable()); };
            if !authorization::can_authorize(self.ui.as_ref()) { return Ok(unavailable()); }
            let (active, started) = {
                let mut sessions = self.authentications.lock().unwrap();
                check_signal(&self.signal)?;
                if let Some(active) = sessions.get(name) {
                    (active.clone(), false)
                } else {
                    let active = Arc::new(ActiveAuthentication::default());
                    sessions.insert(name.to_owned(), active.clone());
                    (active, true)
                }
            };
            if !started {
                return active.wait().await;
            }
            let _guard = AuthenticationGuard { sessions: &self.authentications, name, active: active.clone() };
            let result = tokio::select! {
                biased;
                _ = active.cancelled.cancelled() => Ok(Authentication::cancelled(name)),
                result = self.authorize(callback.clone(), name, server, signal) => result,
            };
            active.result.send_replace(Some(result.clone()));
            result
        }).await
    }

    async fn authorize(
        &self,
        callback: Arc<dyn McpOAuthCallbackService>,
        name: &str,
        server: &ServerConfig,
        signal: CancellationToken,
    ) -> Result<Authentication, String> {
        let cancelled = || Authentication::cancelled(name);
        let config = server.oauth.clone().unwrap_or_default();
        let profile = profile(&config)?;
        let address = self.repository.address(name);
        let (_, version) = self.repository.read(&address, server, &signal).await?;
        let state = random_token();
        let verifier = random_token();
        let reservation = Reservation(callback.reserve(&profile.1, &state, &signal, None).await?);
        if reservation.0.redirect_uri() != profile.1 {
            return Err("MCP OAuth callback returned a mismatched redirect URI".into());
        }
        let (issuer, token_endpoint, resource, metadata) = self.discover(server, None).await?;
        let origin = Url::parse(&issuer).map_err(|_| "MCP OAuth issuer is invalid".to_owned())?;
        let endpoint = |key: &str| {
            metadata[key]
                .as_str()
                .ok_or_else(|| format!("MCP OAuth {key} is missing"))
                .and_then(|value| checked_endpoint(value, &origin))
        };
        let mut client = if let Some(client_id) = &config.client_id {
            json!({"client_id":client_id})
        } else {
            let mut registration = json!({"redirect_uris":[profile.1],"client_name":config.client_name.as_deref().unwrap_or("Felan Code"),
                "client_uri":config.client_uri.as_deref().unwrap_or("https://github.com/felan-ai/felan"),"grant_types":["authorization_code","refresh_token"],
                "response_types":["code"],"token_endpoint_auth_method":"none"});
            if let Some(scope) = &config.scope {
                registration["scope"] = json!(scope);
            }
            let response = self
                .request(
                    server,
                    Method::POST,
                    &endpoint("registration_endpoint")?,
                    Some(("application/json", felan_json::to_string(&registration))),
                )
                .await?;
            if !response.ok() {
                return Err("MCP OAuth dynamic client registration failed".into());
            }
            let mut client = response
                .json()
                .map_err(|_| "MCP OAuth dynamic client registration is invalid".to_owned())?;
            if !client["client_id"].is_string() {
                return Err("MCP OAuth dynamic client registration is invalid".into());
            }
            if let Some(uris) = client.get("redirect_uris") {
                if !uris
                    .as_array()
                    .is_some_and(|uris| uris.iter().any(|u| u.as_str() == Some(&profile.1)))
                {
                    return Err(format!(
                        "OAuth dynamic client registration returned a mismatched redirect URI for {name}"
                    ));
                }
            } else {
                client["redirect_uris"] = json!([profile.1]);
            }
            client
        };
        client["issuer"] = json!(issuer);
        let client_id = client["client_id"]
            .as_str()
            .ok_or_else(|| "MCP OAuth client is invalid".to_owned())?
            .to_owned();
        let mut url = endpoint("authorization_endpoint")?;
        {
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            let mut query = url.query_pairs_mut();
            query.extend_pairs([
                ("response_type", "code"),
                ("client_id", &client_id),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("redirect_uri", &profile.1),
                ("state", &state),
                ("resource", &resource),
            ]);
            if let Some(scope) = &config.scope {
                query.append_pair("scope", scope);
            }
        }
        for (key, value) in config.authorization_params.iter().flatten() {
            if url.query_pairs().any(|(param, _)| param == key.as_str()) {
                return Err(format!(
                    "OAuth authorization parameter {key} is already set by the authorization server"
                ));
            }
            url.query_pairs_mut().append_pair(key, value);
        }
        let presentation_signal = signal.child_token();
        let _dismiss = presentation_signal.clone().drop_guard();
        let mut presentation = tokio::spawn({
            let ui = self.ui.clone();
            let name = name.to_owned();
            let signal = presentation_signal.clone();
            async move {
                authorization::present_authorization(
                    ui.as_ref(),
                    callback.as_ref(),
                    &name,
                    url.as_str(),
                    &signal,
                )
                .await
            }
        });
        let exchange = async {
            let result = match reservation.0.wait().await {
                Ok(result) => result,
                Err(error) if error.code.as_deref() == Some("access_denied") => {
                    return Ok(cancelled());
                }
                Err(error) => return Err(error.message),
            };
            if result.issuer.as_ref().is_some_and(|value| value != &issuer)
                || (metadata["authorization_response_iss_parameter_supported"].as_bool()
                    == Some(true)
                    && result.issuer.is_none())
            {
                return Err(
                    "MCP OAuth callback issuer does not match the authorization server".into(),
                );
            }
            let secret = if let Some(env) = &config.client_secret_env {
                self.runtime
                    .get_environment_variable(env)
                    .ok()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        format!(
                            "OAuth client secret environment variable is unavailable for {name}"
                        )
                    })
                    .map(Some)?
            } else {
                config
                    .client_secret
                    .or_else(|| client["client_secret"].as_str().map(str::to_owned))
            };
            let mut fields = vec![
                ("grant_type", "authorization_code"),
                ("code", &result.code),
                ("code_verifier", &verifier),
                ("redirect_uri", &profile.1),
                ("client_id", &client_id),
                ("resource", &resource),
            ];
            if let Some(secret) = &secret {
                fields.push(("client_secret", secret));
            }
            let body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(fields)
                .finish();
            let response = self
                .request(
                    server,
                    Method::POST,
                    &token_endpoint,
                    Some(("application/x-www-form-urlencoded", body)),
                )
                .await?;
            let mut tokens = response
                .json()
                .map_err(|_| "MCP OAuth token response is invalid".to_owned())?;
            if !response.ok() {
                if tokens["error"] == "access_denied" {
                    return Ok(cancelled());
                }
                return Err("MCP OAuth token exchange failed".into());
            }
            if !tokens["access_token"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
                || !tokens["token_type"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
            {
                return Err("MCP OAuth token response is invalid".into());
            }
            tokens["issuer"] = json!(issuer);
            let lock = account_lock(&address.key);
            let _guard = lock.lock().await;
            check_signal(&signal)?;
            let value = Stored {
                version: 1,
                server_url: server.url.clone(),
                oauth_profile: profile.0,
                client_information: Some(client),
                tokens: Some(tokens),
            };
            self.repository
                .secrets
                .write(
                    &address,
                    &felan_json::serialize(&value)
                        .map_err(|_| "MCP OAuth token response is invalid".to_owned())?,
                    version.as_deref(),
                    Some(&signal),
                )
                .await
                .map_err(|e| e.to_string())?;
            Ok(Authentication {
                status: "authenticated",
                message: String::new(),
            })
        };
        let outcome = tokio::select! {
            result = &mut presentation => {
                result.map_err(|error| error.to_string())??;
                return Ok(cancelled());
            }
            result = exchange => result,
        };
        presentation_signal.cancel();
        let _ = presentation.await;
        outcome
    }

    pub(crate) async fn logout(
        &self,
        name: &str,
        _server: &ServerConfig,
        signal: Option<&CancellationToken>,
    ) -> Result<(), String> {
        self.with_signal(signal, |signal| async move {
            let active = self.authentications.lock().unwrap().get(name).cloned();
            if let Some(active) = active {
                active.cancelled.cancel();
                let _ = active.wait().await;
            }
            let address = self.repository.address(name);
            let lock = account_lock(&address.key);
            let _guard = lock.lock().await;
            check_signal(&signal)?;
            let Some(record) = self
                .repository
                .secrets
                .read(&address, Some(&signal))
                .await
                .map_err(|e| e.to_string())?
            else {
                return Ok(());
            };
            check_signal(&signal)?;
            self.repository
                .secrets
                .remove(&address, &record.version, Some(&signal))
                .await
                .map_err(|e| e.to_string())
        })
        .await
    }

    pub(crate) async fn access_token(
        &self,
        name: &str,
        server: &ServerConfig,
        signal: &CancellationToken,
    ) -> Result<Option<String>, String> {
        self.with_signal(Some(signal), |signal| async move {
            let config = server.oauth.clone().unwrap_or_default();
            let profile = profile(&config)?;
            let address = self.repository.address(name);
            let (stored, _) = self.repository.read(&address, server, &signal).await?;
            Ok(stored
                .as_ref()
                .and_then(|v| reusable(v, &config, &profile))
                .and_then(|(_, tokens)| tokens["access_token"].as_str())
                .map(str::to_owned))
        })
        .await
    }

    pub(crate) async fn refresh_after_challenge(
        &self,
        name: &str,
        server: &ServerConfig,
        observed_token: Option<&str>,
        www_authenticate: Option<&str>,
        signal: &CancellationToken,
    ) -> Result<Option<String>, String> {
        self.with_signal(Some(signal), |signal| {
            self.refresh(name, server, observed_token, www_authenticate, signal)
        })
        .await
    }

    async fn refresh(
        &self,
        name: &str,
        server: &ServerConfig,
        observed_token: Option<&str>,
        www_authenticate: Option<&str>,
        signal: CancellationToken,
    ) -> Result<Option<String>, String> {
        let config = server.oauth.clone().unwrap_or_default();
        let profile = profile(&config)?;
        let address = self.repository.address(name);
        let lock = account_lock(&address.key);
        let _guard = lock.lock().await;
        check_signal(&signal)?;
        let (stored, version) = self.repository.read(&address, server, &signal).await?;
        let Some((client, tokens)) = stored.as_ref().and_then(|v| reusable(v, &config, &profile))
        else {
            return Ok(None);
        };
        let stored_access = tokens["access_token"].as_str().filter(|v| !v.is_empty());
        if stored_access.is_some() && stored_access != observed_token {
            return Ok(stored_access.map(str::to_owned));
        }
        let Some(refresh) = tokens["refresh_token"].as_str().filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        let client_id = client["client_id"]
            .as_str()
            .ok_or_else(|| "Stored MCP OAuth client is invalid".to_owned())?;
        let (issuer, endpoint, resource, _) = self.discover(server, www_authenticate).await?;
        for record in [client, tokens] {
            if record["issuer"]
                .as_str()
                .is_some_and(|expected| expected != issuer)
            {
                return Err(format!(
                    "OAuth authorization server changed for {name}; log out before authenticating again"
                ));
            }
        }
        let configured_secret = if let Some(env) = &config.client_secret_env {
            Some(
                self.runtime
                    .get_environment_variable(env)
                    .ok()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        format!(
                            "OAuth client secret environment variable is unavailable for {name}"
                        )
                    })?,
            )
        } else {
            config.client_secret
        };
        let secret = if config.client_id.is_some() {
            configured_secret.as_deref()
        } else {
            client["client_secret"].as_str()
        };
        let mut fields = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", client_id),
            ("resource", resource.as_str()),
        ];
        if let Some(secret) = secret {
            fields.push(("client_secret", secret));
        }
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish();
        let response = self
            .request(
                server,
                Method::POST,
                &endpoint,
                Some(("application/x-www-form-urlencoded", body)),
            )
            .await?;
        let mut next = response
            .json()
            .map_err(|_| "MCP OAuth token response is invalid".to_owned())?;
        if !response.ok() {
            let error = next["error"].as_str();
            if error == Some("invalid_grant") || error == Some("invalid_token") {
                return Ok(None);
            }
            return Err("MCP OAuth token refresh failed".into());
        }
        let access = next["access_token"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| "MCP OAuth token response is invalid".to_owned())?
            .to_owned();
        if !next["token_type"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case("bearer"))
        {
            return Err("MCP OAuth token response is invalid".into());
        }
        if !next["refresh_token"].is_string() {
            next["refresh_token"] = json!(refresh);
        }
        next["issuer"] = json!(issuer);
        let client = if config.client_id.is_some() {
            json!({"client_id":client_id,"issuer":issuer})
        } else {
            client.clone()
        };
        let value = serde_json::to_value(Stored {
            version: 1,
            server_url: server.url.clone(),
            oauth_profile: profile.0,
            client_information: Some(client),
            tokens: Some(next),
        })
        .map_err(|_| "MCP OAuth token response is invalid".to_owned())?;
        check_signal(&signal)?;
        self.repository
            .secrets
            .write(
                &address,
                &felan_json::to_string(&value),
                version.as_deref(),
                Some(&signal),
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(Some(access))
    }

    async fn with_signal<T, F, Fut>(
        &self,
        caller: Option<&CancellationToken>,
        work: F,
    ) -> Result<T, String>
    where
        F: FnOnce(CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, String>>,
    {
        let signal = self.signal.child_token();
        let _guard = signal.clone().drop_guard();
        check_signal(&signal)?;
        if let Some(caller) = caller {
            check_signal(caller)?;
        }
        tokio::select! {
            biased;
            _ = signal.cancelled() => Err(aborted()),
            _ = async { if let Some(caller) = caller { caller.cancelled().await; } else { std::future::pending::<()>().await; } } => Err(aborted()),
            result = work(signal.clone()) => result,
        }
    }

    pub(crate) async fn http(&self) -> Result<&Client, reqwest::Error> {
        self.http
            .get_or_try_init(|| async {
                felan_tls::http_client_builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .build()
            })
            .await
    }

    async fn request(
        &self,
        server: &ServerConfig,
        method: Method,
        url: &Url,
        body: Option<(&str, String)>,
    ) -> Result<Response, String> {
        let client = self
            .http()
            .await
            .map_err(|_| "MCP OAuth transport is unavailable".to_owned())?;
        let mut request = client.request(method, url.clone());
        if let Some((content_type, body)) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, content_type)
                .body(body);
        }
        let failed = || "MCP OAuth request failed".to_owned();
        tokio::time::timeout(
            Duration::from_millis(server.request_timeout_ms.unwrap_or(30_000)),
            async {
                let response = request.send().await.map_err(|_| failed())?;
                let status = response.status().as_u16();
                let body = http::read_body(response).await.map_err(|_| failed())?;
                Ok(Response { status, body })
            },
        )
        .await
        .map_err(|_| "MCP OAuth request timed out".to_owned())?
    }

    async fn discover(
        &self,
        server: &ServerConfig,
        challenge: Option<&str>,
    ) -> Result<(String, Url, String, Value), String> {
        let invalid = || "MCP OAuth discovery response is invalid".to_owned();
        let server_url = Url::parse(&server.url).map_err(|_| invalid())?;
        let hint = challenge.and_then(|header| quoted_parameter(header, "resource_metadata"));
        let mut metadata_urls = Vec::new();
        if let Some(hint) = hint {
            metadata_urls.push(checked_endpoint(hint, &server_url)?);
        }
        metadata_urls.push(well_known(&server_url, "oauth-protected-resource", false));
        if server_url.path() != "/" {
            let mut root = server_url.clone();
            root.set_path("/");
            metadata_urls.push(well_known(&root, "oauth-protected-resource", false));
        }
        let mut issuer = None;
        let mut resource = server.url.clone();
        for url in metadata_urls {
            let response = self.request(server, Method::GET, &url, None).await?;
            if response.status == 404 {
                continue;
            }
            if !response.ok() {
                return Err(invalid());
            }
            let metadata = response.json().map_err(|_| invalid())?;
            let received = metadata["resource"].as_str().ok_or_else(invalid)?;
            let uri = checked_endpoint(received, &server_url)?;
            if uri.origin() != server_url.origin()
                || (uri.path() != "/"
                    && server_url.path() != uri.path()
                    && !server_url
                        .path()
                        .strip_prefix(uri.path().trim_end_matches('/'))
                        .is_some_and(|suffix| suffix.starts_with('/')))
            {
                return Err(invalid());
            }
            resource = received.into();
            if let Some(configured) = metadata["authorization_servers"]
                .get(0)
                .and_then(Value::as_str)
            {
                issuer = Some(configured.to_owned());
            }
            break;
        }
        let issuer = issuer.unwrap_or_else(|| server_url.origin().ascii_serialization());
        let issuer_url = checked_endpoint(&issuer, &server_url)?;
        for (kind, suffix) in [
            ("oauth-authorization-server", false),
            ("openid-configuration", false),
            ("openid-configuration", true),
        ] {
            let url = well_known(&issuer_url, kind, suffix);
            let response = self.request(server, Method::GET, &url, None).await?;
            if response.status == 404 {
                continue;
            }
            if !response.ok() {
                return Err(invalid());
            }
            let metadata = response.json().map_err(|_| invalid())?;
            let actual = metadata["issuer"].as_str().ok_or_else(invalid)?;
            if checked_endpoint(actual, &server_url)? != issuer_url {
                return Err(invalid());
            }
            let endpoint = checked_endpoint(
                metadata["token_endpoint"].as_str().ok_or_else(invalid)?,
                &server_url,
            )?;
            return Ok((actual.into(), endpoint, resource, metadata));
        }
        Err(invalid())
    }
}

struct Response {
    status: u16,
    body: String,
}

impl Response {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn json(&self) -> serde_json::Result<Value> {
        felan_json::parse(&self.body)
    }
}

struct Reservation(Arc<dyn OAuthCallbackReservation>);
impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn random_token() -> String {
    let mut bytes = [0; 32];
    rand::fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn quoted_parameter<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split([',', ' ']).find_map(|part| {
        let (field, value) = part.trim().split_once('=')?;
        field
            .eq_ignore_ascii_case(name)
            .then_some(value)?
            .strip_prefix('"')?
            .strip_suffix('"')
    })
}

fn well_known(url: &Url, kind: &str, suffix: bool) -> Url {
    let mut url = url.clone();
    url.set_query(None);
    url.set_fragment(None);
    let path = url.path().trim_end_matches('/');
    let path = if suffix {
        format!("{path}/.well-known/{kind}")
    } else {
        format!("/.well-known/{kind}{path}")
    };
    url.set_path(&path);
    url
}

fn checked_endpoint(value: &str, from: &Url) -> Result<Url, String> {
    let invalid = || "MCP OAuth endpoint is invalid".to_owned();
    let url = Url::parse(value).map_err(|_| invalid())?;
    let is_loopback =
        |url: &Url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || (url.scheme() != "https" && !(url.scheme() == "http" && is_loopback(&url)))
        || (is_loopback(&url) && !is_loopback(from))
    {
        return Err(invalid());
    }
    Ok(url)
}

fn check_signal(signal: &CancellationToken) -> Result<(), String> {
    if signal.is_cancelled() {
        Err(aborted())
    } else {
        Ok(())
    }
}
fn aborted() -> String {
    "MCP operation aborted".into()
}

struct Profile(String, String);
fn profile(config: &LocalOAuthConfig) -> Result<Profile, String> {
    let redirect = Url::parse(
        config
            .redirect_uri
            .as_deref()
            .unwrap_or("http://127.0.0.1:3118/callback"),
    )
    .map_err(|_| "OAuth redirectUri must be an absolute URL".to_owned())?;
    if redirect.scheme() != "http"
        || !matches!(
            redirect.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        )
        || redirect.port().is_none()
        || !redirect.username().is_empty()
        || redirect.password().is_some()
        || redirect.query().is_some()
        || redirect.fragment().is_some()
    {
        return Err("OAuth redirectUri must be an HTTP loopback URL with an explicit port and no credentials, query, or fragment".into());
    }
    let mut value = json!({"redirectUri":redirect.as_str()});
    if let Some(scope) = &config.scope {
        value["scope"] = json!(scope);
    }
    value["clientName"] = json!(config.client_name.as_deref().unwrap_or("Felan Code"));
    value["clientUri"] = json!(
        config
            .client_uri
            .as_deref()
            .unwrap_or("https://github.com/felan-ai/felan")
    );
    if let Some(params) = &config.authorization_params {
        let mut entries = params.iter().collect::<Vec<_>>();
        let collator = icu_collator::Collator::try_new(Default::default(), Default::default())
            .map_err(|_| "OAuth profile collation failed".to_owned())?;
        entries.sort_by(|(left, _), (right, _)| collator.compare(left, right));
        value["authorizationParams"] = json!(entries);
    }
    Ok(Profile(felan_json::to_string(&value), redirect.into()))
}

fn reusable<'a>(
    stored: &'a Stored,
    config: &LocalOAuthConfig,
    profile: &Profile,
) -> Option<(&'a Value, &'a Value)> {
    if stored.oauth_profile != profile.0 {
        return None;
    }
    let client = stored.client_information.as_ref()?;
    let tokens = stored.tokens.as_ref()?;
    if let Some(configured) = &config.client_id {
        if client["client_id"].as_str() != Some(configured) {
            return None;
        }
    } else if !client["redirect_uris"]
        .as_array()
        .is_some_and(|uris| uris.iter().any(|u| u.as_str() == Some(&profile.1)))
    {
        return None;
    }
    Some((client, tokens))
}
