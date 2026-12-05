use crate::{Error, OAuthRuntime, Request, Response, Result, device, openai, other};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use url::Url;

pub enum LoginStep {
    Notify(Value),
    Prompt(Value),
    PrepareCallback {
        uri: String,
    },
    WaitForCallback {
        uri: String,
        state: String,
        prompt: Value,
    },
    Complete(Value),
}

type Answer = oneshot::Sender<Result<String>>;
type Step = (LoginStep, Option<Answer>);
pub struct LoginSession {
    steps: mpsc::Receiver<Step>,
    answer: Option<Answer>,
    callback: Option<(String, String)>,
    from_callback: Arc<AtomicBool>,
    provider: String,
    task: Option<JoinHandle<Result<Value>>>,
}

impl LoginSession {
    pub fn start(provider: &str, options: Value, runtime: Arc<dyn OAuthRuntime>) -> Self {
        let (sender, steps) = mpsc::channel(1);
        let provider = provider.to_owned();
        let id = provider.clone();
        let from_callback = Arc::new(AtomicBool::new(false));
        let source = from_callback.clone();
        let task = tokio::spawn(async move {
            let f = Flow {
                runtime: &*runtime,
                from_callback: &source,
                sender: Some(&sender),
                options: &options,
            };
            match provider.as_str() {
                "openai" | "openai-codex" | "anthropic" => openai::login(&provider, &f).await,
                "github-copilot" | "kimi-coding" | "meta" => device::login(&provider, &f).await,
                "openrouter" | "radius" | "xai" => other::login(&provider, &f).await,
                _ => Err(unsupported(&provider)),
            }
        });
        Self {
            steps,
            answer: None,
            callback: None,
            from_callback,
            provider: id,
            task: Some(task),
        }
    }

    /// Deliver a loopback GET without treating an untrusted callback as pasted user input.
    pub async fn receive_callback(&mut self, method: &str, url: &str) -> Result<LoginStep> {
        self.submit_callback(method, url)?;
        self.advance(None).await
    }

    /// Validate and deliver a callback before waiting for the provider's next step.
    pub fn submit_callback(&mut self, method: &str, url: &str) -> Result<()> {
        let (uri, state) = self
            .callback
            .as_ref()
            .ok_or_else(|| Error::msg("Not waiting for an OAuth callback"))?;
        let parse = |s: &str| Url::parse(s).map_err(|_| Error::msg("Invalid OAuth callback URL"));
        let expected = parse(uri)?;
        let actual = parse(url)?;
        if method != "GET"
            || actual.origin() != expected.origin()
            || actual.path() != expected.path()
            || !actual.username().is_empty()
            || actual.password().is_some()
        {
            return Err(Error::msg("Callback route not found."));
        }
        if !state.is_empty()
            && actual
                .query_pairs()
                .find(|(k, _)| k == "state")
                .is_none_or(|(_, v)| v != state.as_str())
        {
            return Err(Error::msg("State mismatch."));
        }
        let query = |name: &str| {
            actual
                .query_pairs()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.into_owned())
        };
        if let Some(error) = query("error").filter(|s| !s.is_empty()) {
            let description = if self.provider == "openai" {
                error
            } else {
                query("error_description").unwrap_or(error)
            };
            let name = match self.provider.as_str() {
                "openai" => "ChatGPT",
                "openai-codex" => "OpenAI",
                "anthropic" => "Anthropic",
                "openrouter" => "OpenRouter",
                "radius" => "Radius",
                s => s,
            };
            return self.send_callback(Err(Error::msg(format!(
                "{name} authorization failed: {description}"
            ))));
        }
        if query("code").is_none_or(|s| s.is_empty()) {
            return Err(Error::msg("Missing authorization code."));
        }
        if self.provider == "openai" && query("client_id").is_none_or(|s| s.trim().is_empty()) {
            return Err(Error::msg(
                "OpenAI OAuth registration callback did not contain an issued client ID",
            ));
        }
        self.send_callback(Ok(url.into()))
    }

    fn send_callback(&mut self, answer: Result<String>) -> Result<()> {
        let sender = self
            .answer
            .take()
            .ok_or_else(|| Error::msg("Not waiting for an OAuth callback"))?;
        self.callback = None;
        self.from_callback.store(answer.is_ok(), Ordering::Relaxed);
        sender
            .send(answer)
            .map_err(|_| Error::msg("OAuth callback expired"))
    }

    pub async fn wait_for_answer_expiry(&mut self) {
        if let Some(answer) = &mut self.answer {
            answer.closed().await;
        }
    }

    pub async fn advance(&mut self, answer: Option<Result<String>>) -> Result<LoginStep> {
        let expired = self.answer.as_ref().is_some_and(Answer::is_closed);
        if !expired && self.answer.is_some() != answer.is_some() {
            return Err(Error::msg(if self.answer.is_some() {
                "Login step requires an answer"
            } else {
                "Login step does not accept an answer"
            }));
        }
        self.callback = None;
        if let (Some(tx), Some(answer)) = (self.answer.take(), answer) {
            let _ = tx.send(answer);
        }
        if let Some((step, tx)) = self.steps.recv().await {
            if let LoginStep::WaitForCallback { uri, state, .. } = &step {
                self.callback = Some((uri.clone(), state.clone()));
            }
            self.from_callback.store(false, Ordering::Relaxed);
            self.answer = tx;
            return Ok(step);
        }
        let task = self
            .task
            .take()
            .ok_or_else(|| Error::msg("Login has already finished"))?;
        Ok(LoginStep::Complete(
            task.await.map_err(|_| Error::msg("Login interrupted"))??,
        ))
    }
}
impl Drop for LoginSession {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

pub async fn refresh(
    provider: &str,
    credential: &Value,
    options: &Value,
    runtime: &dyn OAuthRuntime,
) -> Result<Value> {
    let f = Flow {
        runtime,
        sender: None,
        from_callback: &AtomicBool::new(false),
        options,
    };
    match provider {
        "openai" | "openai-codex" | "anthropic" => openai::refresh(provider, &f, credential).await,
        "github-copilot" | "kimi-coding" | "meta" => {
            device::refresh(provider, &f, credential).await
        }
        "openrouter" | "radius" | "xai" => other::refresh(provider, &f, credential).await,
        _ => Err(unsupported(provider)),
    }
}
fn unsupported(provider: &str) -> Error {
    Error::msg(format!("Unknown OAuth provider: {provider}"))
}

pub(crate) struct Flow<'a> {
    runtime: &'a dyn OAuthRuntime,
    from_callback: &'a AtomicBool,
    sender: Option<&'a mpsc::Sender<Step>>,
    pub options: &'a Value,
}
impl Flow<'_> {
    pub(crate) fn answered_by_callback(&self) -> bool {
        self.from_callback.load(Ordering::Relaxed)
    }
    pub(crate) async fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> Result<Response> {
        self.runtime
            .request(Request {
                method: method.to_string(),
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_ascii_lowercase(), (*v).to_string()))
                    .collect(),
                body,
            })
            .await
    }
    pub(crate) fn now(&self) -> i64 {
        self.runtime.now()
    }
    pub(crate) async fn sleep(&self, ms: u64) {
        self.runtime.sleep(ms).await
    }
    pub(crate) fn random(&self, len: usize) -> Result<Vec<u8>> {
        self.runtime.random(len)
    }
    pub(crate) fn pkce(&self) -> Result<(String, String)> {
        let verifier = URL_SAFE_NO_PAD.encode(self.random(32)?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Ok((verifier, challenge))
    }
    async fn emit(&self, step: Step) -> Result<()> {
        self.sender
            .ok_or_else(|| Error::msg("Refresh cannot prompt"))?
            .send(step)
            .await
            .map_err(|_| Error::msg("Login cancelled"))
    }
    pub(crate) async fn notify(&self, event: Value) -> Result<()> {
        self.emit((LoginStep::Notify(event), None)).await
    }
    async fn ask(&self, step: LoginStep) -> Result<String> {
        let (tx, rx) = oneshot::channel();
        self.emit((step, Some(tx))).await?;
        rx.await.map_err(|_| Error::msg("Login cancelled"))?
    }
    pub(crate) async fn prompt(&self, prompt: Value) -> Result<String> {
        self.ask(LoginStep::Prompt(prompt)).await
    }
    pub(crate) async fn prepare_callback(&self, uri: &str) -> Result<String> {
        let actual = self
            .ask(LoginStep::PrepareCallback { uri: uri.into() })
            .await?;
        let parse =
            |uri: &str| Url::parse(uri).map_err(|_| Error::msg("Invalid OAuth callback URL"));
        let requested = parse(uri)?;
        let bound = parse(&actual)?;
        if requested.scheme() != "http"
            || !matches!(
                requested.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]")
            )
            || requested.scheme() != bound.scheme()
            || requested.host() != bound.host()
            || requested.path() != bound.path()
            || !bound.username().is_empty()
            || bound.password().is_some()
            || bound.query().is_some()
            || bound.fragment().is_some()
            || bound.port() == Some(0)
            || requested.port() != Some(0) && requested.port() != bound.port()
        {
            return Err(Error::msg("Unexpected OAuth callback URL"));
        }
        Ok(actual)
    }
    pub(crate) async fn callback(&self, uri: &str, state: &str, prompt: Value) -> Result<String> {
        self.ask(LoginStep::WaitForCallback {
            uri: uri.into(),
            state: state.into(),
            prompt,
        })
        .await
    }
}
