use crate::{
    config::{HttpTransport, ServerConfig},
    http::{self, ReadError},
    manager::{McpError, Result, interrupt},
    oauth::OAuthSession,
    sse::Sse,
};
use felan_agent::CancellationToken;
use reqwest::{Client, Method, Response, header};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, oneshot};
use url::Url;

const CLIENT: &str = "felan-mcp";
const PROTOCOLS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];
const SSE_TYPE: &str = "text/event-stream";
const SESSION_ID: &str = "mcp-session-id";
const PROTOCOL_VERSION: &str = "mcp-protocol-version";
const RETRY_DELAYS: [u64; 2] = [1000, 1500];
const MAX_SERVER_REPLIES: usize = 32;

#[cfg(test)]
pub(crate) type RetryClock =
    Arc<dyn Fn(Duration) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

pub(super) struct Wire {
    pub(super) name: String,
    pub(super) server: ServerConfig,
    pub(super) client: Client,
    pub(super) oauth: Arc<OAuthSession>,
    pub(super) signal: CancellationToken,
    #[cfg(test)]
    pub(super) retry_clock: Option<RetryClock>,
}
impl Wire {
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
            .access_token(&self.name, &self.server, &self.signal)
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
                &self.name,
                &self.server,
                token.as_deref(),
                challenge.as_deref(),
                &self.signal,
            )
            .await?
        else {
            return Ok(response);
        };
        send(Some(&next)).await.map_err(McpError::network)
    }
}

pub(super) struct Connection {
    transport: Arc<Transport>,
    pub(super) tools: Arc<[Value]>,
}

impl Connection {
    pub(super) async fn start(wire: Wire) -> Result<Self> {
        let url = Url::parse(&wire.server.url).map_err(|_| "Invalid MCP server URL".to_owned())?;
        let wire = Arc::new(wire);
        let transport = if wire.server.transport == HttpTransport::Sse {
            Transport::initialize(wire, url, true).await?
        } else {
            match Transport::initialize(wire.clone(), url.clone(), false).await {
                Err(error)
                    if wire.server.transport == HttpTransport::Auto
                        && matches!(error.status, Some(404 | 405 | 406 | 415)) =>
                {
                    Transport::initialize(wire, url, true).await?
                }
                result => result?,
            }
        };
        let tools = transport.fetch_tools().await?;
        Ok(Self { transport, tools })
    }

    pub(super) fn signal(&self) -> &CancellationToken {
        &self.transport.wire.signal
    }

    pub(super) async fn call_tool(&self, name: &str, args: Value) -> Result<Value> {
        self.transport
            .rpc("tools/call", Some(json!({"name": name, "arguments": args})))
            .await
    }
}

type Replies = Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>;
struct RemoveReply<'a>(&'a Replies, u64);
impl Drop for RemoveReply<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

struct StreamEnd {
    last_id: Option<String>,
    replied: bool,
}

struct Transport {
    wire: Arc<Wire>,
    endpoint: Url,
    legacy: Option<tokio::sync::Mutex<Sse>>,
    protocol: OnceLock<header::HeaderValue>,
    session_id: OnceLock<header::HeaderValue>,
    sequence: AtomicU64,
    replies: Replies,
    retry_ms: Mutex<Option<u64>>,
    server_replies: Arc<Semaphore>,
}

impl Transport {
    async fn initialize(wire: Arc<Wire>, url: Url, legacy: bool) -> Result<Arc<Self>> {
        tokio::time::timeout(wire.timeout(), async {
            let (endpoint, stream) = if legacy {
                let mut headers = header::HeaderMap::new();
                headers.insert(header::ACCEPT, header::HeaderValue::from_static(SSE_TYPE));
                let response = wire.request(Method::GET, &url, &headers, None).await?;
                let mut stream = Sse::new(ok_response(response).await?);
                let endpoint = loop {
                    let Some(event) = stream.next(|_| {}).await? else {
                        return Err("MCP SSE endpoint event is missing".to_owned().into());
                    };
                    if event.kind == "endpoint" {
                        break url.join(&event.data).map_err(|_| "Invalid MCP SSE endpoint".to_owned())?;
                    }
                };
                if endpoint.origin() != url.origin() || !endpoint.username().is_empty() || endpoint.password().is_some() {
                    return Err("MCP SSE endpoint has a different origin".to_owned().into());
                }
                (endpoint, Some(tokio::sync::Mutex::new(stream)))
            } else {
                (url, None)
            };
            let transport = Arc::new(Self {
                wire, endpoint, legacy: stream,
                protocol: OnceLock::new(), session_id: OnceLock::new(), sequence: AtomicU64::new(0),
                replies: Mutex::default(), retry_ms: Mutex::default(), server_replies: Arc::new(Semaphore::new(MAX_SERVER_REPLIES)),
            });
            let info = transport.request_rpc("initialize", Some(json!({
                "protocolVersion": PROTOCOLS[0], "capabilities": {}, "clientInfo": { "name": CLIENT, "version": "0.3.0" }
            }))).await?;
            let protocol = info["protocolVersion"].as_str().filter(|v| PROTOCOLS.contains(v)).ok_or_else(|| "MCP server negotiated an unsupported protocol version".to_owned())?;
            if !info["capabilities"].is_object() || !info["serverInfo"]["name"].is_string() || !info["serverInfo"]["version"].is_string() {
                return Err("MCP initialization result is invalid".to_owned().into());
            }
            let version = header::HeaderValue::from_str(protocol).map_err(|_| "Invalid MCP protocol version".to_owned())?;
            let _ = transport.protocol.set(version);
            let response = transport.post(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await?;
            if transport.legacy.is_none() && response.status() == 202 {
                let _ = read_body(response).await;
                transport.open_background();
            }
            Ok(transport)
        }).await.map_err(|_| McpError::timeout())?
    }

    async fn fetch_tools(self: &Arc<Self>) -> Result<Arc<[Value]>> {
        let mut tools = Vec::new();
        let mut cursor = None;
        for _ in 0..100 {
            let mut result = self
                .rpc(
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

    async fn rpc(self: &Arc<Self>, method: &str, params: Option<Value>) -> Result<Value> {
        tokio::time::timeout(self.wire.timeout(), self.request_rpc(method, params))
            .await
            .map_err(|_| McpError::timeout())?
    }

    async fn request_rpc(self: &Arc<Self>, method: &str, params: Option<Value>) -> Result<Value> {
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        let mut message = json!({"method": method});
        if let Some(params) = params {
            message["params"] = params;
        }
        message["jsonrpc"] = json!("2.0");
        message["id"] = json!(id);
        if let Some(stream) = &self.legacy {
            let mut stream = stream.lock().await;
            self.post(&message).await?;
            while let Some(event) = stream.next(|_| {}).await? {
                if event.is_message()
                    && let Some(result) = matching_result(parse_rpc(&event.data)?, id)?
                {
                    return Ok(result);
                }
            }
            return Err("MCP SSE stream ended before the reply".to_owned().into());
        }

        let (tx, mut rx) = oneshot::channel();
        self.replies.lock().unwrap().insert(id, tx);
        let _pending = RemoveReply(&self.replies, id);
        tokio::select! {
            result = &mut rx => return result.map_err(|_| McpError::cancelled())?,
            sent = self.handle_post(&message, method == "initialize") => sent?,
        }
        rx.await.map_err(|_| McpError::cancelled())?
    }

    fn headers(&self, accept: &'static str) -> header::HeaderMap {
        let mut headers = header::HeaderMap::new();
        headers.insert(header::ACCEPT, header::HeaderValue::from_static(accept));
        if let Some(id) = self.session_id.get() {
            headers.insert(SESSION_ID, id.clone());
        }
        if let Some(version) = self.protocol.get() {
            headers.insert(PROTOCOL_VERSION, version.clone());
        }
        headers
    }

    async fn post(&self, message: &Value) -> Result<Response> {
        let mut headers = if self.legacy.is_none() {
            self.headers("application/json, text/event-stream")
        } else {
            header::HeaderMap::new()
        };
        headers.insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        );
        ok_response(
            self.wire
                .request(
                    Method::POST,
                    &self.endpoint,
                    &headers,
                    Some(&felan_json::to_string(message)),
                )
                .await?,
        )
        .await
    }

    async fn handle_post(self: &Arc<Self>, message: &Value, initialize: bool) -> Result<()> {
        let response = self.post(message).await?;
        if initialize
            && let Some(id) = response
                .headers()
                .get(SESSION_ID)
                .filter(|id| !id.is_empty())
        {
            let _ = self.session_id.set(id.clone());
        }
        if response.status() == 202 {
            return Ok(());
        }
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim();
        if content_type.eq_ignore_ascii_case(SSE_TYPE) {
            let end = self.read_stream(response).await?;
            if !end.replied && end.last_id.is_some() {
                self.resume(end.last_id).await;
            }
        } else if content_type.eq_ignore_ascii_case("application/json") {
            let value = parse_json(&read_body(response).await?)?;
            if let Value::Array(values) = value {
                let messages = values
                    .into_iter()
                    .map(validate_rpc)
                    .collect::<Result<Vec<_>>>()?;
                for message in messages {
                    self.dispatch(message);
                }
            } else {
                self.dispatch(validate_rpc(value)?);
            }
        } else {
            return Err("MCP response has an unsupported Content-Type"
                .to_owned()
                .into());
        }
        Ok(())
    }

    fn open_background(self: &Arc<Self>) {
        let transport = Arc::clone(self);
        tokio::spawn(async move {
            let _ = interrupt(&transport.wire.signal, None, async {
                if let Some(response) = transport.open_get(None).await? {
                    let end = transport.read_stream(response).await?;
                    if !end.replied {
                        transport.resume(end.last_id).await;
                    }
                }
                Ok(())
            })
            .await;
        });
    }

    async fn open_get(&self, last_id: Option<&str>) -> Result<Option<Response>> {
        let mut headers = self.headers(SSE_TYPE);
        if let Some(last_id) = last_id {
            headers.insert("last-event-id", event_id_header(last_id)?);
        }
        let response = self
            .wire
            .request(Method::GET, &self.endpoint, &headers, None)
            .await?;
        if response.status() == 405 {
            return Ok(None);
        }
        ok_response(response).await.map(Some)
    }

    async fn resume(self: &Arc<Self>, mut last_id: Option<String>) {
        loop {
            let mut opened = None;
            for default_ms in RETRY_DELAYS {
                let ms = self.retry_ms.lock().unwrap().unwrap_or(default_ms);
                self.wait_retry(Duration::from_millis(ms)).await;
                match self.open_get(last_id.as_deref()).await {
                    Ok(Some(response)) => {
                        opened = Some(response);
                        break;
                    }
                    Ok(None) => return,
                    Err(_) => (),
                }
            }
            let Some(response) = opened else { return };
            match self.read_stream(response).await {
                Ok(end) if !end.replied => last_id = end.last_id,
                _ => return,
            }
        }
    }

    async fn wait_retry(&self, delay: Duration) {
        #[cfg(test)]
        if let Some(clock) = &self.wire.retry_clock {
            clock(delay).await;
            return;
        }
        tokio::time::sleep(delay).await;
    }

    async fn read_stream(self: &Arc<Self>, response: Response) -> Result<StreamEnd> {
        let mut stream = Sse::new(response);
        let mut last_id = None;
        let mut replied = false;
        loop {
            let event = stream
                .next(|ms| *self.retry_ms.lock().unwrap() = Some(ms))
                .await;
            match event {
                Ok(Some(mut event)) => {
                    if let Some(id) = event.id.take() {
                        last_id = Some(id);
                    }
                    if event.is_message()
                        && !event.data.is_empty()
                        && let Ok(value) = parse_rpc(&event.data)
                    {
                        replied |= self.dispatch(value);
                    }
                }
                Ok(None) => break,
                Err(error) if error.category() == "network" || error.category() == "timeout" => {
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(StreamEnd { last_id, replied })
    }

    fn dispatch(self: &Arc<Self>, value: Value) -> bool {
        if let Some(method) = value["method"].as_str() {
            let id = &value["id"];
            if (id.is_string() || id.is_i64() || id.is_u64())
                && value.get("params").is_none_or(Value::is_object)
            {
                let Ok(permit) = self.server_replies.clone().try_acquire_owned() else {
                    return false;
                };
                let reply = if method == "ping" {
                    json!({"result": {}, "jsonrpc": "2.0", "id": id})
                } else {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})
                };
                let transport = Arc::clone(self);
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = interrupt(&transport.wire.signal, None, async {
                        tokio::time::timeout(transport.wire.timeout(), async {
                            let response = transport.post(&reply).await?;
                            let _ = read_body(response).await;
                            Ok(())
                        })
                        .await
                        .map_err(|_| McpError::timeout())?
                    })
                    .await;
                });
            }
            return false;
        }
        let is_response = value.get("result").is_some() || value.get("error").is_some();
        if is_response
            && let Some(id) = value["id"].as_u64()
            && let Some(reply) = self.replies.lock().unwrap().remove(&id)
        {
            let result = matching_result(value, id)
                .and_then(|v| v.ok_or_else(|| "Unexpected MCP response id".to_owned().into()));
            let _ = reply.send(result);
        }
        is_response
    }
}

fn event_id_header(id: &str) -> Result<header::HeaderValue> {
    let id = id.trim_matches([' ', '\t']);
    let invalid = |_| "Invalid MCP event id".to_owned();
    // Fetch's Headers takes a ByteString, not UTF-8 bytes.
    let bytes = if id.is_ascii() {
        Cow::Borrowed(id.as_bytes())
    } else {
        let bytes = id
            .chars()
            .map(|ch| u8::try_from(u32::from(ch)))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(invalid)?;
        Cow::Owned(bytes)
    };
    header::HeaderValue::from_bytes(&bytes).map_err(|_| "Invalid MCP event id".to_owned().into())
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
fn parse_json(message: &str) -> Result<Value> {
    felan_json::parse(message).map_err(|_| "MCP response is not valid JSON".to_owned().into())
}

fn parse_rpc(message: &str) -> Result<Value> {
    validate_rpc(parse_json(message)?)
}

fn validate_rpc(value: Value) -> Result<Value> {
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

#[cfg(test)]
mod redirects;
