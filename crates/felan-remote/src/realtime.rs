use crate::{
    Error, Result,
    state::uuid,
    token::{endpoint, retry_delay},
};
use futures::{SinkExt, StreamExt};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::Url;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const TEXT_INTERVAL: i64 = 250;
const IDLE: i64 = 60_000;
const JOIN_TIMEOUT: i64 = 15_000;
const MAX_STREAMS: usize = 64;
const MAX_BUFFER: usize = 128 * 1024;

enum Join {
    Joining(i64),
    Ready,
    Retry(i64),
}
struct SessionChannel {
    reference: String,
    idle_at: i64,
    join: Join,
    attempt: u32,
}
struct DisplayStream {
    event: Value,
    text: String,
    idle_at: i64,
    next_offset: u64,
    last_sent: Option<i64>,
    dropped: bool,
}
impl DisplayStream {
    fn due(&self) -> i64 {
        self.last_sent
            .map_or(i64::MIN, |t| t.saturating_add(TEXT_INTERVAL))
    }
    fn session(&self) -> &str {
        self.event["session"].as_str().unwrap_or_default()
    }
}
fn lost() -> Error {
    Error::new("retry", "Realtime connection is temporarily unavailable.")
}
async fn bounded<F: std::future::Future>(f: F) -> Result<F::Output> {
    timeout(Duration::from_secs(15), f)
        .await
        .map_err(|_| lost())
}

pub struct Realtime {
    socket: Option<Socket>,
    url: Url,
    topic: String,
    reference: u64,
    join_ref: String,
    token: String,
    rotated: bool,
    sessions: IndexMap<String, SessionChannel>,
    streams: IndexMap<String, DisplayStream>,
    buffer_bytes: usize,
    notifications: VecDeque<Value>,
    heartbeat: Option<String>,
}
impl Realtime {
    pub async fn connect(info: &Value) -> Result<Self> {
        let mut socket = Self::open(info).await?;
        socket.subscribe().await?;
        Ok(socket)
    }
    async fn open(info: &Value) -> Result<Self> {
        let api = endpoint(info["supabase"]["url"].as_str().unwrap_or_default())?;
        let mut url = Url::parse(&format!("{api}/realtime/v1/websocket")).map_err(|_| lost())?;
        url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
            .map_err(|_| lost())?;
        url.query_pairs_mut()
            .append_pair(
                "apikey",
                info["supabase"]["publishableKey"]
                    .as_str()
                    .ok_or_else(lost)?,
            )
            .append_pair("vsn", "2.0.0");
        let host = info["host"]["id"].as_str().ok_or_else(lost)?;
        uuid(host)?;
        let mut rt = Self {
            socket: None,
            rotated: false,
            sessions: Default::default(),
            streams: Default::default(),
            buffer_bytes: 0,
            url,
            topic: format!("realtime:host:{host}"),
            reference: 0,
            join_ref: String::new(),
            token: info["token"].as_str().ok_or_else(lost)?.to_owned(),
            notifications: VecDeque::new(),
            heartbeat: None,
        };
        rt.open_transport().await?;
        Ok(rt)
    }
    pub async fn reconnect_authorized(&mut self, token: &str) -> Result<()> {
        if self.token != token {
            self.rotated = true;
            self.token = token.into();
        }
        self.reconnect().await
    }
    pub async fn reconnect(&mut self) -> Result<()> {
        self.open_transport().await?;
        self.subscribe().await
    }
    async fn open_transport(&mut self) -> Result<()> {
        self.socket.take();
        self.heartbeat = None;
        self.notifications.clear();
        self.sessions.clear();
        let config = WebSocketConfig::default()
            .max_message_size(Some(256 * 1024))
            .max_frame_size(Some(256 * 1024));
        let (socket, _) = bounded(connect_async_with_config(
            self.url.as_str(),
            Some(config),
            false,
        ))
        .await?
        .map_err(|_| lost())?;
        self.socket = Some(socket);
        Ok(())
    }
    async fn subscribe(&mut self) -> Result<()> {
        let reference = self.next_ref();
        self.join_ref = reference.clone();
        self.join(&self.topic.clone(), reference, self.rotated)
            .await
    }
    async fn join(&mut self, topic: &str, reference: String, rotated: bool) -> Result<()> {
        self.send_join(topic, &reference, rotated).await?;
        bounded(async {
            loop {
                let v = self.read().await?;
                if v[0] == reference && v[1] == reference && v[2] == topic && v[3] == "phx_reply" {
                    return if v[4]["status"] == "ok" {
                        Ok(())
                    } else {
                        Err(lost())
                    };
                }
                self.handle(&v, 0)?;
            }
        })
        .await?
    }
    async fn send_join(&mut self, topic: &str, reference: &str, rotated: bool) -> Result<()> {
        let mut payload = json!({"config":{"broadcast":{"ack":false,"self":false},"presence":{"key":"","enabled":false},"postgres_changes":[],"private":true},"access_token":self.token});
        if rotated {
            payload["version"] = json!("realtime-js/2.97.0");
        }
        self.send(json!([reference, reference, topic, "phx_join", payload]))
            .await
    }
    pub async fn update_token(&mut self, token: &str) -> Result<()> {
        if self.token != token {
            let reference = self.next_ref();
            self.send(
                json!([self.join_ref,reference,self.topic,"access_token",{"access_token":token}]),
            )
            .await?;
            let sessions: Vec<_> = self
                .sessions
                .iter()
                .map(|(id, c)| (id.clone(), c.reference.clone()))
                .collect();
            for (session, joined) in sessions {
                let r = self.next_ref();
                self.send(
                    json!([joined,r,session_topic(&session),"access_token",{"access_token":token}]),
                )
                .await?;
            }
            self.token = token.into();
            self.rotated = true;
        }
        Ok(())
    }
    pub(crate) fn queue_text(&mut self, mut event: Value, now: i64) -> Result<()> {
        let text = event["text"].take();
        event["text"] = json!("");
        let text = text.as_str().ok_or_else(lost)?;
        if text.is_empty() {
            return Ok(());
        }
        let session = event["session"].as_str().ok_or_else(lost)?.to_owned();
        uuid(&session)?;
        let stream = &event["stream"];
        let key = felan_json::to_string(&json!([
            session,
            stream["id"],
            stream["message"],
            stream["kind"]
        ]));
        let offset = stream["offset"].as_u64().ok_or_else(lost)?;
        let mut state = if let Some(state) = self.streams.shift_remove(&key) {
            state
        } else {
            if self.streams.len() >= MAX_STREAMS {
                let Some(i) = self.streams.values().position(|s| s.due() <= now) else {
                    return Ok(());
                };
                if let Some((_, old)) = self.streams.shift_remove_index(i) {
                    self.buffer_bytes -= old.text.len();
                }
            }
            DisplayStream {
                event,
                text: String::new(),
                idle_at: 0,
                next_offset: offset,
                last_sent: None,
                dropped: false,
            }
        };
        state.idle_at = now.saturating_add(IDLE);
        if !state.dropped && offset != state.next_offset {
            self.buffer_bytes -= state.text.len();
            state.text = String::new();
            state.dropped = true;
        }
        if !state.dropped {
            state.text.push_str(text);
            state.next_offset = offset + text.chars().count() as u64;
            self.buffer_bytes += text.len();
        }
        self.streams.insert(key, state);
        for stream in self.streams.values_mut() {
            if self.buffer_bytes <= MAX_BUFFER {
                break;
            }
            self.buffer_bytes -= stream.text.len();
            stream.text = String::new();
            stream.dropped = true;
        }
        if let Some(channel) = self.sessions.get_mut(&session) {
            channel.idle_at = now.saturating_add(IDLE);
        }
        Ok(())
    }
    pub(crate) fn retain_text(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.streams.retain(|_, s| {
            let retain = keep(s.session());
            if !retain {
                self.buffer_bytes -= s.text.len();
            }
            retain
        });
    }
    pub(crate) fn sessions_with_text(&self) -> impl Iterator<Item = &str> {
        self.streams.values().map(DisplayStream::session)
    }
    pub(crate) fn deadline(&self) -> Option<i64> {
        let channel_times = self.sessions.values().flat_map(|c| {
            [
                Some(c.idle_at),
                match c.join {
                    Join::Joining(t) | Join::Retry(t) => Some(t),
                    _ => None,
                },
            ]
            .into_iter()
            .flatten()
        });
        let stream_times = self.streams.values().flat_map(|s| {
            let due = if s.text.is_empty() {
                None
            } else {
                match self.sessions.get(s.session()) {
                    None => Some(i64::MIN),
                    Some(c) if matches!(c.join, Join::Ready) => Some(s.due()),
                    _ => None,
                }
            };
            [Some(s.idle_at), due].into_iter().flatten()
        });
        channel_times.chain(stream_times).min()
    }
    pub(crate) async fn service(&mut self, now: i64) -> Result<()> {
        self.streams.retain(|_, s| {
            let keep = s.idle_at > now;
            if !keep {
                self.buffer_bytes -= s.text.len();
            }
            keep
        });
        let mut leave = Vec::new();
        for (session, channel) in &mut self.sessions {
            if channel.idle_at <= now || matches!(channel.join, Join::Retry(at) if at <= now) {
                leave.push(session.clone());
            } else if matches!(channel.join, Join::Joining(at) if at <= now) {
                retry_channel(channel, now);
            }
        }
        for session in leave {
            if let Some(c) = self.sessions.shift_remove(&session) {
                self.leave_session(&session, &c.reference).await?;
                if c.idle_at > now {
                    self.join_session(&session, now, c.idle_at, c.attempt)
                        .await?;
                }
            }
        }
        for i in 0..self.streams.len() {
            let Some((_, s)) = self.streams.get_index_mut(i) else {
                continue;
            };
            if s.text.is_empty() {
                continue;
            }
            let session = s.session().to_owned();
            let Some(channel) = self.sessions.get_mut(&session) else {
                self.join_session(&session, now, now.saturating_add(IDLE), 0)
                    .await?;
                continue;
            };
            if !matches!(channel.join, Join::Ready) || s.due() > now {
                continue;
            }
            channel.idle_at = now.saturating_add(IDLE);
            let joined = channel.reference.clone();
            let end = s.text.floor_char_boundary(
                s.text
                    .len()
                    .min(felan_protocol::publication_limits::TEXT_CHUNK_BYTES),
            );
            let offset = s.event["stream"]["offset"].as_u64().ok_or_else(lost)?;
            let mut payload = s.event.clone();
            let chunk = &s.text[..end];
            payload["text"] = json!(chunk);
            s.event["stream"]["offset"] = json!(offset + chunk.chars().count() as u64);
            s.text.drain(..end);
            self.buffer_bytes -= end;
            s.last_sent = Some(now);
            self.send_binary(&session_topic(&session), &joined, &payload)
                .await?;
        }
        Ok(())
    }
    async fn leave_session(&mut self, session: &str, joined: &str) -> Result<()> {
        let r = self.next_ref();
        self.send(json!([joined, r, session_topic(session), "phx_leave", {}]))
            .await
    }
    async fn join_session(
        &mut self,
        session: &str,
        now: i64,
        idle_at: i64,
        attempt: u32,
    ) -> Result<()> {
        let reference = self.next_ref();
        self.send_join(&session_topic(session), &reference, false)
            .await?;
        self.sessions.insert(
            session.into(),
            SessionChannel {
                reference,
                idle_at,
                join: Join::Joining(now.saturating_add(JOIN_TIMEOUT)),
                attempt,
            },
        );
        Ok(())
    }
    async fn send_binary(&mut self, topic: &str, joined: &str, payload: &Value) -> Result<()> {
        let r = self.next_ref();
        let mut bytes = vec![
            3,
            joined.len() as u8,
            r.len() as u8,
            topic.len() as u8,
            4,
            0,
            1,
        ];
        for field in [
            joined.as_bytes(),
            r.as_bytes(),
            topic.as_bytes(),
            b"text",
            felan_json::to_string(payload).as_bytes(),
        ] {
            bytes.extend_from_slice(field);
        }
        bounded(
            self.socket
                .as_mut()
                .ok_or_else(lost)?
                .send(Message::Binary(bytes.into())),
        )
        .await?
        .map_err(|_| lost())
    }
    pub async fn heartbeat(&mut self) -> Result<()> {
        if self.heartbeat.is_some() {
            return Err(lost());
        }
        let r = self.next_ref();
        self.send(json!([null, r, "phoenix", "heartbeat", {}]))
            .await?;
        self.heartbeat = Some(r);
        Ok(())
    }
    pub async fn next_command(&mut self) -> Result<Value> {
        let clock = crate::token::system_clock();
        loop {
            if let Some(v) = self.next_activity(&clock).await? {
                return Ok(v);
            }
        }
    }
    pub(crate) async fn next_activity(
        &mut self,
        clock: &crate::token::Clock,
    ) -> Result<Option<Value>> {
        if self.notifications.is_empty() {
            let frame = self.read().await?;
            self.handle(&frame, clock())?;
        }
        Ok(self.notifications.pop_front())
    }
    fn handle(&mut self, v: &Value, now: i64) -> Result<()> {
        if v[2] == "phoenix" && v[3] == "phx_reply" && v[1].as_str() == self.heartbeat.as_deref() {
            self.heartbeat = None;
        }
        if let Some(id) = v[2]
            .as_str()
            .and_then(|topic| topic.strip_prefix("realtime:session:"))
            && let Some(channel) = self.sessions.get_mut(id)
            && v[0] == channel.reference
        {
            if v[3] == "phx_reply"
                && v[1] == channel.reference
                && matches!(channel.join, Join::Joining(_))
            {
                if v[4]["status"] == "ok" {
                    channel.join = Join::Ready;
                    channel.attempt = 0;
                } else {
                    retry_channel(channel, now);
                }
            } else if (v[3] == "phx_close" || v[3] == "phx_error")
                && !matches!(channel.join, Join::Retry(_))
            {
                retry_channel(channel, now);
            }
        }
        if v[2] != self.topic || !(v[0].is_null() || v[0] == self.join_ref) {
            return Ok(());
        }
        if v[3] == "phx_close" || v[3] == "phx_error" {
            return Err(lost());
        }
        if v[3] == "broadcast"
            && v[4]["event"] == "command"
            && let Ok(n) = felan_protocol::wire::parse_realtime_notification(
                &json!({"event":"command","payload":v[4]["payload"]}),
            )
            && self.notifications.is_empty()
        {
            self.notifications.push_back(n);
        }
        Ok(())
    }
    async fn unsubscribe(&mut self) -> Result<()> {
        let r = self.next_ref();
        self.send(json!([self.join_ref, r, self.topic, "phx_leave", {}]))
            .await
    }
    pub async fn close(&mut self) -> Result<()> {
        if self.socket.is_some() {
            self.unsubscribe().await?;
            for (session, channel) in std::mem::take(&mut self.sessions) {
                self.leave_session(&session, &channel.reference).await?;
            }
            if let Some(mut socket) = self.socket.take() {
                bounded(socket.close(None)).await?.map_err(|_| lost())?;
            }
        }
        Ok(())
    }
    fn next_ref(&mut self) -> String {
        self.reference += 1;
        self.reference.to_string()
    }
    async fn send(&mut self, v: Value) -> Result<()> {
        bounded(
            self.socket
                .as_mut()
                .ok_or_else(lost)?
                .send(Message::Text(felan_json::to_string(&v).into())),
        )
        .await?
        .map_err(|_| lost())
    }
    async fn read(&mut self) -> Result<Value> {
        loop {
            let socket = self.socket.as_mut().ok_or_else(lost)?;
            match socket.next().await.transpose().map_err(|_| lost())? {
                Some(Message::Text(s)) => {
                    let v = felan_json::parse(&s).map_err(|_| lost())?;
                    if v.as_array().is_some_and(|a| a.len() == 5) {
                        return Ok(v);
                    }
                }
                Some(Message::Binary(data)) => {
                    if let Some(v) = binary_broadcast(&data) {
                        return Ok(v);
                    }
                }
                Some(Message::Ping(_)) => {
                    socket.flush().await.map_err(|_| lost())?;
                }
                Some(Message::Pong(_)) => {}
                _ => return Err(lost()),
            }
        }
    }
}
fn session_topic(session: &str) -> String {
    format!("realtime:session:{session}")
}
fn retry_channel(channel: &mut SessionChannel, now: i64) {
    channel.join = Join::Retry(now.saturating_add(retry_delay(channel.attempt).as_millis() as i64));
    channel.attempt = channel.attempt.saturating_add(1);
}
fn binary_broadcast(bytes: &[u8]) -> Option<Value> {
    let [4, topic, event, meta, 1, ..] = *bytes else {
        return None;
    };
    let e = 5 + topic as usize;
    let u = e + event as usize;
    let topic = std::str::from_utf8(bytes.get(5..e)?).ok()?;
    let event = std::str::from_utf8(bytes.get(e..u)?).ok()?;
    let data =
        felan_json::parse(std::str::from_utf8(bytes.get(u + meta as usize..)?).ok()?).ok()?;
    Some(json!([null,null,topic,"broadcast",{"type":"broadcast","event":event,"payload":data}]))
}

#[cfg(test)]
#[tokio::test]
async fn realtime_replays_binary_coalescing_reconnect_and_idle_retirement() {
    use std::sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    };
    use tokio::{net::TcpListener, sync::oneshot};
    let f = felan_json::parse(include_str!("../tests/fixtures/gaps.json")).unwrap();
    let base = felan_json::parse(include_str!("../tests/fixtures/exchange.json")).unwrap();
    let c = &f["realtime"];
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut info = base["http"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["path"] == "/api/v1/hosts/token")
        .unwrap()["response"]
        .clone();
    info["supabase"]["url"] = json!(origin);
    let trace = c["trace"].as_array().unwrap().clone();
    let incoming = hex::decode(c["incoming"].as_str().unwrap()).unwrap();
    let (disconnect, disconnected) = oneshot::channel();
    let server = tokio::spawn(async move {
        let mut sockets = 0;
        let mut peer: Option<WebSocketStream<TcpStream>> = None;
        let mut disconnected = Some(disconnected);
        for (index, frame) in trace.iter().enumerate() {
            if frame["n"] != sockets {
                if let Some(mut old) = peer.take() {
                    disconnected.take().unwrap().await.unwrap();
                    old.close(None).await.unwrap();
                }
                let (tcp, _) = listener.accept().await.unwrap();
                peer = Some(tokio_tungstenite::accept_async(tcp).await.unwrap());
                sockets += 1;
            }
            let peer = peer.as_mut().unwrap();
            let message = peer.next().await.unwrap().unwrap();
            if let Some(bytes) = frame["bytes"].as_str() {
                assert!(message.is_binary());
                assert_eq!(
                    hex::encode(message.into_data()),
                    bytes,
                    "binary frame {index}"
                );
            } else {
                let v = felan_json::parse(message.to_text().unwrap()).unwrap();
                assert_eq!(v[2], frame["topic"]);
                assert_eq!(v[3], frame["op"]);
                peer.send(Message::Text(
                    felan_json::to_string(
                        &json!([v[0],v[1],v[2],"phx_reply",{"status":"ok","response":{}}]),
                    )
                    .into(),
                ))
                .await
                .unwrap();
                if index == 0 {
                    peer.send(Message::Binary(incoming.clone().into()))
                        .await
                        .unwrap();
                }
            }
        }
    });
    let now = Arc::new(AtomicI64::new(0));
    let clock: crate::token::Clock = {
        let now = now.clone();
        Arc::new(move || now.load(Ordering::SeqCst))
    };
    let inputs = c["inputs"].as_array().unwrap();
    timeout(Duration::from_secs(30), async {
        let mut rt = Realtime::connect(&info).await.unwrap();
        let notice = rt.next_activity(&clock).await.unwrap().unwrap();
        assert_eq!(notice["payload"], c["notices"][0]);
        rt.queue_text(inputs[0].clone(), 0).unwrap();
        rt.service(0).await.unwrap();
        assert!(rt.next_activity(&clock).await.unwrap().is_none());
        rt.service(0).await.unwrap();
        assert_eq!(rt.reference, 2 + c["beforeWindow"].as_u64().unwrap());
        rt.queue_text(inputs[1].clone(), 100).unwrap();
        rt.queue_text(inputs[2].clone(), 100).unwrap();
        assert_eq!(rt.deadline(), Some(250));
        rt.service(249).await.unwrap();
        assert_eq!(rt.reference, 2 + c["beforeWindow"].as_u64().unwrap());
        rt.service(250).await.unwrap();
        rt.queue_text(inputs[3].clone(), 300).unwrap();
        rt.service(300).await.unwrap();
        disconnect.send(()).unwrap();
        assert!(rt.next_activity(&clock).await.is_err());
        rt.reconnect().await.unwrap();
        rt.service(300).await.unwrap();
        now.store(300, Ordering::SeqCst);
        assert!(rt.next_activity(&clock).await.unwrap().is_none());
        rt.service(499).await.unwrap();
        assert_eq!(rt.deadline(), Some(500));
        rt.service(500).await.unwrap();
        rt.service(60_499).await.unwrap();
        assert_eq!(rt.deadline(), Some(60_500));
        rt.service(60_500).await.unwrap();
        assert!(rt.sessions.is_empty());
        assert!(rt.streams.is_empty());
        server.await.unwrap();
    })
    .await
    .unwrap();
}
