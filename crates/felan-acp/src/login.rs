use std::{
    collections::HashSet,
    io,
    path::PathBuf,
    sync::{Arc, LazyLock},
    time::Duration,
};

use felan_client::{
    LaunchCommand, RequestOptions, SessionClient, SessionClientOptions,
    application::client_daemon_target, setup_status_operation, validate_setup_status,
};
use felan_protocol::{ClientKind, Operation};
use regex::Regex;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::rpc::js_trim;

const MAX_INPUT: usize = 64 * 1024;
const JOB_READ_INTERVAL: Duration = Duration::from_millis(500);
const ESCAPE_SEQUENCE_TIMEOUT: Duration = Duration::from_millis(500);

pub type OpenLoginLink = Arc<dyn Fn(&Url) + Send + Sync>;

pub struct LoginOptions {
    pub runtime_path: PathBuf,
    pub tty: bool,
    pub client_version: String,
    pub launch: Option<LaunchCommand>,
    pub cancellation: CancellationToken,
    pub open_browser: Option<OpenLoginLink>,
}

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("Authentication cancelled")]
    Cancelled,
    #[error("Authentication failed: {0}")]
    Failed(String),
}

pub async fn login(
    options: LoginOptions,
    input: impl AsyncBufRead + Unpin,
    output: impl AsyncWrite + Unpin,
) -> Result<(), LoginError> {
    let target = client_daemon_target(&options.runtime_path).map_err(|e| failed(&e.message))?;
    let mut client_options =
        SessionClientOptions::new(target, options.client_version, ClientKind::Tui);
    client_options.launch = options.launch;
    let client = SessionClient::new(client_options).map_err(|e| failed(&e.message))?;
    let mut terminal = Terminal {
        input,
        output,
        tty: options.tty,
        secrets: Vec::new(),
        cancellation: options.cancellation,
        open_browser: options.open_browser,
    };
    let result = tokio::select! {
        result = client.connect() => match result {
            Ok(_) => run(&client, &mut terminal).await,
            Err(error) => Err(failed(&error.message)),
        },
        () = terminal.cancellation.cancelled() => Err(LoginError::Cancelled),
    };
    client.close().await;
    match result {
        Ok(()) => {
            terminal.line("Authentication saved by the daemon.").await?;
            Ok(())
        }
        Err(LoginError::Cancelled) => {
            if !terminal.cancellation.is_cancelled() {
                terminal.line("Authentication cancelled.").await?;
            }
            Err(LoginError::Cancelled)
        }
        Err(LoginError::Failed(message)) => {
            let mut message = message;
            for secret in &terminal.secrets {
                if !secret.is_empty() {
                    message = message.replace(secret, "[REDACTED_SECRET]");
                }
            }
            Err(LoginError::Failed(message))
        }
    }
}

fn failed(message: &str) -> LoginError {
    LoginError::Failed(crate::updates::sanitize_error(message))
}

async fn request(
    client: &SessionClient,
    op: Operation,
    params: Value,
) -> Result<Value, LoginError> {
    let response = client
        .request(op, params, RequestOptions::default())
        .await
        .map_err(|e| failed(&e.message))?;
    if response["outcome"] != "accepted" {
        return Err(failed(
            "Setup could not be completed. Retry /login or /dependencies.",
        ));
    }
    Ok(response["result"].clone())
}

struct Terminal<I, O> {
    input: I,
    output: O,
    tty: bool,
    secrets: Vec<String>,
    cancellation: CancellationToken,
    open_browser: Option<OpenLoginLink>,
}

impl<I: AsyncBufRead + Unpin, O: AsyncWrite + Unpin> Terminal<I, O> {
    async fn write(&mut self, text: &str) -> Result<(), LoginError> {
        self.output
            .write_all(text.as_bytes())
            .await
            .map_err(|e| failed(&e.to_string()))?;
        self.output
            .flush()
            .await
            .map_err(|e| failed(&e.to_string()))
    }
    async fn line(&mut self, text: &str) -> Result<(), LoginError> {
        self.write(&format!("{text}\n")).await
    }
    async fn select(
        &mut self,
        message: &str,
        choices: &[(String, String, String)],
    ) -> Result<Option<String>, LoginError> {
        self.line(&safe_prompt(message, &self.secrets)).await?;
        for (index, (_, label, description)) in choices.iter().enumerate() {
            let description = if description.is_empty() {
                String::new()
            } else {
                format!(" — {}", single_line(description, &self.secrets))
            };
            self.line(&format!(
                "  {}. {}{}",
                index + 1,
                single_line(label, &self.secrets),
                description
            ))
            .await?;
        }
        loop {
            let Some(answer) = self
                .read_line("Selection (Enter to cancel): ", false)
                .await?
            else {
                return Ok(None);
            };
            let answer = js_trim(&answer);
            if answer.is_empty() {
                return Ok(None);
            }
            if let Some(index) = selection_number(answer)
                && let Some((id, _, _)) = index.checked_sub(1).and_then(|i| choices.get(i))
            {
                return Ok(Some(id.clone()));
            }
            self.line("Enter one of the listed numbers.").await?;
        }
    }
    async fn read_line(
        &mut self,
        prompt: &str,
        secret: bool,
    ) -> Result<Option<String>, LoginError> {
        if secret && !self.tty {
            return Err(failed("Secret input requires an interactive terminal"));
        }
        let _mode = if secret {
            Some(RawMode::new().map_err(|e| failed(&e.to_string()))?)
        } else {
            None
        };
        self.write(prompt).await?;
        let mut bytes = Vec::new();
        loop {
            let mut byte = [0];
            let count = tokio::select! {
                result = self.input.read(&mut byte) => result.map_err(|e| failed(&e.to_string()))?,
                () = self.cancellation.cancelled() => return Err(LoginError::Cancelled),
            };
            if count == 0 {
                if !self.tty || secret {
                    self.line("").await?;
                }
                return Ok(None);
            }
            if secret {
                match byte[0] {
                    b'\r' | b'\n' => break,
                    27 if self.escape_has_continuation().await? => continue,
                    3 | 4 | 27 => {
                        self.line("").await?;
                        return Ok(None);
                    }
                    8 | 127 => {
                        while bytes.pop().is_some_and(|b| b & 0xc0 == 0x80) {}
                        continue;
                    }
                    0..=31 => continue,
                    _ => {}
                }
            } else if byte[0] == b'\n' {
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
                break;
            }
            bytes.push(byte[0]);
            if bytes.len() > MAX_INPUT {
                return Err(failed("Terminal input exceeds the maximum size"));
            }
        }
        if !self.tty || secret {
            self.line("").await?;
        }
        let value =
            String::from_utf8(bytes).map_err(|_| failed("Terminal input is not valid UTF-8"))?;
        if secret && !value.is_empty() {
            self.secrets.push(value.clone());
        }
        Ok(Some(value))
    }

    async fn escape_has_continuation(&mut self) -> Result<bool, LoginError> {
        let continuation = async {
            let mut byte = [0];
            if self.input.read(&mut byte).await? == 0 {
                return Ok::<_, io::Error>(false);
            }
            if matches!(byte[0], b'[' | b'O') {
                while self.input.read(&mut byte).await? != 0 {
                    if (0x40..=0x7e).contains(&byte[0]) {
                        break;
                    }
                }
            }
            Ok(true)
        };
        tokio::select! {
            result = tokio::time::timeout(ESCAPE_SEQUENCE_TIMEOUT, continuation) => match result {
                Ok(result) => result.map_err(|error| failed(&error.to_string())),
                Err(_) => Ok(false),
            },
            () = self.cancellation.cancelled() => Err(LoginError::Cancelled),
        }
    }
}

#[cfg(unix)]
struct RawMode(nix::sys::termios::Termios);
#[cfg(unix)]
impl RawMode {
    fn new() -> io::Result<Self> {
        use nix::sys::termios::{self, LocalFlags, SetArg};
        let stdin = io::stdin();
        let original = termios::tcgetattr(&stdin)?;
        let mut raw = original.clone();
        raw.local_flags
            .remove(LocalFlags::ECHO | LocalFlags::ICANON | LocalFlags::ISIG | LocalFlags::IEXTEN);
        termios::tcsetattr(&stdin, SetArg::TCSANOW, &raw)?;
        Ok(Self(original))
    }
}
#[cfg(unix)]
impl Drop for RawMode {
    fn drop(&mut self) {
        let _ =
            nix::sys::termios::tcsetattr(io::stdin(), nix::sys::termios::SetArg::TCSANOW, &self.0);
    }
}
#[cfg(not(unix))]
struct RawMode;
#[cfg(not(unix))]
impl RawMode {
    fn new() -> io::Result<Self> {
        Err(io::Error::other(
            "Secret input requires an interactive terminal",
        ))
    }
}

fn selection_number(value: &str) -> Option<usize> {
    if let Some(prefix) = value.as_bytes().get(..2) {
        let radix = match prefix {
            b"0x" | b"0X" => Some(16),
            b"0b" | b"0B" => Some(2),
            b"0o" | b"0O" => Some(8),
            _ => None,
        };
        if let Some(radix) = radix {
            return usize::from_str_radix(&value[2..], radix).ok();
        }
    }
    let number: f64 = value.parse().ok()?;
    (number >= 1. && number < usize::MAX as f64 && number.fract() == 0.).then_some(number as usize)
}

fn safe_prompt(value: &str, secrets: &[String]) -> String {
    static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
        [
        (r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*?-----END [^-]*PRIVATE KEY-----", "[REDACTED_PRIVATE_KEY]"),
        (r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*$", "[REDACTED_PRIVATE_KEY]"),
        (r"(?-u:\b)(?:sk-[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{12,})(?-u:\b)", "[REDACTED_TOKEN]"),
        (r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]+", "${1}[REDACTED_TOKEN]"),
        (r"(?i)((?:api[-_ ]?key|access[-_ ]?token|refresh[-_ ]?token|password|client[-_ ]?secret)\s*[:=]\s*)[^\s]+", "${1}[REDACTED_SECRET]"),
        (r"(?i)([?&](?:access_token|api_key|client_secret|password|refresh_token|token)=)[^&#\s]*", "${1}[REDACTED_SECRET]"),
    ].into_iter().map(|(pattern, replacement)| (Regex::new(pattern).expect("valid regex"), replacement)).collect()
    });
    let mut value = value.to_owned();
    for secret in secrets {
        if !secret.is_empty() {
            value = value.replace(secret, "[REDACTED_SECRET]");
        }
    }
    truncate(&mut value);
    for (pattern, replacement) in &*RULES {
        value = pattern.replace_all(&value, *replacement).into_owned();
    }
    value = value.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| !matches!(*c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}')).collect();
    truncate(&mut value);
    value
}
fn truncate(value: &mut String) {
    if value.len() > MAX_INPUT {
        let mut end = MAX_INPUT;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
}
fn single_line(value: &str, secrets: &[String]) -> String {
    let value = safe_prompt(value, secrets)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if value.is_empty() {
        "Unnamed".into()
    } else {
        value
    }
}

async fn run<I: AsyncBufRead + Unpin, O: AsyncWrite + Unpin>(
    client: &SessionClient,
    terminal: &mut Terminal<I, O>,
) -> Result<(), LoginError> {
    let operation = setup_operation(client.capabilities().as_deref().map(|h| h.operations.as_slice()))
        .ok_or_else(|| failed("This daemon does not support interactive setup. Upgrade or restart it before using /login or /dependencies."))?;
    let catalog = validate_status(request(client, operation, json!({})).await?)?;
    let providers = catalog["providers"]
        .as_array()
        .ok_or_else(|| failed("Setup could not be completed. Retry /login or /dependencies."))?;
    let mut options = providers
        .iter()
        .flat_map(|p| {
            p["methods"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |m| m.as_str().map(|m| (p, m)))
        })
        .collect::<Vec<_>>();
    options.sort_by_key(|(p, _)| p["label"].as_str().unwrap_or("").to_lowercase());
    let mut page = "types";
    let mut auth_type = "";
    loop {
        if page == "types" {
            let mut choices = vec![
                (
                    "oauth".into(),
                    "Sign in with an account".into(),
                    String::new(),
                ),
                (
                    "api_key".into(),
                    "Sign in with an API key".into(),
                    String::new(),
                ),
            ];
            if let Some((radius, _)) = options
                .iter()
                .find(|(p, m)| p["id"] == "radius" && *m == "oauth")
            {
                choices.push((
                    "radius".into(),
                    format!(
                        "Sign in with {}{}",
                        text(&radius["label"]),
                        status(radius, "oauth")
                    ),
                    String::new(),
                ));
            }
            let Some(choice) = terminal
                .select("Select authentication method:", &choices)
                .await?
            else {
                return Err(LoginError::Cancelled);
            };
            if choice == "radius" {
                let (p, method) = options
                    .iter()
                    .find(|(p, m)| p["id"] == "radius" && *m == "oauth")
                    .ok_or_else(|| {
                        failed("Setup could not be completed. Retry /login or /dependencies.")
                    })?;
                match start(client, terminal, p, method).await? {
                    Flow::Completed => return Ok(()),
                    Flow::Back => continue,
                }
            }
            auth_type = if choice == "oauth" {
                "oauth"
            } else {
                "api_key"
            };
            page = "providers";
        }
        let available: Vec<_> = options
            .iter()
            .filter(|(_, method)| *method == auth_type)
            .collect();
        if available.is_empty() {
            return Err(failed(if auth_type == "oauth" {
                "No account providers available."
            } else {
                "No API key providers available."
            }));
        }
        let choices = available
            .iter()
            .map(|(p, method)| {
                (
                    format!("{}:{method}", text(&p["id"])),
                    format!("{}{}", text(&p["label"]), status(p, method)),
                    format!("{} {method} {}", text(&p["id"]), text(&p["apiKeyName"])),
                )
            })
            .collect::<Vec<_>>();
        let Some(choice) = terminal
            .select("Select provider to configure:", &choices)
            .await?
        else {
            page = "types";
            continue;
        };
        let Some((provider, method)) = available
            .into_iter()
            .find(|(p, m)| format!("{}:{m}", text(&p["id"])) == choice)
        else {
            return Err(LoginError::Cancelled);
        };
        if *method == "api_key" && provider["apiKeyLogin"] != true {
            let label = format!(
                "{} is configured outside Felan.",
                provider["apiKeyName"].as_str().unwrap_or("Authentication")
            );
            let _ = terminal
                .select(
                    &format!("{} setup", text(&provider["label"])),
                    &[("back".into(), label, String::new())],
                )
                .await?;
            continue;
        }
        match start(client, terminal, provider, method).await? {
            Flow::Completed => return Ok(()),
            Flow::Back => {}
        }
    }
}

fn setup_operation(operations: Option<&[String]>) -> Option<Operation> {
    let operations = operations?;
    if [
        "host.setup.catalog",
        "host.setup.start",
        "host.setup.read",
        "host.setup.answer",
        "host.setup.cancel",
    ]
    .iter()
    .any(|required| !operations.iter().any(|op| op == required))
    {
        return None;
    }
    Some(setup_status_operation(operations))
}

fn validate_status(status: Value) -> Result<Value, LoginError> {
    let invalid = || failed("Setup could not be completed. Retry /login or /dependencies.");
    validate_setup_status(&status).map_err(|_| invalid())?;
    Ok(status)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}
fn status(provider: &Value, method: &str) -> String {
    let status = &provider["status"];
    if status.is_null() {
        return " • not configured".into();
    }
    let kind = text(&status["type"]);
    if kind != method {
        return format!(
            " • {} configured",
            if kind == "api_key" {
                "API key"
            } else if provider["subscription"] == true {
                "subscription"
            } else {
                "account"
            }
        );
    }
    let source = text(&status["source"]);
    if source.is_empty() || source == "OAuth" || source == "stored credential" {
        return " ✓ configured".into();
    }
    static ENV: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[A-Z][A-Z0-9_]*(?:, [A-Z][A-Z0-9_]*)*$").expect("valid regex")
    });
    if ENV.is_match(source) {
        format!(" ✓ env: {source}")
    } else {
        format!(" ✓ {source}")
    }
}

enum Flow {
    Completed,
    Back,
}

async fn start<I: AsyncBufRead + Unpin, O: AsyncWrite + Unpin>(
    client: &SessionClient,
    terminal: &mut Terminal<I, O>,
    provider: &Value,
    method: &str,
) -> Result<Flow, LoginError> {
    let mut job = request(
        client,
        Operation::HostSetupStart,
        json!({"kind":"login", "provider":provider["id"], "method":method}),
    )
    .await?;
    let id = text(&job["id"]).to_owned();
    if id.is_empty() || job["kind"] != "login" {
        return Err(failed(
            "Setup could not be completed. Retry /login or /dependencies.",
        ));
    }
    let result = monitor(client, terminal, text(&provider["label"]), &mut job).await;
    if !terminal_job(&job) {
        let _ = tokio::time::timeout(
            Duration::from_millis(1500),
            request(client, Operation::HostSetupCancel, json!({"jobId":id})),
        )
        .await;
    }
    if matches!(result, Ok(Flow::Back)) {
        while !terminal.cancellation.is_cancelled() && !terminal_job(&job) {
            job = request(client, Operation::HostSetupRead, json!({"jobId":id})).await?;
            if !terminal_job(&job) {
                tokio::time::sleep(JOB_READ_INTERVAL).await;
            }
        }
    }
    result
}
fn terminal_job(job: &Value) -> bool {
    matches!(text(&job["state"]), "completed" | "cancelled" | "failed")
}

async fn monitor<I: AsyncBufRead + Unpin, O: AsyncWrite + Unpin>(
    client: &SessionClient,
    terminal: &mut Terminal<I, O>,
    provider: &str,
    job: &mut Value,
) -> Result<Flow, LoginError> {
    let mut answered = String::new();
    let mut next_read = tokio::time::Instant::now() + JOB_READ_INTERVAL;
    let mut opened = HashSet::new();
    loop {
        if terminal_job(job) {
            return if job["state"] == "completed" {
                Ok(Flow::Completed)
            } else {
                Err(failed(&format!(
                    "{} {provider}. {}",
                    if job["state"] == "cancelled" {
                        "Login cancelled for"
                    } else {
                        "Failed to login to"
                    },
                    text(&job["message"])
                )))
            };
        }
        if let Some(open_browser) = &terminal.open_browser {
            for link in crate::rpc::items(&job["links"]) {
                let href = text(&link["url"]);
                if link["autoOpen"] == true
                    && !opened.contains(href)
                    && let Ok(url) = Url::parse(href)
                    && matches!(url.scheme(), "http" | "https")
                    && url.username().is_empty()
                    && url.password().is_none()
                    && !href.bytes().any(|byte| byte <= b' ' || byte == 127)
                {
                    opened.insert(href.to_owned());
                    open_browser(&url);
                }
            }
        }
        let id = text(&job["id"]).to_owned();
        let prompt = if job["state"] == "waiting" && text(&job["prompt"]["id"]) != answered {
            job.get("prompt").filter(|p| !p.is_null()).cloned()
        } else {
            None
        };
        let mut next_job = None;
        {
            let view = present(terminal, provider, job, prompt.as_ref());
            tokio::pin!(view);
            loop {
                tokio::select! {
                    action = &mut view => {
                        match action? {
                            Some(answer) => {
                                let prompt_id = prompt.as_ref().map(|p| text(&p["id"])).unwrap_or("");
                                if prompt_id.is_empty() { return Ok(Flow::Back); }
                                request(client, Operation::HostSetupAnswer, json!({"jobId":id, "promptId":prompt_id, "text":answer})).await?;
                                answered = prompt_id.to_owned();
                                break;
                            }
                            None => return Ok(Flow::Back),
                        }
                    }
                    () = tokio::time::sleep_until(next_read) => {
                        let next = request(client, Operation::HostSetupRead, json!({"jobId":id})).await?;
                        next_read = tokio::time::Instant::now() + JOB_READ_INTERVAL;
                        if next["id"] != job["id"] || next["kind"] != job["kind"] { return Err(failed("Setup job identity changed.")); }
                        if next != *job { next_job = Some(next); break; }
                    }
                }
            }
        }
        if let Some(next) = next_job {
            *job = next;
        }
    }
}

async fn present<I: AsyncBufRead + Unpin, O: AsyncWrite + Unpin>(
    terminal: &mut Terminal<I, O>,
    provider: &str,
    job: &Value,
    prompt: Option<&Value>,
) -> Result<Option<String>, LoginError> {
    terminal
        .line(&safe_prompt(
            &format!("Login to {provider}"),
            &terminal.secrets,
        ))
        .await?;
    if let Some(links) = job["links"].as_array() {
        for link in links {
            terminal
                .line(&safe_prompt(
                    &format!("{}\n{}", text(&link["url"]), text(&link["label"])),
                    &terminal.secrets,
                ))
                .await?;
        }
    }
    if let Some(prompt) = prompt {
        terminal
            .line(&safe_prompt(text(&job["message"]), &terminal.secrets))
            .await?;
        let message = safe_prompt(text(&prompt["message"]), &terminal.secrets);
        if prompt["kind"] == "select" {
            let choices = prompt["choices"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    (
                        text(&c["id"]).into(),
                        text(&c["label"]).into(),
                        text(&c["description"]).into(),
                    )
                })
                .collect::<Vec<_>>();
            return terminal.select(&message, &choices).await;
        }
        let placeholder = prompt["placeholder"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| format!(" ({})", single_line(s, &terminal.secrets)))
            .unwrap_or_default();
        let secret = prompt["secret"] == true;
        let answer = terminal
            .read_line(&format!("{message}{placeholder}: "), secret)
            .await?;
        if !secret && let Some(value) = answer.as_ref().filter(|value| !value.is_empty()) {
            terminal.secrets.push(value.clone());
        }
        return Ok(answer);
    }
    let message = job["message"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("Waiting for daemon authentication…");
    terminal
        .line(&safe_prompt(message, &terminal.secrets))
        .await?;
    tokio::select! { () = terminal.cancellation.cancelled() => Err(LoginError::Cancelled), () = std::future::pending::<()>() => Ok(None) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn setup_operation_prefers_status_and_falls_back_to_catalog() {
        let mut operations = [
            "host.setup.catalog",
            "host.setup.start",
            "host.setup.read",
            "host.setup.answer",
            "host.setup.cancel",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            setup_operation(Some(&operations)),
            Some(Operation::HostSetupCatalog)
        );
        operations.push("host.setup.status".into());
        assert_eq!(
            setup_operation(Some(&operations)),
            Some(Operation::HostSetupStatus)
        );
        operations.retain(|op| op != "host.setup.catalog");
        assert_eq!(setup_operation(Some(&operations)), None);
        assert_eq!(setup_operation(None), None);
    }

    #[test]
    fn setup_status_validates_schema_and_unique_ids() {
        let provider = json!({
            "id": "example", "label": "Example", "configured": false,
            "subscription": false, "apiKeyLogin": true, "methods": ["api_key"]
        });
        let dependency = json!({
            "id": "tool", "label": "Tool", "description": "", "enabled": true,
            "available": false, "installable": true, "needsSetup": false,
            "installing": true
        });
        let status =
            json!({"providers": [provider], "credentials": [], "dependencies": [dependency]});
        assert!(validate_status(status.clone()).is_ok());
        let mut duplicate_provider = status.clone();
        duplicate_provider["providers"]
            .as_array_mut()
            .unwrap()
            .push(status["providers"][0].clone());
        assert!(validate_status(duplicate_provider).is_err());
        let mut duplicate_dependency = status.clone();
        duplicate_dependency["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(status["dependencies"][0].clone());
        assert!(validate_status(duplicate_dependency).is_err());
        let mut malformed = status;
        malformed["dependencies"][0]["installing"] = json!("yes");
        assert!(validate_status(malformed).is_err());
    }

    async fn menu(input: &[u8]) -> Vec<u8> {
        let mut terminal = Terminal {
            input: Cursor::new(input),
            output: Vec::new(),
            tty: false,
            secrets: Vec::new(),
            cancellation: CancellationToken::new(),
            open_browser: None,
        };
        let choices = vec![
            (
                "oauth".into(),
                "Sign in with an account".into(),
                String::new(),
            ),
            (
                "api_key".into(),
                "Sign in with an API key".into(),
                String::new(),
            ),
            (
                "radius".into(),
                "Sign in with Radius • not configured".into(),
                String::new(),
            ),
        ];
        assert_eq!(
            terminal
                .select("Select authentication method:", &choices)
                .await
                .unwrap(),
            None
        );
        terminal.line("Authentication cancelled.").await.unwrap();
        terminal.output
    }

    fn repository_bytes(path: &str) -> &'static [u8] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        Box::leak(std::fs::read(path).unwrap().into_boxed_slice())
    }
    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn cancelled_menu_matches_recording() {
        assert_eq!(
            menu(b"\n").await,
            repository_bytes("migration/acp-cases/reference/login-cancel-menu/terminal.stdout")
        );
    }

    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn invalid_selection_matches_recording() {
        assert_eq!(
            menu(b"999\n\n").await,
            repository_bytes(
                "migration/acp-cases/reference/login-invalid-selection/terminal.stdout"
            )
        );
    }

    #[tokio::test]
    async fn secret_input_rejects_pipes_without_writing_prompt() {
        let mut terminal = Terminal {
            input: Cursor::new(b"key\n"),
            output: Vec::new(),
            tty: false,
            secrets: Vec::new(),
            cancellation: CancellationToken::new(),
            open_browser: None,
        };
        assert!(matches!(
            terminal.read_line("Key: ", true).await,
            Err(LoginError::Failed(_))
        ));
        assert!(terminal.output.is_empty());
    }

    #[tokio::test]
    async fn rejects_oversized_input() {
        let input = vec![b'x'; MAX_INPUT + 1];
        let mut terminal = Terminal {
            input: Cursor::new(input),
            output: Vec::new(),
            tty: false,
            secrets: Vec::new(),
            cancellation: CancellationToken::new(),
            open_browser: None,
        };
        assert!(matches!(
            terminal.read_line("Input: ", false).await,
            Err(LoginError::Failed(_))
        ));
    }

    #[test]
    fn prompt_redacts_secrets_and_control_characters() {
        let secrets = vec!["my-secret".to_string()];
        assert_eq!(
            safe_prompt("my-secret\x1b Bearer abc123", &secrets),
            "[REDACTED_SECRET] Bearer [REDACTED_TOKEN]"
        );
    }
}
