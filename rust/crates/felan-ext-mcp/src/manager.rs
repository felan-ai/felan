use crate::{
    config::{HttpTransport, ServerConfig},
    http::{self, MAX_FRAME, ReadError},
    oauth::OAuthSession,
};
use felan_agent::CancellationToken;
use indexmap::IndexMap;
use reqwest::{Client, Method, Response, header};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use url::Url;

const CLIENT: &str = "felan-mcp";
const PROTOCOLS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];
type Result<T> = std::result::Result<T, McpError>;

#[derive(Debug)]
pub(crate) struct McpError {
    message: String,
    category: &'static str,
    code: Option<&'static str>,
    status: Option<u16>,
}
impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl From<String> for McpError {
    fn from(message: String) -> Self {
        Self::new("unknown", message)
    }
}
impl McpError {
    fn new(category: &'static str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            category,
            code: None,
            status: None,
        }
    }
    pub(crate) fn cancelled() -> Self {
        Self::new("cancelled", "MCP operation aborted")
    }
    fn timeout() -> Self {
        Self::new("timeout", "MCP request timed out")
    }
    fn http(status: u16, text: &str) -> Self {
        Self {
            message: format!("Error POSTing to endpoint: {text}"),
            category: "http",
            code: Some("CLIENT_HTTP_NOT_IMPLEMENTED"),
            status: Some(status),
        }
    }
    fn network(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            Self::timeout()
        } else {
            Self::new("network", e.without_url().to_string())
        }
    }
    pub(crate) fn category(&self) -> &str {
        self.category
    }
    pub(crate) fn boundary(&self) -> crate::boundary::McpError<'_> {
        use crate::boundary::{McpError as BoundaryError, McpErrorKind};
        let kind = match self.category {
            "http" => McpErrorKind::Http,
            "oauth" => McpErrorKind::OAuth,
            "timeout" => McpErrorKind::Timeout,
            "cancelled" => McpErrorKind::Cancelled,
            _ => McpErrorKind::Generic,
        };
        BoundaryError {
            kind,
            message: &self.message,
            code: self.code,
            status: self.status,
            ..Default::default()
        }
    }
    pub(crate) fn is_unauthorized(&self) -> bool {
        self.status == Some(401)
    }
}

pub(crate) struct Status {
    pub(crate) server: String,
    pub(crate) status: &'static str,
    pub(crate) tool_count: usize,
}

#[derive(Default)]
struct Slot {
    data: Mutex<SlotData>,
    connect: tokio::sync::Mutex<()>,
}
struct SlotData {
    status: &'static str,
    connection: Option<Arc<Connection>>,
    generation: u64,
    signal: Option<CancellationToken>,
}
impl Default for SlotData {
    fn default() -> Self {
        Self {
            status: "disconnected",
            connection: None,
            generation: 0,
            signal: None,
        }
    }
}
impl Slot {
    fn disconnect(&self) -> u64 {
        let mut data = self.data.lock().unwrap();
        data.generation += 1;
        if let Some(signal) = data.signal.take() {
            signal.cancel();
        }
        data.connection.take();
        data.status = "disconnected";
        data.generation
    }
}
struct Attempt<'a> {
    slot: &'a Slot,
    generation: u64,
    status: &'static str,
}
impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        let mut data = self.slot.data.lock().unwrap();
        if data.generation == self.generation {
            data.status = self.status;
            if self.status != "connected"
                && let Some(signal) = data.signal.take()
            {
                signal.cancel();
            }
        }
    }
}

pub(crate) struct Manager {
    servers: Arc<IndexMap<String, ServerConfig>>,
    states: IndexMap<String, Slot>,
    session: CancellationToken,
    oauth: Arc<OAuthSession>,
}

impl Manager {
    pub(crate) fn new(
        servers: Arc<IndexMap<String, ServerConfig>>,
        oauth: Arc<OAuthSession>,
        session: CancellationToken,
    ) -> Self {
        let states = servers
            .keys()
            .map(|name| (name.clone(), Slot::default()))
            .collect();
        Self {
            servers,
            states,
            session,
            oauth,
        }
    }

    pub(crate) fn statuses(&self) -> Vec<Status> {
        self.states
            .iter()
            .map(|(name, slot)| {
                let data = slot.data.lock().unwrap();
                Status {
                    server: name.clone(),
                    status: data.status,
                    tool_count: data.connection.as_ref().map_or(0, |c| c.tools.len()),
                }
            })
            .collect()
    }

    pub(crate) fn server(&self, name: &str) -> Result<&ServerConfig> {
        self.servers
            .get(name)
            .ok_or_else(|| format!("Unknown MCP server: {name}").into())
    }

    pub(crate) async fn list_tools(
        &self,
        name: &str,
        caller: Option<&CancellationToken>,
    ) -> Result<Arc<[Value]>> {
        Ok(self.connection(name, caller).await?.tools.clone())
    }

    pub(crate) async fn call_tool(
        &self,
        name: &str,
        tool: &str,
        args: Value,
        caller: Option<&CancellationToken>,
    ) -> Result<Value> {
        let server = self.server(name)?;
        let connection = self.connection(name, caller).await?;
        if !connection.tools.iter().any(|t| t["name"] == tool) {
            return Err(format!(
                "Unknown tool {} on MCP server {name}",
                felan_json::to_string(&json!(tool))
            )
            .into());
        }
        let wire = Wire {
            name,
            server,
            client: self.http().await?,
            oauth: &self.oauth,
            signal: &connection.signal,
        };
        let result = interrupt(
            &connection.signal,
            caller,
            connection.rpc(
                &wire,
                "tools/call",
                Some(json!({"name":tool,"arguments":args})),
            ),
        )
        .await;
        let result = result.and_then(|v| {
            if !v["content"].is_array() {
                return Err("MCP tool result is invalid".to_owned().into());
            }
            Ok(v)
        });
        if let Err(error) = &result {
            let slot = &self.states[name];
            let mut data = slot.data.lock().unwrap();
            if data
                .connection
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &connection))
            {
                if let Some(signal) = data.signal.take() {
                    signal.cancel();
                }
                data.connection.take();
                data.generation += 1;
                data.status = if error.is_unauthorized() {
                    "needs-auth"
                } else {
                    "disconnected"
                };
            }
        }
        result
    }

    async fn http(&self) -> Result<&Client> {
        self.oauth.http().await.map_err(McpError::network)
    }

    async fn connection(
        &self,
        name: &str,
        caller: Option<&CancellationToken>,
    ) -> Result<Arc<Connection>> {
        let server = self.server(name)?;
        let slot = &self.states[name];
        let _connect = interrupt(&self.session, caller, async {
            Ok(slot.connect.lock().await)
        })
        .await?;
        let generation;
        let signal = self.session.child_token();
        {
            let mut data = slot.data.lock().unwrap();
            if let Some(connection) = &data.connection {
                return Ok(connection.clone());
            }
            generation = data.generation;
            data.signal = Some(signal.clone());
            data.status = "connecting";
        }
        let mut attempt = Attempt {
            slot,
            generation,
            status: "disconnected",
        };
        let wire = Wire {
            name,
            server,
            client: self.http().await?,
            oauth: &self.oauth,
            signal: &signal,
        };
        match interrupt(&signal, caller, Connection::start(&wire)).await {
            Ok(connection) => {
                let mut data = slot.data.lock().unwrap();
                if signal.is_cancelled() || data.generation != generation {
                    return Err(McpError::cancelled());
                }
                let connection = Arc::new(connection);
                data.connection = Some(connection.clone());
                attempt.status = "connected";
                Ok(connection)
            }
            Err(e) => {
                if e.is_unauthorized() {
                    attempt.status = "needs-auth";
                } else if e.category() != "cancelled" {
                    attempt.status = "failed";
                }
                Err(e)
            }
        }
    }

    pub(crate) async fn close_server(&self, name: &str) -> Result<()> {
        let Some(slot) = self.states.get(name) else {
            return Ok(());
        };
        let generation = slot.disconnect();
        let _connect = slot.connect.lock().await;
        let mut data = slot.data.lock().unwrap();
        if data.generation == generation && data.status == "connecting" {
            if let Some(signal) = data.signal.take() {
                signal.cancel();
            }
            data.status = "disconnected";
        }
        Ok(())
    }

    pub(crate) async fn close(&self) -> Result<()> {
        self.session.cancel();
        for slot in self.states.values() {
            slot.disconnect();
        }
        for slot in self.states.values() {
            drop(slot.connect.lock().await);
        }
        Ok(())
    }
}

async fn interrupt<T>(
    session: &CancellationToken,
    caller: Option<&CancellationToken>,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = session.cancelled() => Err(McpError::cancelled()),
        _ = async { if let Some(caller) = caller { caller.cancelled().await; } else { std::future::pending::<()>().await; } } => Err(McpError::cancelled()),
        result = work => result,
    }
}

struct Wire<'a> {
    name: &'a str,
    server: &'a ServerConfig,
    client: &'a Client,
    oauth: &'a OAuthSession,
    signal: &'a CancellationToken,
}
impl Wire<'_> {
    fn timeout(&self) -> Duration {
        Duration::from_millis(self.server.request_timeout_ms.unwrap_or(60_000))
    }

    async fn request(
        &self,
        method: Method,
        url: &Url,
        headers: &header::HeaderMap,
        body: Option<&str>,
    ) -> Result<Response> {
        let token = self
            .oauth
            .access_token(self.name, self.server, self.signal)
            .await?;
        let send = |token: Option<&str>| {
            let mut builder = self
                .client
                .request(method.clone(), url.clone())
                .headers(headers.clone());
            if let Some(token) = token {
                builder = builder.bearer_auth(token);
            }
            if let Some(body) = body {
                builder = builder.body(body.to_owned());
            }
            builder.send()
        };
        let response = send(token.as_deref()).await.map_err(McpError::network)?;
        if response.status().as_u16() != 401 {
            return Ok(response);
        }
        let challenge = response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let Some(next) = self
            .oauth
            .refresh_after_challenge(
                self.name,
                self.server,
                token.as_deref(),
                challenge.as_deref(),
                self.signal,
            )
            .await?
        else {
            return Ok(response);
        };
        send(Some(&next)).await.map_err(McpError::network)
    }
}

struct Connection {
    protocol: String,
    session_id: Option<header::HeaderValue>,
    endpoint: Url,
    legacy: Option<tokio::sync::Mutex<Sse>>,
    sequence: AtomicU64,
    signal: CancellationToken,
    tools: Arc<[Value]>,
}
impl Connection {
    async fn start(wire: &Wire<'_>) -> Result<Self> {
        let url = Url::parse(&wire.server.url).map_err(|_| "Invalid MCP server URL".to_owned())?;
        let mut connection = if wire.server.transport == HttpTransport::Sse {
            Self::initialize(wire, url, true).await?
        } else {
            match Self::initialize(wire, url.clone(), false).await {
                Err(error)
                    if wire.server.transport == HttpTransport::Auto
                        && matches!(error.status, Some(404 | 405 | 406 | 415)) =>
                {
                    Self::initialize(wire, url, true).await?
                }
                result => result?,
            }
        };
        connection.tools = connection.fetch_tools(wire).await?;
        Ok(connection)
    }

    async fn initialize(wire: &Wire<'_>, url: Url, legacy: bool) -> Result<Self> {
        tokio::time::timeout(wire.timeout(), async {
            let (endpoint, stream) = if legacy {
                let mut headers = header::HeaderMap::new();
                headers.insert(header::ACCEPT, header::HeaderValue::from_static("text/event-stream"));
                let response = wire.request(Method::GET, &url, &headers, None).await?;
                let mut stream = Sse::new(ok_response(response).await?);
                let endpoint = loop {
                    let Some((kind, data)) = stream.next().await? else { return Err("MCP SSE endpoint event is missing".to_owned().into()); };
                    if kind == "endpoint" { break url.join(&data).map_err(|_| "Invalid MCP SSE endpoint".to_owned())?; }
                };
                if endpoint.origin() != url.origin() || !endpoint.username().is_empty() || endpoint.password().is_some() {
                    return Err("MCP SSE endpoint has a different origin".to_owned().into());
                }
                (endpoint, Some(tokio::sync::Mutex::new(stream)))
            } else { (url, None) };
            let mut connection = Self {
                protocol: String::new(), session_id: None, endpoint, legacy: stream,
                sequence: AtomicU64::new(0), signal: wire.signal.clone(), tools: Arc::from([]),
            };
            let (info, session_id) = connection.send_rpc(wire, "initialize", Some(json!({
                "protocolVersion": PROTOCOLS[0], "capabilities": {}, "clientInfo": { "name": CLIENT, "version": "0.3.0" }
            })), true).await?;
            let protocol = info["protocolVersion"].as_str().filter(|v| PROTOCOLS.contains(v)).ok_or_else(|| "MCP server negotiated an unsupported protocol version".to_owned())?;
            if !info["capabilities"].is_object() || !info["serverInfo"]["name"].is_string() || !info["serverInfo"]["version"].is_string() {
                return Err("MCP initialization result is invalid".to_owned().into());
            }
            connection.protocol = protocol.into();
            connection.session_id = session_id;
            connection.send_rpc(wire, "notifications/initialized", None, false).await?;
            Ok(connection)
        }).await.map_err(|_| McpError::timeout())?
    }

    async fn fetch_tools(&self, wire: &Wire<'_>) -> Result<Arc<[Value]>> {
        let mut tools = Vec::new();
        let mut cursor = None;
        for _ in 0..100 {
            let mut result = self
                .rpc(
                    wire,
                    "tools/list",
                    cursor.take().map(|cursor| json!({"cursor":cursor})),
                )
                .await?;
            let Value::Array(page) = result["tools"].take() else {
                return Err("MCP tool listing is invalid".to_owned().into());
            };
            if tools.len() + page.len() > 1000 {
                return Err("MCP server exposed more than 1000 tools".to_owned().into());
            }
            if page
                .iter()
                .any(|tool| !tool["name"].is_string() || !tool["inputSchema"].is_object())
            {
                return Err("MCP tool listing is invalid".to_owned().into());
            }
            tools.extend(page);
            cursor = result["nextCursor"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if cursor.is_none() {
                return Ok(tools.into());
            }
        }
        Err("MCP tool listing exceeded the page limit".to_owned().into())
    }

    async fn rpc(&self, wire: &Wire<'_>, method: &str, params: Option<Value>) -> Result<Value> {
        tokio::time::timeout(wire.timeout(), self.send_rpc(wire, method, params, true))
            .await
            .map_err(|_| McpError::timeout())?
            .map(|(value, _)| value)
    }

    async fn send_rpc(
        &self,
        wire: &Wire<'_>,
        method: &str,
        params: Option<Value>,
        reply: bool,
    ) -> Result<(Value, Option<header::HeaderValue>)> {
        let id = reply.then(|| self.sequence.fetch_add(1, Ordering::Relaxed));
        let mut message = json!({"jsonrpc": "2.0"});
        if let Some(id) = id {
            message["id"] = json!(id);
        }
        message["method"] = json!(method);
        if let Some(params) = params {
            message["params"] = params;
        }
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        );
        if self.legacy.is_none() {
            headers.insert(
                header::ACCEPT,
                header::HeaderValue::from_static("application/json, text/event-stream"),
            );
            if let Some(session_id) = &self.session_id {
                headers.insert("mcp-session-id", session_id.clone());
            }
            if !self.protocol.is_empty() {
                headers.insert(
                    "mcp-protocol-version",
                    header::HeaderValue::from_str(&self.protocol)
                        .map_err(|_| "Invalid MCP protocol version".to_owned())?,
                );
            }
        }
        let mut legacy = if let Some(stream) = &self.legacy {
            Some(stream.lock().await)
        } else {
            None
        };
        let response = ok_response(
            wire.request(
                Method::POST,
                &self.endpoint,
                &headers,
                Some(&felan_json::to_string(&message)),
            )
            .await?,
        )
        .await?;
        let session_id = response.headers().get("mcp-session-id").cloned();
        let Some(id) = id else {
            return Ok((Value::Null, session_id));
        };
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let result = if let Some(stream) = &mut legacy {
            stream.reply(id).await?
        } else if content_type.starts_with("text/event-stream") {
            Sse::new(response).reply(id).await?
        } else if content_type.starts_with("application/json") {
            let text = read_body(response).await?;
            let value = parse_rpc(&text)?;
            matching_result(value, id)?.ok_or_else(|| "Unexpected MCP response id".to_owned())?
        } else {
            return Err("MCP response has an unsupported Content-Type"
                .to_owned()
                .into());
        };
        Ok((result, session_id))
    }
}

async fn read_body(response: Response) -> Result<String> {
    http::read_body(response)
        .await
        .map_err(|error| match error {
            ReadError::Http(error) => McpError::network(error),
            ReadError::TooLarge => "MCP response is too large".to_owned().into(),
        })
}
async fn ok_response(response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let text = read_body(response).await.unwrap_or_default();
    Err(McpError::http(status.as_u16(), &text))
}
fn parse_rpc(message: &str) -> Result<Value> {
    let value =
        felan_json::parse(message).map_err(|_| "MCP response is not valid JSON".to_owned())?;
    if value["jsonrpc"] != "2.0" {
        return Err("MCP response has an invalid JSON-RPC version"
            .to_owned()
            .into());
    }
    Ok(value)
}
fn matching_result(mut response: Value, id: u64) -> Result<Option<Value>> {
    if response["id"].as_u64() != Some(id) {
        return Ok(None);
    }
    if response.get("error").is_some() {
        return Err("MCP JSON-RPC request failed".to_owned().into());
    }
    Ok(Some(
        response
            .get_mut("result")
            .ok_or_else(|| "MCP response has no result".to_owned())?
            .take(),
    ))
}

struct Sse {
    response: Response,
    buffer: Vec<u8>,
    position: usize,
}
impl Sse {
    fn new(response: Response) -> Self {
        Self {
            response,
            buffer: Vec::new(),
            position: 0,
        }
    }

    async fn line(&mut self) -> Result<Option<&[u8]>> {
        let mut scan = self.position;
        loop {
            if let Some(end) = self.buffer[scan..].iter().position(|byte| *byte == b'\n') {
                let end = scan + end;
                let line = &self.buffer[self.position..end];
                self.position = end + 1;
                return Ok(Some(line.strip_suffix(b"\r").unwrap_or(line)));
            }
            if self.position > 0 {
                self.buffer.drain(..self.position);
                self.position = 0;
            }
            scan = self.buffer.len();
            let Some(chunk) = self.response.chunk().await.map_err(McpError::network)? else {
                return Ok(None);
            };
            if self.buffer.len() + chunk.len() > MAX_FRAME {
                return Err("MCP SSE event is too large".to_owned().into());
            }
            self.buffer.extend_from_slice(&chunk);
        }
    }

    async fn next(&mut self) -> Result<Option<(String, String)>> {
        let mut kind = "message".to_owned();
        let mut data = Vec::new();
        while let Some(line) = self.line().await? {
            if line.is_empty() {
                if !data.is_empty() {
                    data.pop();
                    return Ok(Some((kind, String::from_utf8_lossy(&data).into_owned())));
                }
                kind = "message".to_owned();
            } else if let Some(value) = line.strip_prefix(b"event:") {
                kind =
                    String::from_utf8_lossy(value.strip_prefix(b" ").unwrap_or(value)).into_owned();
            } else if let Some(value) = line.strip_prefix(b"data:") {
                if data.len() + value.len() >= MAX_FRAME {
                    return Err("MCP SSE event is too large".to_owned().into());
                }
                data.extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
                data.push(b'\n');
            }
        }
        Ok(None)
    }

    async fn reply(&mut self, id: u64) -> Result<Value> {
        while let Some((kind, data)) = self.next().await? {
            if kind == "message"
                && let Some(result) = matching_result(parse_rpc(&data)?, id)?
            {
                return Ok(result);
            }
        }
        Err("MCP SSE stream ended before the reply".to_owned().into())
    }
}
