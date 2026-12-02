use crate::{Error, Result, state::uuid, token::endpoint};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::Url;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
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
    sessions: indexmap::IndexMap<String, String>,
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
        let mut payload = json!({"config":{"broadcast":{"ack":false,"self":false},"presence":{"key":"","enabled":false},"postgres_changes":[],"private":true},"access_token":self.token});
        if rotated {
            payload["version"] = json!("realtime-js/2.97.0");
        }
        self.send(json!([reference, reference, topic, "phx_join", payload]))
            .await?;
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
                self.handle(&v)?;
            }
        })
        .await?
    }
    pub async fn update_token(&mut self, token: &str) -> Result<()> {
        if self.token != token {
            let reference = self.next_ref();
            self.send(
                json!([self.join_ref,reference,self.topic,"access_token",{"access_token":token}]),
            )
            .await?;
            for (topic, joined) in self.sessions.clone() {
                let r = self.next_ref();
                self.send(json!([joined,r,topic,"access_token",{"access_token":token}]))
                    .await?;
            }
            self.token = token.into();
            self.rotated = true;
        }
        Ok(())
    }
    pub(crate) async fn broadcast_text(&mut self, event: &Value) -> Result<()> {
        let session = event["session"].as_str().ok_or_else(lost)?;
        uuid(session)?;
        let topic = format!("realtime:session:{session}");
        let joined = if let Some(r) = self.sessions.get(&topic) {
            r.clone()
        } else {
            if self.sessions.len() == 64
                && let Some((old, joined)) = self.sessions.shift_remove_index(0)
            {
                let r = self.next_ref();
                self.send(json!([joined, r, old, "phx_leave", {}])).await?;
            }
            let r = self.next_ref();
            self.join(&topic, r.clone(), false).await?;
            self.sessions.insert(topic.clone(), r.clone());
            r
        };
        let mut offset = event["stream"]["offset"].as_u64().ok_or_else(lost)?;
        let mut remaining = event["text"].as_str().ok_or_else(lost)?;
        while !remaining.is_empty() {
            let end = remaining.floor_char_boundary(remaining.len().min(32768));
            let chunk = &remaining[..end];
            let mut payload = event.clone();
            payload["text"] = json!(chunk);
            payload["stream"]["offset"] = json!(offset);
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
                felan_json::to_string(&payload).as_bytes(),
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
            .map_err(|_| lost())?;
            remaining = &remaining[end..];
            offset += chunk.chars().count() as u64;
        }
        Ok(())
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
        loop {
            if let Some(v) = self.notifications.pop_front() {
                return Ok(v);
            }
            let frame = self.read().await?;
            self.handle(&frame)?;
        }
    }
    fn handle(&mut self, v: &Value) -> Result<()> {
        if v[2] == "phoenix" && v[3] == "phx_reply" && v[1].as_str() == self.heartbeat.as_deref() {
            self.heartbeat = None;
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
            for (topic, joined) in std::mem::take(&mut self.sessions) {
                let r = self.next_ref();
                self.send(json!([joined, r, topic, "phx_leave", {}]))
                    .await?;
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
