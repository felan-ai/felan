use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    lifecycle::Mode,
    provider::{
        CreateContext, Declaration, Instance, ProviderFactory, ProviderHooks, ProviderScope,
        Service,
    },
};
use felan_ext_mcp::{
    MCP_OAUTH_CALLBACK_SERVICE, McpOAuthCallbackService, OAuthCallbackError,
    OAuthCallbackReservation, OAuthCallbackResult,
};
use felan_extension::services::ProvidedService;
use felan_runtime::{AgentRuntime, ExecOptions, RuntimeKind};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, lookup_host},
    sync::{Mutex as AsyncMutex, RwLock, watch},
    task::JoinSet,
    time::timeout,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use url::Url;

pub(crate) const SPEC: &str = "@felan-ai/felan/providers/mcp-callback";
pub(crate) const IDENTITY: &str = "felan-daemon-bin/mcp-callback/v1";
const UNAVAILABLE: &str = "MCP callback service is unavailable.";
const ABORTED: &str = "OAuth callback aborted";
const DEFAULT_TIMEOUT_MS: u64 = 300_000;
type Completion = std::result::Result<(String, Option<String>), OAuthCallbackError>;
type CallbackResult<T> = std::result::Result<T, String>;

pub(crate) struct Factory {
    registry: Arc<ListenerRegistry>,
    fixture: bool,
}

impl Factory {
    pub(crate) fn new(fixture: bool) -> Self {
        Self {
            registry: Arc::default(),
            fixture,
        }
    }
}

#[async_trait]
impl ProviderFactory for Factory {
    fn declaration(&self) -> Declaration {
        Declaration {
            scope: ProviderScope::Session,
            provides: vec![MCP_OAUTH_CALLBACK_SERVICE.key().to_string()],
            requires: vec![],
            optional: vec![],
            options: None,
        }
    }

    async fn create(&self, context: CreateContext) -> Result<Instance> {
        let session = context
            .session
            .ok_or_else(|| Error::new("unavailable", UNAVAILABLE))?;
        let service = Arc::new(Callback {
            registry: self.registry.clone(),
            fixture: self.fixture,
            runtime: session.runtime.clone(),
            lifetime: context.signal.child_token(),
            active: RwLock::new(false),
            workers: TaskTracker::new(),
        });
        let implementation = ProvidedService::new(&MCP_OAUTH_CALLBACK_SERVICE, service.clone());
        Ok(Instance {
            implementations: [(
                implementation.key.to_string(),
                Service::Extension(implementation),
            )]
            .into(),
            hooks: Box::new(Hooks(service)),
            inline_extensions: vec![],
        })
    }
}

struct Hooks(Arc<Callback>);

#[async_trait]
impl ProviderHooks for Hooks {
    async fn activate(&self) -> Result<()> {
        if self.0.lifetime.is_cancelled() {
            return Err(Error::new("unavailable", UNAVAILABLE));
        }
        *self.0.active.write().await = true;
        Ok(())
    }

    async fn settle(&self, _mode: Mode) -> Result<()> {
        self.dispose().await
    }

    async fn dispose(&self) -> Result<()> {
        self.0.lifetime.cancel();
        *self.0.active.write().await = false;
        self.0.workers.close();
        self.0.workers.wait().await;
        Ok(())
    }
}

struct Callback {
    fixture: bool,
    registry: Arc<ListenerRegistry>,
    runtime: Arc<dyn AgentRuntime>,
    lifetime: CancellationToken,
    active: RwLock<bool>,
    workers: TaskTracker,
}

#[async_trait]
impl McpOAuthCallbackService for Callback {
    async fn reserve(
        &self,
        redirect_uri: &str,
        state: &str,
        signal: &CancellationToken,
        timeout_ms: Option<u64>,
    ) -> CallbackResult<Arc<dyn OAuthCallbackReservation>> {
        let active = self.active.read().await;
        if !*active {
            return Err(UNAVAILABLE.into());
        }
        if self.lifetime.is_cancelled() || signal.is_cancelled() {
            return Err(ABORTED.into());
        }
        let timeout_ms = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        if timeout_ms == 0 {
            return Err("OAuth callback timeout must be positive".into());
        }
        let pending = self.registry.reserve(redirect_uri, state);
        let reservation = tokio::select! {
            biased;
            _ = self.lifetime.cancelled() => return Err(ABORTED.into()),
            _ = signal.cancelled() => return Err(ABORTED.into()),
            result = pending => result?,
        };
        let monitor = reservation.clone();
        let lifetime = self.lifetime.clone();
        let signal = signal.clone();
        self.workers.spawn(async move {
            let error = tokio::select! {
                _ = monitor.wait() => return,
                _ = lifetime.cancelled() => ABORTED,
                _ = signal.cancelled() => ABORTED,
                _ = tokio::time::sleep(Duration::from_millis(timeout_ms)) => "OAuth callback timed out",
            };
            monitor.fail(error);
        });
        Ok(reservation)
    }

    async fn open_authorization_url(
        &self,
        value: &str,
        signal: &CancellationToken,
    ) -> CallbackResult<()> {
        let active = self.active.read().await;
        if !*active {
            return Err(UNAVAILABLE.into());
        }
        if self.runtime.kind() != RuntimeKind::Host {
            return Err("Opening a browser requires a host runtime.".into());
        }
        let url = Url::parse(value).map_err(|_| "Invalid browser URL.")?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || value.bytes().any(|b| b <= b' ' || b == 127)
        {
            return Err("Invalid browser URL.".into());
        }
        if self.fixture {
            return Err("The local application could not be opened.".into());
        }
        let (command, args) = match std::env::consts::OS {
            "macos" => ("/usr/bin/open", vec!["--".into(), url.into()]),
            "linux" => ("xdg-open", vec![url.into()]),
            _ => return Err("Opening local applications is unsupported on this platform.".into()),
        };
        let cancel = self.lifetime.child_token();
        let _stop = cancel.clone().drop_guard();
        let options = ExecOptions {
            timeout: Some(5_000),
            max_output_bytes: Some(4096),
            signal: Some(cancel.clone()),
            ..Default::default()
        };
        let exec = self.runtime.exec(command, &args, &options);
        tokio::pin!(exec);
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = exec.await;
                return Err(ABORTED.into());
            }
            _ = signal.cancelled() => {
                cancel.cancel();
                let _ = exec.await;
                return Err(ABORTED.into());
            }
            result = &mut exec => result.map_err(|e| e.to_string())?,
        };
        if result.code != 0 || result.killed || result.truncated == Some(true) {
            return Err("The local application could not be opened.".into());
        }
        Ok(())
    }
}

#[derive(Default)]
struct ListenerRegistry {
    endpoints: AsyncMutex<HashMap<(String, u16), Arc<Endpoint>>>,
    #[cfg(test)]
    listener: Mutex<Option<BoundListener>>,
}

#[cfg(not(test))]
type BoundListener = TcpListener;
#[cfg(test)]
type BoundListener = Arc<TcpListener>;

struct Endpoint {
    base: Url,
    pending: Mutex<HashMap<String, Pending>>,
    idle: CancellationToken,
    closed: CancellationToken,
}

struct Pending {
    path: String,
    completion: watch::Sender<Option<Completion>>,
}

struct Reservation {
    uri: String,
    state: String,
    endpoint: Arc<Endpoint>,
    completion: watch::Receiver<Option<Completion>>,
}

#[async_trait]
impl OAuthCallbackReservation for Reservation {
    fn redirect_uri(&self) -> &str {
        &self.uri
    }

    async fn wait(&self) -> std::result::Result<OAuthCallbackResult, OAuthCallbackError> {
        let mut result = self.completion.clone();
        let value = result
            .wait_for(Option::is_some)
            .await
            .map_err(|_| "OAuth callback listener failed")?;
        match &*value {
            Some(Ok((code, issuer))) => Ok(OAuthCallbackResult {
                code: code.clone(),
                issuer: issuer.clone(),
            }),
            Some(Err(error)) => Err(error.clone()),
            None => Err("OAuth callback listener failed".into()),
        }
    }

    fn release(&self) {
        self.fail("OAuth callback cancelled");
    }
}

impl Reservation {
    fn fail(&self, error: &str) {
        let mut pending = self
            .endpoint
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = pending.get(&self.state)
            && entry.completion.subscribe().same_channel(&self.completion)
        {
            self.endpoint
                .complete(&mut pending, &self.state, Err(error.into()));
        }
    }
}

impl ListenerRegistry {
    async fn reserve(&self, uri: &str, state: &str) -> CallbackResult<Arc<Reservation>> {
        if !(32..=256).contains(&state.len())
            || !state
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("OAuth state is invalid".into());
        }
        let url = Url::parse(uri).map_err(|_| "OAuth redirectUri must be an absolute URL")?;
        let host = match url.host_str() {
            Some("[::1]") => "::1",
            Some(host @ ("127.0.0.1" | "localhost")) => host,
            _ => {
                return Err(
                    "OAuth redirectUri must use HTTP on localhost or a loopback address".into(),
                );
            }
        };
        if url.scheme() != "http" {
            return Err(
                "OAuth redirectUri must use HTTP on localhost or a loopback address".into(),
            );
        }
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                "OAuth redirectUri must not contain credentials, a query, or a fragment".into(),
            );
        }
        let port = url
            .port()
            .ok_or("OAuth redirectUri must include an explicit port")?;
        if port == 0 {
            return Err("OAuth redirectUri must include a valid port".into());
        }
        let key = (host.to_owned(), port);
        let mut endpoints = self.endpoints.lock().await;
        endpoints.retain(|_, endpoint| !endpoint.closed.is_cancelled());
        if let Some(endpoint) = endpoints.get(&key) {
            if let Some(reservation) = endpoint.reserve(&url, state)? {
                return Ok(reservation);
            }
            endpoint.closed.cancelled().await;
            endpoints.remove(&key);
        }
        let unavailable = || format!("Could not start OAuth callback listener on {host}:{port}");
        let address = match host.parse() {
            Ok(ip) => SocketAddr::new(ip, port),
            Err(_) => lookup_host((host, port))
                .await
                .map_err(|_| unavailable())?
                .find(|address| address.ip().is_loopback())
                .ok_or_else(unavailable)?,
        };
        let listener = self.bind(address).await.map_err(|_| unavailable())?;
        let endpoint = Arc::new(Endpoint {
            base: url.clone(),
            pending: Mutex::default(),
            idle: CancellationToken::new(),
            closed: CancellationToken::new(),
        });
        let reservation = endpoint
            .reserve(&url, state)?
            .ok_or("OAuth callback listener is closing")?;
        endpoints.insert(key, endpoint.clone());
        tokio::spawn(endpoint.serve(listener));
        Ok(reservation)
    }

    async fn bind(&self, address: SocketAddr) -> std::io::Result<BoundListener> {
        #[cfg(test)]
        if let Some(listener) = self.listener.lock().unwrap().take() {
            assert_eq!(listener.local_addr()?, address);
            return Ok(listener);
        }
        let listener = TcpListener::bind(address).await?;
        #[cfg(test)]
        let listener = Arc::new(listener);
        Ok(listener)
    }
}

impl Endpoint {
    fn reserve(
        self: &Arc<Self>,
        url: &Url,
        state: &str,
    ) -> CallbackResult<Option<Arc<Reservation>>> {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if self.idle.is_cancelled() {
            return Ok(None);
        }
        if pending.contains_key(state) {
            return Err("OAuth callback state is already reserved".into());
        }
        let (send, receive) = watch::channel(None);
        pending.insert(
            state.into(),
            Pending {
                path: url.path().into(),
                completion: send,
            },
        );
        Ok(Some(Arc::new(Reservation {
            uri: url.as_str().into(),
            state: state.into(),
            endpoint: self.clone(),
            completion: receive,
        })))
    }

    fn complete(&self, pending: &mut HashMap<String, Pending>, state: &str, result: Completion) {
        if let Some(entry) = pending.remove(state) {
            entry.completion.send_replace(Some(result));
        }
        if pending.is_empty() {
            self.idle.cancel();
        }
    }

    async fn serve(self: Arc<Self>, listener: BoundListener) {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = self.idle.cancelled() => break,
                _ = connections.join_next(), if !connections.is_empty() => {},
                request = listener.accept(), if connections.len() < 32 => match request {
                    Ok((socket, _)) => {
                        let endpoint = self.clone();
                        connections.spawn(timeout(Duration::from_secs(5), async move { endpoint.serve_request(socket).await }));
                    }
                    Err(_) => {
                        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                        for entry in pending.drain().map(|(_, entry)| entry) {
                            entry.completion.send_replace(Some(Err("OAuth callback listener failed".into())));
                        }
                        self.idle.cancel();
                        break;
                    }
                },
            }
        }
        drop(listener);
        self.closed.cancel();
        while connections.join_next().await.is_some() {}
    }

    async fn serve_request(&self, mut socket: TcpStream) -> std::io::Result<()> {
        let mut head = Vec::new();
        let mut bounded = BufReader::new((&mut socket).take(16 * 1024));
        loop {
            let before = head.len();
            if bounded.read_until(b'\n', &mut head).await? == 0 {
                break;
            }
            if &head[before..] == b"\r\n" {
                break;
            }
        }
        let (status, body) = if head.ends_with(b"\r\n\r\n") {
            std::str::from_utf8(head.split(|&b| b == b'\n').next().unwrap_or_default())
                .ok()
                .map_or_else(invalid_request, |line| self.handle(line))
        } else {
            invalid_request()
        };
        let response = format!(
            "HTTP/1.1 {status}\r\ncache-control: no-store\r\ncontent-security-policy: default-src 'none'; frame-ancestors 'none'; base-uri 'none'\r\ncontent-type: text/plain; charset=utf-8\r\nreferrer-policy: no-referrer\r\nx-content-type-options: nosniff\r\nx-frame-options: DENY\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await
    }

    fn handle(&self, line: &str) -> (&'static str, String) {
        let mut parts = line.trim_end_matches('\r').split(' ');
        let (Some(method), Some(target), Some("HTTP/1.0" | "HTTP/1.1"), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return invalid_request();
        };
        if method != "GET" {
            return (
                "405 Method Not Allowed",
                "OAuth callback requires GET.".into(),
            );
        }
        let Ok(url) = self.base.join(target) else {
            return invalid_request();
        };
        let param = |name| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = param("state").filter(|state| {
            pending
                .get(state)
                .is_some_and(|entry| entry.path == url.path())
        }) else {
            return (
                "400 Bad Request",
                "Invalid or expired OAuth callback.".into(),
            );
        };
        if let Some(error) = param("error").filter(|s| !s.is_empty()) {
            let code = safe_error_code(&error);
            let description =
                param("error_description").and_then(|value| bounded_description(&value));
            self.complete(
                &mut pending,
                &state,
                Err(OAuthCallbackError {
                    code: Some(code.into()),
                    message: description.unwrap_or_else(|| code.into()),
                }),
            );
            return (
                "400 Bad Request",
                format!("OAuth authorization failed ({code}). You can close this window."),
            );
        }
        if let Some(code) = param("code").filter(|s| !s.is_empty()) {
            self.complete(&mut pending, &state, Ok((code, param("iss"))));
            (
                "200 OK",
                "OAuth authentication completed. You can close this window.".into(),
            )
        } else {
            self.complete(
                &mut pending,
                &state,
                Err("OAuth callback did not include an authorization code".into()),
            );
            (
                "400 Bad Request",
                "OAuth callback did not include a code. You can close this window.".into(),
            )
        }
    }
}

fn invalid_request() -> (&'static str, String) {
    ("400 Bad Request", "Invalid OAuth callback.".into())
}

fn safe_error_code(value: &str) -> &str {
    if value.len() <= 128
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
    {
        value
    } else {
        "invalid_request"
    }
}

fn bounded_description(value: &str) -> Option<String> {
    let clean = value.replace(|c: char| c.is_control() || c == '\u{feff}', " ");
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return None;
    }
    if clean.encode_utf16().count() <= 1000 {
        return Some(clean);
    }
    let mut remaining: usize = 999;
    let mut bounded: String = clean
        .chars()
        .take_while(|c| {
            remaining
                .checked_sub(c.len_utf16())
                .map(|next| remaining = next)
                .is_some()
        })
        .collect();
    bounded.push('…');
    Some(bounded)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "fixture-state-aaaaaaaaaaaaaaaaaaaa";
    const SECOND: &str = "fixture-state-bbbbbbbbbbbbbbbbbbbb";

    async fn registry() -> (
        Arc<ListenerRegistry>,
        SocketAddr,
        std::sync::Weak<TcpListener>,
    ) {
        let listener = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
        let address = listener.local_addr().unwrap();
        let socket = Arc::downgrade(&listener);
        (
            Arc::new(ListenerRegistry {
                listener: Mutex::new(Some(listener)),
                ..Default::default()
            }),
            address,
            socket,
        )
    }

    async fn request(addr: SocketAddr, method: &str, path: &str) -> String {
        let mut socket = TcpStream::connect(addr).await.unwrap();
        socket
            .write_all(format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut result = String::new();
        socket.read_to_string(&mut result).await.unwrap();
        result
    }

    #[tokio::test]
    async fn matches_path_and_state_before_settling_a_shared_listener() {
        let (registry, addr, socket) = registry().await;
        let uri = format!("http://{addr}/callback");
        let first = registry.reserve(&uri, FIRST).await.unwrap();
        let second = registry
            .reserve(&format!("http://{addr}/other"), SECOND)
            .await
            .unwrap();
        assert_eq!(
            registry.reserve(&uri, FIRST).await.err().as_deref(),
            Some("OAuth callback state is already reserved")
        );
        assert!(
            request(addr, "POST", &format!("/callback?state={FIRST}&code=fake"))
                .await
                .starts_with("HTTP/1.1 405")
        );
        assert!(
            request(addr, "GET", &format!("/other?state={FIRST}&code=fake"))
                .await
                .starts_with("HTTP/1.1 400")
        );
        let accepted = request(
            addr,
            "GET",
            &format!("/callback?state={FIRST}&code=valid&iss=fixture"),
        )
        .await;
        assert!(accepted.starts_with("HTTP/1.1 200"));
        assert!(accepted.contains("\r\ncache-control: no-store\r\n"));
        let result = first.wait().await.unwrap();
        assert_eq!(result.code, "valid");
        assert_eq!(result.issuer.as_deref(), Some("fixture"));
        assert!(
            request(addr, "GET", &format!("/callback?state={FIRST}&code=replay"))
                .await
                .starts_with("HTTP/1.1 400")
        );
        let new = registry.reserve(&uri, FIRST).await.unwrap();
        first.release();
        assert!(
            request(addr, "GET", &format!("/callback?state={FIRST}&code=reused"))
                .await
                .starts_with("HTTP/1.1 200")
        );
        assert_eq!(new.wait().await.unwrap().code, "reused");
        second.release();
        second.release();
        assert_eq!(
            second.wait().await.err().map(|e| e.message).as_deref(),
            Some("OAuth callback cancelled")
        );
        timeout(Duration::from_secs(2), second.endpoint.closed.cancelled())
            .await
            .unwrap();
        assert!(socket.upgrade().is_none(), "Listener still bound at {addr}");
    }

    #[tokio::test]
    async fn a_denied_callback_keeps_the_authorization_servers_error_code() {
        let (registry, addr, _) = registry().await;
        let denied = registry
            .reserve(&format!("http://{addr}/callback"), FIRST)
            .await
            .unwrap();
        let reply = request(
            addr,
            "GET",
            &format!("/callback?state={FIRST}&error=access_denied&error_description=No%20thanks"),
        )
        .await;
        assert!(reply.starts_with("HTTP/1.1 400"));
        assert!(
            reply.ends_with(
                "OAuth authorization failed (access_denied). You can close this window."
            )
        );
        assert_eq!(
            denied.wait().await.err(),
            Some(OAuthCallbackError {
                code: Some("access_denied".into()),
                message: "No thanks".into(),
            })
        );
    }

    #[tokio::test]
    async fn request_cancellation_timeout_and_disposal_release_reservations() {
        let (registry, addr, _) = registry().await;
        let root = tempfile::tempdir().unwrap();
        let service = Arc::new(Callback {
            registry,
            runtime: Arc::new(
                felan_runtime::HostAgentRuntime::new(
                    root.path(),
                    felan_runtime::HostAgentRuntimeOptions::new(
                        root.path().to_owned(),
                        root.path().to_owned(),
                    ),
                )
                .unwrap(),
            ),
            fixture: true,
            lifetime: CancellationToken::new(),
            active: RwLock::new(false),
            workers: TaskTracker::new(),
        });
        let hooks = Hooks(service.clone());
        let uri = format!("http://{addr}/callback");
        let signal = CancellationToken::new();
        assert_eq!(
            service
                .reserve(&uri, FIRST, &signal, None)
                .await
                .err()
                .as_deref(),
            Some(UNAVAILABLE)
        );
        hooks.activate().await.unwrap();
        let disposed = service
            .reserve(&uri, SECOND, &CancellationToken::new(), None)
            .await
            .unwrap();
        let expired = service
            .reserve(&uri, FIRST, &signal, Some(1))
            .await
            .unwrap();
        assert_eq!(
            timeout(Duration::from_secs(2), expired.wait())
                .await
                .unwrap()
                .err()
                .map(|e| e.message)
                .as_deref(),
            Some("OAuth callback timed out")
        );
        let aborted = service.reserve(&uri, FIRST, &signal, None).await.unwrap();
        signal.cancel();
        assert_eq!(
            timeout(Duration::from_secs(2), aborted.wait())
                .await
                .unwrap()
                .err()
                .map(|e| e.message)
                .as_deref(),
            Some(ABORTED)
        );
        hooks.dispose().await.unwrap();
        assert_eq!(
            disposed.wait().await.err().map(|e| e.message).as_deref(),
            Some(ABORTED)
        );
    }
}
