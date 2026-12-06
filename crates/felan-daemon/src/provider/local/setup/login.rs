use super::{HostServicesRequest, Job, access_settings, browser_url};
use crate::{Error, Result};
use felan_auth::{HttpRuntime, LoginSession, LoginStep, OAuthRuntime, storage::AuthStorage};
use serde_json::{Value, json};
use std::{
    future::ready,
    io,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use url::Url;
use uuid::Uuid;

const MAX_ANSWER: usize = 64 * 1024;
const CALLBACK_IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) async fn login(
    input: &HostServicesRequest,
    provider: &str,
    key_name: &str,
    method: &str,
    job: &Arc<Job>,
    runtime: Option<Arc<dyn OAuthRuntime>>,
) -> Result<()> {
    job.check()?;
    input.owner.assert_current()?;
    let mut interaction = Interaction {
        job,
        secrets: Vec::new(),
        remaining: 128,
    };
    let credential = match method {
        "api_key" => api_key(provider, key_name, &mut interaction).await?,
        "oauth" => {
            let (flow, options) = oauth_options(input, provider, job).await?;
            let runtime = match runtime {
                Some(runtime) => runtime,
                None => Arc::new(HttpRuntime::new().map_err(|_| failed())?),
            };
            tokio::select! {
                biased;
                _ = job.signal.cancelled() => return job.check(),
                result = oauth(&flow, options, runtime, &mut interaction) => result?,
            }
        }
        _ => return Err(crate::commands::reject("unavailable")),
    };
    job.check()?;
    let path = input.agent_dir.join("auth.json");
    let check = felan_store::guard_owned_paths(input.owner.as_ref(), &[&path])?;
    check()?;
    let path = input.owner.assert_owns_path(&path)?;
    let mut rejected = None;
    let storage = AuthStorage::new(path);
    let result = tokio::select! {
        biased;
        _ = job.signal.cancelled() => return job.check(),
        result = storage.modify(provider, |_| {
            ready(match job.check().and_then(|()| check().map_err(Error::from)) {
                Ok(()) => Ok(Some(credential)),
                Err(error) => {
                    rejected = Some(error);
                    Err(felan_auth::Error::msg("Authentication write rejected."))
                }
            })
        }) => result,
    };
    if let Some(error) = rejected {
        return Err(error);
    }
    result.map_err(|_| failed())?;
    Ok(())
}

fn failed() -> Error {
    Error::new("unavailable", "Provider sign-in failed.")
}

async fn api_key(
    provider: &str,
    key_name: &str,
    interaction: &mut Interaction<'_>,
) -> Result<Value> {
    let ask = |message| json!({"type":"secret", "message":message});
    let text = |message| json!({"type":"text", "message":message});
    let mut credential = json!({"type":"api_key"});
    match provider {
        "cloudflare-workers-ai" | "cloudflare-ai-gateway" => {
            credential["key"] = interaction
                .ask(&ask("Enter Cloudflare API key"))
                .await?
                .into();
            credential["env"] = json!({"CLOUDFLARE_ACCOUNT_ID":interaction.ask(&ask("Enter Cloudflare account ID")).await?});
            if provider == "cloudflare-ai-gateway" {
                credential["env"]["CLOUDFLARE_GATEWAY_ID"] = interaction
                    .ask(&ask("Enter Cloudflare AI Gateway ID"))
                    .await?
                    .into();
            }
        }
        "amazon-bedrock" => {
            let method = interaction.ask(&json!({"type":"select", "message":"Select Amazon Bedrock authentication method:", "options":[
                {"id":"bearer-token", "label":"Bearer token"},
                {"id":"aws-profile", "label":"AWS profile"},
                {"id":"credential-chain", "label":"Existing AWS credential chain"}
            ]})).await?;
            if method == "bearer-token" {
                credential["key"] = interaction
                    .ask(&ask("Enter Amazon Bedrock bearer token"))
                    .await?
                    .into();
            } else {
                interaction.notify(&json!({"type":"info", "message":"Amazon Bedrock supports AWS profiles, IAM credentials, and role-based credentials.", "links":[
                    {"label":"AWS credential provider chain", "url":"https://docs.aws.amazon.com/sdkref/latest/guide/standardized-credentials.html"}
                ]}))?;
                if method == "aws-profile" {
                    credential["env"] = json!({"AWS_PROFILE":interaction.ask(&text("Enter AWS profile name")).await?});
                } else if method == "credential-chain" {
                    interaction
                        .ask(&text(
                            "Configure AWS credentials, then press Enter to continue",
                        ))
                        .await?;
                } else {
                    return Err(failed());
                }
            }
        }
        "google-vertex" => {
            let method = interaction.ask(&json!({"type":"select", "message":"Select Google Vertex AI authentication method:", "options":[
                {"id":"api-key", "label":"Google Cloud API key"},
                {"id":"adc", "label":"Application Default Credentials"},
                {"id":"service-account", "label":"Service account credentials file"}
            ]})).await?;
            if method == "api-key" {
                credential["key"] = interaction
                    .ask(&ask("Enter Google Cloud API key"))
                    .await?
                    .into();
            } else {
                if method != "adc" && method != "service-account" {
                    return Err(failed());
                }
                let message = if method == "adc" {
                    "Run `gcloud auth application-default login`, then provide the project and location."
                } else {
                    "Provide a service account credentials file, project, and location."
                };
                interaction.notify(&json!({"type":"info", "message":message, "links":[
                    {"label":"Application Default Credentials", "url":"https://cloud.google.com/docs/authentication/provide-credentials-adc"}
                ]}))?;
                credential["env"] = json!({
                    "GOOGLE_CLOUD_PROJECT":interaction.ask(&text("Enter Google Cloud project ID")).await?,
                    "GOOGLE_CLOUD_LOCATION":interaction.ask(&text("Enter Google Cloud location")).await?
                });
                if method == "service-account" {
                    let path = interaction
                        .ask(&text("Enter service account credentials file path"))
                        .await?;
                    if !path.is_empty() {
                        credential["env"]["GOOGLE_APPLICATION_CREDENTIALS"] = path.into();
                    }
                }
            }
        }
        _ => {
            let message = if provider == "discretestack" {
                "Enter your DiscreteStack API key".into()
            } else {
                format!("Enter {key_name}")
            };
            credential["key"] = interaction
                .ask(&json!({"type":"secret", "message":message}))
                .await?
                .into();
        }
    }
    Ok(credential)
}

async fn oauth_options(
    input: &HostServicesRequest,
    provider: &str,
    job: &Job,
) -> Result<(String, Value)> {
    let mut options = json!({});
    if provider == "openai" {
        let absent = |value: &Value| {
            value.is_null() || value == false || value == "" || value.as_f64() == Some(0.0)
        };
        let mut settings = access_settings(input, None::<fn(&mut Value) -> Result<()>>).await?;
        if absent(&settings["deviceId"]) {
            settings = access_settings(
                input,
                Some(|settings: &mut Value| {
                    job.check()?;
                    if absent(&settings["deviceId"]) {
                        settings["deviceId"] = Uuid::new_v4().to_string().into();
                    }
                    Ok(())
                }),
            )
            .await
            .map_err(|_| Error::new("unavailable", "Could not save the installation device ID."))?;
        }
        options["deviceId"] = settings["deviceId"].clone();
    }
    let env_names: &[&str] = match provider {
        "kimi-coding" => &["KIMI_CODE_OAUTH_HOST", "KIMI_OAUTH_HOST"],
        "openrouter" => &["PI_OAUTH_CALLBACK_HOST"],
        _ => &[],
    };
    for &name in env_names {
        if let Ok(value) = std::env::var(name) {
            options["env"][name] = value.into();
        }
    }
    if provider == "radius" || !felan_auth::OAUTH_PROVIDERS.contains(&provider) {
        let path = input
            .owner
            .assert_owns_path(&input.agent_dir.join("models.json"))?;
        let config = match std::fs::read_to_string(path) {
            Ok(raw) => felan_json::parse(&raw)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Value::Null,
            Err(error) => return Err(error.into()),
        };
        let configured = &config["providers"][provider];
        if configured["oauth"] == "radius"
            && let Some(base) = configured["baseUrl"].as_str()
        {
            options["name"] = configured["name"].as_str().unwrap_or(provider).into();
            options["gateway"] = base
                .strip_suffix("/v1/")
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base)
                .into();
            return Ok(("radius".into(), options));
        }
    }
    Ok((provider.into(), options))
}

async fn oauth(
    provider: &str,
    options: Value,
    runtime: Arc<dyn OAuthRuntime>,
    interaction: &mut Interaction<'_>,
) -> Result<Value> {
    let mut session = LoginSession::start(provider, options, runtime);
    let mut listener = None;
    let mut browser = None;
    let result = async {
        let mut step = session.advance(None).await.map_err(|_| failed())?;
        loop {
            let answer = match step {
                LoginStep::Notify(event) => {
                    interaction.notify(&event)?;
                    None
                }
                LoginStep::Prompt(prompt) => Some(Ok(interaction.ask(&prompt).await?)),
                LoginStep::PrepareCallback { uri } => match bind_callback(&uri).await {
                    Ok((socket, actual)) => {
                        listener = Some(socket);
                        Some(Ok(actual))
                    }
                    Err(error) => Some(Err(error)),
                },
                LoginStep::WaitForCallback { uri, prompt, .. } => {
                    let socket = listener.take().ok_or_else(failed)?;
                    let uri = Url::parse(&uri).map_err(|_| failed())?;
                    let (answer, stream) = wait_for_callback(
                        &mut session,
                        socket,
                        &uri,
                        &prompt,
                        provider,
                        interaction,
                    )
                    .await?;
                    if let Some(stream) = stream {
                        if provider == "openai" {
                            CallbackPage::success(provider).send(stream).await;
                        } else {
                            browser = Some(stream);
                        }
                    }
                    answer.map(Ok)
                }
                LoginStep::Complete(credential) => {
                    interaction.count()?;
                    return Ok(credential);
                }
            };
            step = session.advance(answer).await.map_err(|_| failed())?;
        }
    }
    .await;
    if let Some(stream) = browser {
        let page = if result.is_ok() {
            CallbackPage::success(provider)
        } else {
            CallbackPage::error(
                "502 Bad Gateway",
                &format!("{} sign-in failed.", provider_name(provider)),
                None,
            )
        };
        page.send(stream).await;
    }
    result
}

struct Interaction<'a> {
    job: &'a Job,
    secrets: Vec<String>,
    remaining: u8,
}

impl Interaction<'_> {
    fn count(&mut self) -> Result<()> {
        self.job.check()?;
        self.remaining = self.remaining.checked_sub(1).ok_or_else(|| {
            Error::new(
                "unavailable",
                "Provider authentication exceeded its interaction limit.",
            )
        })?;
        Ok(())
    }

    fn message(&self, value: &str, max_bytes: usize) -> Result<String> {
        if value.len() > MAX_ANSWER {
            return Err(Error::new(
                "unavailable",
                "Authentication message exceeds its bound.",
            ));
        }
        static ANSI: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
            r"(?:\x1b\[|\x9b)[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]"
        ).expect("valid terminal escape pattern")
        });
        let mut text: String = ANSI
            .replace_all(value, "")
            .chars()
            .filter(|&ch| !ch.is_control() || matches!(ch, '\t' | '\n' | '\r'))
            .collect();
        for secret in &self.secrets {
            text = text.replace(secret, "[REDACTED]");
        }
        text.truncate(text.floor_char_boundary(max_bytes));
        Ok(text)
    }

    fn prompt(&mut self, value: &Value) -> Result<Value> {
        let message = self.message(required(value, "message")?, 8192)?;
        let prompt = if value["type"] == "select" {
            let choices = value["options"].as_array().ok_or_else(failed)?.iter().map(|option| {
                let mut choice = json!({"id":required(option,"id")?, "label":self.message(required(option,"label")?,4096)?});
                if let Some(description) = nonempty(option, "description") {
                    choice["description"] = self.message(description, 4096)?.into();
                }
                Ok(choice)
            }).collect::<Result<Vec<_>>>()?;
            json!({"kind":"select", "message":message, "choices":choices})
        } else {
            let mut prompt = json!({"kind":"input", "message":message,
                "secret":matches!(value["type"].as_str(), Some("secret" | "manual_code"))});
            if let Some(placeholder) = nonempty(value, "placeholder") {
                prompt["placeholder"] = self.message(placeholder, 4096)?.into();
            }
            prompt
        };
        self.count()?;
        Ok(prompt)
    }

    fn answer(&mut self, select: bool, answer: String) -> Result<String> {
        self.count()?;
        if answer.len() > MAX_ANSWER {
            return Err(Error::new(
                "unavailable",
                "Authentication answer exceeds its bound.",
            ));
        }
        if !select && !answer.is_empty() {
            self.secrets.push(answer.clone());
        }
        Ok(answer)
    }

    async fn ask(&mut self, request: &Value) -> Result<String> {
        let prompt = self.prompt(request)?;
        let select = prompt["kind"] == "select";
        let answer = self.job.prompt(prompt).await;
        self.job.dismiss();
        self.answer(select, answer?)
    }

    fn info(&mut self, message: String) -> Result<()> {
        self.count()?;
        self.job.info(message);
        Ok(())
    }

    fn link(&mut self, label: &str, value: &str, auto_open: bool) -> Result<()> {
        if value.len() > 4096
            || browser_url(value).is_err()
            || self.secrets.iter().any(|secret| {
                value.contains(secret) || value.contains(&encode_uri_component(secret))
            })
        {
            return Ok(());
        }
        let label = self.message(label, 4096)?;
        self.count()?;
        self.job.link(&label, value, auto_open)
    }

    fn notify(&mut self, event: &Value) -> Result<()> {
        match event["type"].as_str() {
            Some("auth_url") => {
                let instructions = nonempty(event, "instructions");
                if let Some(text) = instructions {
                    self.info(self.message(text, 8192)?)?;
                }
                self.link(
                    instructions.unwrap_or("Open this URL to continue"),
                    required(event, "url")?,
                    true,
                )?;
            }
            Some("device_code") => {
                let code = required(event, "userCode")?;
                let text = self.message(code, 8192)?;
                self.link(
                    &format!("Enter code: {text}"),
                    required(event, "verificationUri")?,
                    true,
                )?;
                self.info(format!("Device code: {text}"))?;
                if !code.is_empty() {
                    self.secrets.push(code.into());
                }
            }
            _ => {
                self.info(self.message(required(event, "message")?, 8192)?)?;
                if event["type"] == "info"
                    && let Some(links) = event["links"].as_array()
                {
                    for link in links.iter().take(16) {
                        self.link(
                            link["label"].as_str().unwrap_or("More information"),
                            required(link, "url")?,
                            false,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key].as_str().ok_or_else(failed)
}

fn nonempty<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|s| !s.is_empty())
}

fn encode_uri_component(value: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

async fn bind_callback(uri: &str) -> felan_auth::Result<(TcpListener, String)> {
    let invalid = || felan_auth::Error::msg("Invalid OAuth callback URL");
    let mut uri = Url::parse(uri).map_err(|_| invalid())?;
    let addr: std::net::IpAddr = match uri.host_str() {
        Some("127.0.0.1" | "localhost") => std::net::Ipv4Addr::LOCALHOST.into(),
        Some("[::1]") => std::net::Ipv6Addr::LOCALHOST.into(),
        _ => return Err(invalid()),
    };
    if uri.scheme() != "http"
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return Err(invalid());
    }
    let listener =
        TcpListener::bind((addr, uri.port_or_known_default().ok_or_else(invalid)?)).await?;
    uri.set_port(Some(listener.local_addr()?.port()))
        .map_err(|()| invalid())?;
    Ok((listener, uri.into()))
}

async fn wait_for_callback(
    session: &mut LoginSession,
    listener: TcpListener,
    uri: &Url,
    request: &Value,
    provider: &str,
    interaction: &mut Interaction<'_>,
) -> Result<(Option<String>, Option<TcpStream>)> {
    enum Winner {
        Manual(String),
        Browser(TcpStream),
        Denied,
        Expired,
    }
    let prompt = interaction.prompt(request)?;
    let selected: Result<Winner> = async {
        let answer = interaction.job.prompt(prompt);
        tokio::pin!(answer);
        loop {
            let (stream, method, callback) = tokio::select! {
                biased;
                result = &mut answer => break Ok(Winner::Manual(result?)),
                () = session.wait_for_answer_expiry() => break Ok(Winner::Expired),
                result = next_request(&listener, uri) => result?,
            };
            match session.submit_callback(&method, callback.as_str()) {
                Ok(()) => {
                    if let Some(page) = CallbackPage::denial(provider, &callback) {
                        page.send(stream).await;
                        break Ok(Winner::Denied);
                    }
                    break Ok(Winner::Browser(stream));
                }
                Err(error) => {
                    CallbackPage::rejection(provider, &callback, &error.to_string())
                        .send(stream)
                        .await;
                }
            }
        }
    }
    .await;
    interaction.job.dismiss();
    match selected? {
        Winner::Manual(answer) => Ok((Some(interaction.answer(false, answer)?), None)),
        Winner::Browser(stream) => {
            interaction.count()?;
            Ok((None, Some(stream)))
        }
        Winner::Expired | Winner::Denied => {
            interaction.count()?;
            Ok((None, None))
        }
    }
}

async fn next_request(listener: &TcpListener, uri: &Url) -> io::Result<(TcpStream, String, Url)> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        if let Ok(Ok(Some((method, url)))) =
            tokio::time::timeout(CALLBACK_IO_TIMEOUT, read_request(&mut stream, uri)).await
        {
            return Ok((stream, method, url));
        }
        CallbackPage::error("400 Bad Request", "Invalid OAuth callback request.", None)
            .send(stream)
            .await;
    }
}

async fn read_request(stream: &mut TcpStream, uri: &Url) -> io::Result<Option<(String, Url)>> {
    let mut head = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let size = stream.read(&mut chunk).await?;
        if size == 0 || head.len() + size > 16 * 1024 {
            return Ok(None);
        }
        head.extend_from_slice(&chunk[..size]);
        if head.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            break;
        }
    }
    let parsed = (|| {
        let line = std::str::from_utf8(head.split(|&b| b == b'\n').next()?)
            .ok()?
            .strip_suffix('\r')?;
        let mut parts = line.split(' ');
        let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
        if !matches!(version, "HTTP/1.1" | "HTTP/1.0")
            || parts.next().is_some()
            || !target.starts_with('/')
            || target
                .bytes()
                .any(|b| b <= b' ' || matches!(b, b'\\' | b'#' | 127))
        {
            return None;
        }
        let origin = &uri[..url::Position::BeforePath];
        Some((
            method.into(),
            Url::parse(&format!("{origin}{target}")).ok()?,
        ))
    })();
    Ok(parsed)
}

fn provider_name(provider: &str) -> &str {
    match provider {
        "openai-codex" => "OpenAI",
        "anthropic" => "Anthropic",
        "openrouter" => "OpenRouter",
        "radius" => "Radius",
        other => other,
    }
}

fn query<'a>(url: &'a Url, name: &str) -> Option<std::borrow::Cow<'a, str>> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

struct CallbackPage {
    status: &'static str,
    body: String,
}

impl CallbackPage {
    fn success(provider: &str) -> Self {
        let message = if provider == "openai" {
            "ChatGPT authentication completed. You can close this window.".into()
        } else {
            format!(
                "Signed in to {}. You may now close this page.",
                provider_name(provider)
            )
        };
        Self::new("200 OK", "Authentication successful", &message, None)
    }

    fn denial(provider: &str, url: &Url) -> Option<Self> {
        let error = query(url, "error").filter(|value| !value.is_empty())?;
        let (message, details) = if provider == "openai" {
            (
                "ChatGPT was not connected.".into(),
                format!("Error: {error}"),
            )
        } else {
            (
                format!("{} authorization failed.", provider_name(provider)),
                query(url, "error_description")
                    .unwrap_or(error)
                    .into_owned(),
            )
        };
        Some(Self::error("400 Bad Request", &message, Some(&details)))
    }

    fn rejection(provider: &str, url: &Url, reason: &str) -> Self {
        let (status, message) = match reason {
            "Callback route not found." => ("404 Not Found", reason),
            "Missing authorization code." if provider == "openai" => {
                ("400 Bad Request", "Missing authorization code")
            }
            "State mismatch." if provider == "openai" => (
                "400 Bad Request",
                if query(url, "code").is_none_or(|value| value.is_empty()) {
                    "Missing authorization code"
                } else if query(url, "state").is_none_or(|value| value.is_empty()) {
                    "Missing OAuth state"
                } else {
                    "OAuth state mismatch"
                },
            ),
            _ => ("400 Bad Request", reason),
        };
        Self::error(status, message, None)
    }

    fn error(status: &'static str, message: &str, details: Option<&str>) -> Self {
        Self::new(status, "Authentication failed", message, details)
    }

    fn new(status: &'static str, title: &str, message: &str, details: Option<&str>) -> Self {
        let mut template = include_str!("oauth_page.html").splitn(3, "{title}");
        let start = template.next().unwrap();
        let middle = template.next().unwrap();
        let (before_message, end) = template.next().unwrap().split_once("{message}").unwrap();
        let (before_details, end) = end.split_once("{details}").unwrap();
        let message = escape_html(message);
        let details = details
            .filter(|s| !s.is_empty())
            .map_or_else(String::new, |text| {
                format!(r#"<div class="details">{}</div>"#, escape_html(text))
            });
        let body = format!(
            "{start}{title}{middle}{title}{before_message}{message}{before_details}{details}{end}"
        );
        Self { status, body }
    }

    async fn send(self, mut stream: TcpStream) {
        let response = format!(
            "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
            self.status,
            self.body.len(),
            self.body
        );
        let _ =
            tokio::time::timeout(CALLBACK_IO_TIMEOUT, stream.write_all(response.as_bytes())).await;
    }
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        let entity = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            _ => {
                escaped.push(ch);
                continue;
            }
        };
        escaped.push_str(entity);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn callback_shutdown_closes_spare_socket_and_releases_port() {
        use super::super::JobState;
        use felan_models::CancellationToken;
        use std::{sync::Mutex, task::Poll};
        use tokio::{sync::watch, time::timeout};

        struct Offline;
        #[async_trait::async_trait]
        impl OAuthRuntime for Offline {
            async fn request(
                &self,
                _: felan_auth::Request,
            ) -> felan_auth::Result<felan_auth::Response> {
                panic!("Callback test must not reach a provider");
            }
        }

        let mut port = 0;
        for manual in [true, false] {
            let job = Arc::new(Job {
                client: "fixture-client".into(),
                signal: CancellationToken::new(),
                state: Mutex::new(JobState {
                    view: json!({"state":"running"}),
                    answer: None,
                }),
                done: watch::channel(false).0,
            });
            let mut interaction = Interaction {
                job: &job,
                secrets: Vec::new(),
                remaining: 8,
            };
            let mut session = LoginSession::start("openrouter", json!({}), Arc::new(Offline));
            let LoginStep::PrepareCallback { uri } = session.advance(None).await.unwrap() else {
                panic!("Expected a callback listener");
            };
            let mut uri = Url::parse(&uri).unwrap();
            uri.set_port(Some(port)).unwrap();
            let (listener, redirect) = bind_callback(uri.as_str()).await.unwrap();
            let address = listener.local_addr().unwrap();
            port = address.port();
            let uri = Url::parse(&redirect).unwrap();
            let mut step = session.advance(Some(Ok(redirect))).await.unwrap();
            while let LoginStep::Notify(_) = step {
                step = session.advance(None).await.unwrap();
            }
            let LoginStep::WaitForCallback { prompt, .. } = step else {
                panic!("Expected a callback prompt");
            };
            let mut client = TcpStream::connect(address).await.unwrap();
            let waiting = wait_for_callback(
                &mut session,
                listener,
                &uri,
                &prompt,
                "openrouter",
                &mut interaction,
            );
            tokio::pin!(waiting);
            if manual {
                assert!(matches!(futures::poll!(&mut waiting), Poll::Pending));
                let prompt_id = job.state.lock().unwrap().view["prompt"]["id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                job.answer(&prompt_id, "fixture-manual-code".into())
                    .unwrap();
            } else {
                client
                    .write_all(
                        format!(
                            "GET {}?code=fixture-browser-code HTTP/1.1\r\nHost: {address}\r\n\r\n",
                            uri.path()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            }
            let (answer, browser) = timeout(Duration::from_secs(8), waiting)
                .await
                .unwrap()
                .unwrap();
            if manual {
                assert_eq!(answer.as_deref(), Some("fixture-manual-code"));
                assert!(browser.is_none());
                match timeout(Duration::from_secs(8), client.read(&mut [0]))
                    .await
                    .unwrap()
                {
                    Ok(0) => (),
                    Err(error) if error.kind() == io::ErrorKind::ConnectionReset => (),
                    response => panic!("Spare callback socket survived shutdown: {response:?}"),
                }
            } else {
                assert!(answer.is_none());
                assert!(browser.is_some());
            }
        }
    }

    #[tokio::test]
    async fn callback_http_pages_match_pi_recording() {
        let cases = felan_json::parse(include_str!(
            "../../../../tests/fixtures/oauth-callback-pages.json"
        ))
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let base = Url::parse(&format!("http://{address}")).unwrap();
        for (name, case) in cases.as_object().unwrap() {
            let url = base.join(case["path"].as_str().unwrap()).unwrap();
            let provider = "anthropic";
            let page = match name.as_str() {
                "success" => CallbackPage::success(provider),
                "denied" => CallbackPage::denial(provider, &url).unwrap(),
                "mismatch" => CallbackPage::rejection(provider, &url, "State mismatch."),
                "unknown" => CallbackPage::rejection(provider, &url, "Callback route not found."),
                _ => panic!("Unknown recording case {name}"),
            };
            let mut client = TcpStream::connect(address).await.unwrap();
            let (socket, _) = listener.accept().await.unwrap();
            page.send(socket).await;
            let mut response = String::new();
            client.read_to_string(&mut response).await.unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            let mut headers = head.split("\r\n");
            let status = headers
                .next()
                .unwrap()
                .split(' ')
                .nth(1)
                .unwrap()
                .parse::<u64>()
                .unwrap();
            assert_eq!(Some(status), case["status"].as_u64(), "{name}");
            let content_type = headers.find_map(|line| line.strip_prefix("Content-Type: "));
            assert_eq!(content_type, case["contentType"].as_str(), "{name}");
            assert_eq!(Some(body), case["body"].as_str(), "{name}");
        }
    }
}
