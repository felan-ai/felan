use crate::{ResponsesOptions, endpoint, history::continuation_items, response::Response};
use felan_models::{Model, arguments::format_syntax_error};
use felan_tls::connect_websocket;
use futures::{SinkExt, StreamExt};
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::TcpStream,
    sync::{Mutex as AsyncMutex, oneshot},
    task::JoinHandle,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
#[derive(Hash, Eq, PartialEq, Clone)]
struct Key {
    session: String,
    account: String,
    headers_digest: [u8; 32],
    url: String,
}
struct Continuation {
    settings: String,
    input: Vec<Value>,
    response_id: String,
}
struct Connection {
    socket: Socket,
    created: Instant,
    continuation: Option<Continuation>,
}
struct IdleConnection {
    checkout: oneshot::Sender<()>,
    task: JoinHandle<Option<Connection>>,
}
impl IdleConnection {
    async fn checkout(self) -> Option<Connection> {
        let _ = self.checkout.send(());
        self.task.await.ok().flatten()
    }
}
type Entry = AsyncMutex<Option<IdleConnection>>;
#[derive(Default)]
struct Sessions {
    entries: HashMap<Key, Arc<Entry>>,
    fallback: HashSet<Key>,
}
#[derive(Clone, Default)]
pub(crate) struct WebSockets(Arc<Mutex<Sessions>>);
pub(crate) struct Request<'a> {
    pub url: &'a str,
    pub headers: HeaderMap,
    pub model: &'a Model,
    pub options: &'a ResponsesOptions,
    pub body: &'a Value,
    pub account: &'a str,
}

fn headers_digest(req: &Request<'_>) -> [u8; 32] {
    Sha256::digest(req.headers["authorization"].as_bytes()).into()
}

fn settings(body: &Value) -> String {
    let mut b = serde_json::Map::new();
    for (k, v) in body.as_object().into_iter().flatten() {
        if !matches!(
            k.as_str(),
            "input" | "previous_response_id" | "max_output_tokens"
        ) {
            b.insert(k.clone(), v.clone());
        }
    }
    felan_json::to_string(&Value::Object(b))
}
fn frame(body: &Value, prev: Option<&Continuation>) -> String {
    let mut frame = json!({"type":"response.create"});
    if let Some(obj) = body.as_object() {
        for (k, v) in obj {
            frame[k] = v.clone();
        }
    }
    if let Some(prev) = prev
        && let Some(input) = body["input"].as_array()
        && input.len() >= prev.input.len()
        && settings(body) == prev.settings
        && input
            .iter()
            .zip(&prev.input)
            .all(|(a, b)| felan_json::to_string(a) == felan_json::to_string(b))
    {
        frame["previous_response_id"] = prev.response_id.clone().into();
        frame["input"] = json!(input[prev.input.len()..]);
    }
    felan_json::to_string(&frame)
}
async fn timeout<F: Future>(ms: Option<u64>, future: F, label: &str) -> Result<F::Output, String> {
    if let Some(ms) = ms.filter(|ms| *ms > 0) {
        tokio::time::timeout(Duration::from_millis(ms), future)
            .await
            .map_err(|_| format!("WebSocket {label} timeout after {ms}ms"))
    } else {
        Ok(future.await)
    }
}
enum Failure {
    Provider(String),
    Transport(String),
    Retry(String, String),
}
impl WebSockets {
    fn sessions(&self) -> std::sync::MutexGuard<'_, Sessions> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(crate) fn close(&self, id: Option<&str>) {
        let mut s = self.sessions();
        s.entries
            .retain(|k, _| id.is_some_and(|id| id != k.session));
        s.fallback.retain(|k| id.is_some_and(|id| id != k.session));
    }
    fn park(&self, key: Key, entry: &Arc<Entry>, mut conn: Connection) -> IdleConnection {
        let (checkout, mut requested) = oneshot::channel();
        let owner = Arc::downgrade(&self.0);
        let saved = Arc::downgrade(entry);
        let task = tokio::spawn(async move {
            let deadline = tokio::time::sleep(Duration::from_secs(300));
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    result = &mut requested => {
                        if result.is_ok() && conn.created.elapsed() < Duration::from_secs(45 * 60) {
                            return Some(conn);
                        }
                        break;
                    }
                    () = &mut deadline => break,
                    message = conn.socket.next() => match message {
                        Some(Ok(Message::Close(_))) => {
                            let _ = conn.socket.flush().await;
                            break;
                        }
                        Some(Ok(_)) => {},
                        Some(Err(_)) | None => break,
                    },
                }
            }
            if let (Some(owner), Some(saved)) = (owner.upgrade(), saved.upgrade())
                && let Ok(_guard) = saved.try_lock()
            {
                let mut sessions = owner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if sessions
                    .entries
                    .get(&key)
                    .is_some_and(|e| Arc::ptr_eq(e, &saved))
                {
                    sessions.entries.remove(&key);
                }
            }
            None
        });
        IdleConnection { checkout, task }
    }
    async fn attempt(
        &self,
        req: &Request<'_>,
        key: Option<&Key>,
        out: &mut Response<'_>,
        started: &mut bool,
    ) -> Result<(), Failure> {
        let entry = key.map(|key| {
            self.sessions()
                .entries
                .entry(key.clone())
                .or_default()
                .clone()
        });
        let mut guard = entry.as_ref().and_then(|e| e.try_lock().ok());
        let cached = matches!(req.options.transport(), Some("auto" | "websocket-cached"));
        let idle = guard.as_mut().and_then(|g| g.take());
        let connected = match idle {
            Some(idle) => idle.checkout().await,
            None => None,
        };
        let mut conn = if let Some(conn) = connected {
            conn
        } else {
            let mut handshake = req
                .url
                .into_client_request()
                .map_err(|e| Failure::Transport(e.to_string()))?;
            handshake.headers_mut().extend(req.headers.clone());
            handshake
                .headers_mut()
                .entry(ACCEPT)
                .or_insert(HeaderValue::from_static("*/*"));
            let (socket, _) = timeout(
                Some(req.options.websocket_connect_timeout_ms.unwrap_or(15000)),
                connect_websocket(handshake, None),
                "connect",
            )
            .await
            .map_err(Failure::Transport)?
            .map_err(|e| Failure::Transport(e.to_string()))?;
            Connection {
                socket,
                created: Instant::now(),
                continuation: None,
            }
        };
        let payload = frame(
            req.body,
            if cached {
                conn.continuation.as_ref()
            } else {
                None
            },
        );
        conn.socket
            .send(Message::Text(payload.into()))
            .await
            .map_err(|e| Failure::Transport(e.to_string()))?;
        loop {
            let next = timeout(req.options.timeout_ms, conn.socket.next(), "idle")
                .await
                .map_err(Failure::Transport)?;
            let frame = next
                .ok_or_else(|| {
                    Failure::Transport("WebSocket stream closed before response.completed".into())
                })?
                .map_err(|e| Failure::Transport(e.to_string()))?;
            let txt = match frame {
                Message::Text(s) => s.to_string(),
                Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                Message::Close(c) => {
                    let msg = if let Some(c) = c {
                        let reason = if c.reason.is_empty() && u16::from(c.code) == 1009 {
                            "message too big"
                        } else {
                            &c.reason
                        };
                        format!("WebSocket closed {} {}", u16::from(c.code), reason)
                            .trim_end()
                            .to_owned()
                    } else {
                        "WebSocket closed".into()
                    };
                    return Err(Failure::Transport(msg));
                }
                _ => continue,
            };
            if txt.is_empty() {
                continue;
            }
            let data = felan_json::parse(&txt).map_err(|e| {
                Failure::Provider(format!(
                    "Invalid Codex WebSocket JSON: {}",
                    format_syntax_error(&txt, &e)
                ))
            })?;
            if let Some(hook) = &req.options.on_provider_stream_event {
                hook(data.clone(), req.model.clone())
                    .await
                    .map_err(Failure::Provider)?;
            }
            let Some(kind) = data["type"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            if matches!(kind, "response.failed" | "error") {
                let code = data["code"]
                    .as_str()
                    .or(data["error"]["code"].as_str())
                    .or(data["response"]["error"]["code"].as_str());
                if let Err(err) = out.chunk(&data) {
                    return Err(match code {
                        Some(
                            s @ ("websocket_connection_limit_reached"
                            | "previous_response_not_found"),
                        ) => Failure::Retry(s.into(), err),
                        _ => Failure::Provider(err),
                    });
                }
            }
            if !*started {
                if let Some(end) = data["response"]["end_turn"].as_bool().filter(|_| {
                    matches!(
                        kind,
                        "response.done" | "response.completed" | "response.incomplete"
                    )
                }) {
                    out.message.end_turn = Some(end);
                }
                *started = true;
                out.start();
            }
            out.chunk(&data).map_err(Failure::Provider)?;
            if matches!(
                kind,
                "response.completed" | "response.done" | "response.incomplete"
            ) {
                break;
            }
        }
        out.validate().map_err(Failure::Provider)?;
        if let (Some(key), Some(entry), Some(mut g)) = (key, entry.as_ref(), guard.take()) {
            if cached && let Some(id) = &out.message.response_id {
                let mut input = req.body["input"].as_array().cloned().unwrap_or_default();
                input.extend(
                    continuation_items(
                        req.model,
                        &out.message.clone().convert_text(),
                        &out.grammar,
                    )
                    .map_err(Failure::Provider)?,
                );
                conn.continuation = Some(Continuation {
                    settings: settings(req.body),
                    input,
                    response_id: id.clone(),
                });
            }
            *g = Some(self.park(key.clone(), entry, conn));
        }
        Ok(())
    }
    pub(crate) async fn try_stream(
        &self,
        req: Request<'_>,
        out: &mut Response<'_>,
    ) -> Result<bool, String> {
        let key = endpoint::session_id(req.options)
            .filter(|s| !s.is_empty())
            .map(|s| Key {
                session: s.into(),
                account: req.account.into(),
                headers_digest: headers_digest(&req),
                url: req.url.into(),
            });
        if key
            .as_ref()
            .is_some_and(|k| self.sessions().fallback.contains(k))
        {
            return Ok(false);
        }
        let mut started = false;
        let mut retried_limit = false;
        let mut retried_missing = false;
        loop {
            let result = tokio::select! {biased;_=req.options.signal.cancelled()=>return Err("Request was aborted".into()),r=self.attempt(&req,key.as_ref(),out,&mut started)=>r};
            let failed = match result {
                Ok(()) => return Ok(true),
                Err(Failure::Provider(e)) => return Err(e),
                Err(Failure::Retry(code, e)) => {
                    if code == "previous_response_not_found" && !retried_missing {
                        retried_missing = true;
                        continue;
                    }
                    if code == "websocket_connection_limit_reached" && !started {
                        if !retried_limit {
                            retried_limit = true;
                            continue;
                        }
                        e
                    } else {
                        return Err(e);
                    }
                }
                Err(Failure::Transport(e)) => e,
            };
            if let Some(k) = key {
                let mut s = self.sessions();
                s.fallback.insert(k.clone());
                s.entries.remove(&k);
            }
            // Key order as Pi builds the details object.
            let mut details = serde_json::Map::new();
            let transport = req.options.transport().unwrap_or("auto");
            details.insert("configuredTransport".into(), transport.into());
            if !started {
                details.insert("fallbackTransport".into(), "sse".into());
            }
            let phase = if started {
                "after_message_stream_start"
            } else {
                "before_message_stream_start"
            };
            details.insert("eventsEmitted".into(), started.into());
            details.insert("phase".into(), phase.into());
            let bytes = felan_json::to_string(req.body).len();
            details.insert("requestBytes".into(), bytes.into());
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            out.message.diagnostics.get_or_insert_default().push(json!({"type":"provider_transport_failure","timestamp":timestamp,"error":{"name":"Error","message":failed},"details":details}));
            return if started { Err(failed) } else { Ok(false) };
        }
    }
}
