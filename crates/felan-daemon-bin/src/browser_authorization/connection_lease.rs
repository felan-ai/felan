use super::chrome_devtools::valid_browser_path;
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_ext_browser::attachment::{Connection, Lease};
use httparse::{Header, Request, Response, Status};
use rand::{TryRng, rngs::SysRng};
use regex::Regex;
use sha1::{Digest, Sha1};
use std::{
    fmt::Write as _,
    net::Ipv4Addr,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy},
    net::{TcpListener, TcpStream},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

const MAX_HEADER: usize = 8192;
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const TOKEN: &str = r"[!#$%&'*+.^_`|~0-9A-Za-z-]+";
const QUOTED: &str = r#""(?:[\t\x20-\x21\x23-\x5B\x5D-\x7E]|\\[\t\x20-\x7E])*""#;
const FAILED: &str = "Chrome connection is unavailable.";
const CANCELLED: &str = "Chrome connection was cancelled.";

pub(super) struct ChromeLease {
    pub connection: Connection,
    state: Arc<LeaseState>,
}

struct LeaseState {
    signal: CancellationToken,
    done: CancellationToken,
    connected: AtomicBool,
}

impl ChromeLease {
    pub(super) fn connected(&self) -> bool {
        !self.state.signal.is_cancelled() && self.state.connected.load(Ordering::Acquire)
    }
}

#[async_trait]
impl Lease for ChromeLease {
    fn signal(&self) -> CancellationToken {
        self.state.signal.clone()
    }

    async fn close(&self) -> Result<(), String> {
        self.state.signal.cancel();
        self.state.done.cancelled().await;
        Ok(())
    }
}

impl Drop for ChromeLease {
    fn drop(&mut self) {
        self.state.signal.cancel();
    }
}

pub(super) async fn create(
    upstream: Connection,
    signal: &CancellationToken,
) -> Result<ChromeLease, String> {
    let invalid = "Chrome connection is invalid.";
    let port = u16::try_from(upstream.port)
        .ok()
        .filter(|port| *port != 0)
        .ok_or(invalid)?;
    if upstream.web_socket_path.len() > 4096 || !valid_browser_path(&upstream.web_socket_path) {
        return Err(invalid.into());
    }
    let listener = tokio::select! {
        biased;
        () = signal.cancelled() => return Err(CANCELLED.into()),
        result = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) => result.map_err(|_| FAILED)?,
    };
    let local_port = listener.local_addr().map_err(|_| FAILED)?.port();
    let mut random = [0u8; 32];
    SysRng.try_fill_bytes(&mut random).map_err(|_| FAILED)?;
    let mut path = String::from("/felan-browser/");
    for b in random {
        write!(path, "{b:02x}").map_err(|_| FAILED)?;
    }
    let state = Arc::new(LeaseState {
        signal: signal.child_token(),
        done: CancellationToken::new(),
        connected: AtomicBool::new(false),
    });
    if state.signal.is_cancelled() {
        return Err(CANCELLED.into());
    }
    let connection = Connection {
        port: local_port.into(),
        web_socket_path: path.clone(),
    };
    tokio::spawn(serve(
        listener,
        path.into(),
        port,
        upstream.web_socket_path,
        state.clone(),
    ));
    Ok(ChromeLease { connection, state })
}

async fn serve(
    listener: TcpListener,
    path: Arc<str>,
    port: u16,
    upstream_path: String,
    state: Arc<LeaseState>,
) {
    let _done = state.done.clone().drop_guard();
    let _signal = state.signal.clone().drop_guard();
    let mut candidates = JoinSet::new();
    let accepted = loop {
        tokio::select! {
            biased;
            () = state.signal.cancelled() => break None,
            // A candidate that failed must not end this wait: another one may already be connected.
            Some(candidate) = candidates.join_next(), if !candidates.is_empty() => {
                if let Ok(Some(peer)) = candidate {
                    break Some(peer);
                }
            }
            peer = listener.accept() => match peer {
                Ok((socket, _)) => { candidates.spawn(read_upgrade(socket, path.clone())); }
                Err(_) => break None,
            },
        }
    };
    drop(listener);
    candidates.shutdown().await;
    if let Some(peer) = accepted {
        tokio::select! {
            biased;
            () = state.signal.cancelled() => {},
            _ = relay(peer, port, &upstream_path, &state.connected) => {},
        }
    }
}

struct Upgrade {
    socket: TcpStream,
    head: Vec<u8>,
    key: String,
    negotiation: Negotiation,
}

async fn read_upgrade(mut socket: TcpStream, path: Arc<str>) -> Option<Upgrade> {
    let (bytes, head) = read_header(&mut socket).await?;
    let mut headers = vec![httparse::EMPTY_HEADER; MAX_HEADER / 4];
    let mut request = Request::new(&mut headers);
    if !matches!(request.parse(&bytes), Ok(Status::Complete(_))) {
        return None;
    }
    let headers = Headers(request.headers);
    if !headers.has("upgrade") {
        let _ = socket
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
        return None;
    }
    if request.method != Some("GET")
        || request.path != Some(&*path)
        || !headers.upgrade(request.version)
        || headers.one("host").is_none_or(str::is_empty)
        || headers.has("origin")
        || headers.one("sec-websocket-version") != Some("13")
        || headers.has("transfer-encoding")
        || (headers.has("content-length") && headers.one("content-length") != Some("0"))
    {
        return None;
    }
    let key = headers.one("sec-websocket-key")?;
    let nonce = STANDARD.decode(key).ok()?;
    if nonce.len() != 16 || STANDARD.encode(nonce) != key {
        return None;
    }
    let negotiation = headers.negotiation()?;
    Some(Upgrade {
        socket,
        head,
        key: key.to_owned(),
        negotiation,
    })
}

async fn relay(mut peer: Upgrade, port: u16, path: &str, connected: &AtomicBool) -> Option<()> {
    let mut pre_approval_byte = [0u8; 1];

    let (mut upstream, response, head) = tokio::select! {
        biased;
        _ = peer.socket.read(&mut pre_approval_byte) => return None,
        result = upstream_upgrade(port, path, &peer.key, &peer.negotiation) => result?,
    };
    connected.store(true, Ordering::Release);
    let (mut local_read, mut local_write) = peer.socket.split();
    let (mut remote_read, mut remote_write) = upstream.split();
    tokio::select! {
        _ = async {
            local_write.write_all(response.as_bytes()).await?;
            local_write.write_all(&head).await?;
            copy(&mut remote_read, &mut local_write).await
        } => {},
        _ = async {
            remote_write.write_all(&peer.head).await?;
            copy(&mut local_read, &mut remote_write).await
        } => {},
    }
    None
}

async fn upstream_upgrade(
    port: u16,
    path: &str,
    key: &str,
    requested: &Negotiation,
) -> Option<(TcpStream, String, Vec<u8>)> {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.ok()?;
    let mut request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n"
    );
    requested.append(&mut request);
    socket.write_all(request.as_bytes()).await.ok()?;
    let (bytes, head) = read_header(&mut socket).await?;
    let mut headers = vec![httparse::EMPTY_HEADER; MAX_HEADER / 4];
    let mut response = Response::new(&mut headers);
    if !matches!(response.parse(&bytes), Ok(Status::Complete(_))) {
        return None;
    }
    let headers = Headers(response.headers);
    let accept = STANDARD.encode(Sha1::digest(format!("{key}{GUID}")));
    if response.code != Some(101)
        || !headers.upgrade(response.version)
        || headers.has("content-length")
        || headers.has("transfer-encoding")
        || headers.one("sec-websocket-accept") != Some(&accept)
    {
        return None;
    }
    let accepted = headers.negotiation()?;
    if !accepted.is_offered_by(requested) {
        return None;
    }
    let mut response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n"
    );
    accepted.append(&mut response);
    Some((socket, response, head))
}

async fn read_header(socket: &mut TcpStream) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    while bytes.len() < MAX_HEADER {
        let start = bytes.len().saturating_sub(3);
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(offset) = bytes[start..].windows(4).position(|s| s == b"\r\n\r\n") {
            let end = start + offset + 4;
            if end > MAX_HEADER {
                return None;
            }
            let head = bytes.split_off(end);
            return Some((bytes, head));
        }
    }
    None
}

struct Headers<'a>(&'a [Header<'a>]);

impl Headers<'_> {
    fn has(&self, name: &str) -> bool {
        self.0
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case(name))
    }

    fn one(&self, name: &str) -> Option<&str> {
        let mut matches = self
            .0
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case(name));
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        std::str::from_utf8(first.value).ok()
    }

    fn upgrade(&self, version: Option<u8>) -> bool {
        version == Some(1)
            && self
                .one("upgrade")
                .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
            && self
                .one("connection")
                .and_then(tokens)
                .is_some_and(|tokens| tokens.iter().any(|v| v.eq_ignore_ascii_case("upgrade")))
    }

    fn negotiation(&self) -> Option<Negotiation> {
        let protocol = self.one("sec-websocket-protocol");
        let extensions = self.one("sec-websocket-extensions");
        if (self.has("sec-websocket-protocol") && protocol.and_then(tokens).is_none())
            || (self.has("sec-websocket-extensions")
                && extensions.and_then(extension_names).is_none())
        {
            return None;
        }
        Some(Negotiation {
            protocol: protocol.map(str::to_owned),
            extensions: extensions.map(str::to_owned),
        })
    }
}

fn tokens(value: &str) -> Option<Vec<&str>> {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A{TOKEN}\z")).expect("valid HTTP token regex"));
    let tokens: Vec<_> = value.split(',').map(str::trim).collect();
    tokens
        .iter()
        .all(|token| PATTERN.is_match(token))
        .then_some(tokens)
}

fn extension_names(value: &str) -> Option<Vec<&str>> {
    static PATTERNS: LazyLock<(Regex, Regex)> = LazyLock::new(|| {
        let extension =
            format!("({TOKEN})(?:[ \\t]*;[ \\t]*{TOKEN}(?:[ \\t]*=[ \\t]*(?:{TOKEN}|{QUOTED}))?)*");
        (
            Regex::new(&format!(r"\A{extension}(?:[ \t]*,[ \t]*{extension})*\z"))
                .expect("valid WebSocket extension list regex"),
            Regex::new(&extension).expect("valid WebSocket extension regex"),
        )
    });
    PATTERNS.0.is_match(value).then(|| {
        PATTERNS
            .1
            .captures_iter(value)
            .filter_map(|m| m.get(1).map(|name| name.as_str()))
            .collect()
    })
}

struct Negotiation {
    protocol: Option<String>,
    extensions: Option<String>,
}

impl Negotiation {
    fn is_offered_by(&self, requested: &Self) -> bool {
        self.protocol.as_deref().is_none_or(|protocol| {
            requested
                .protocol
                .as_deref()
                .and_then(tokens)
                .is_some_and(|values| values.contains(&protocol))
        }) && self.extensions.as_deref().is_none_or(|extensions| {
            let requested = requested
                .extensions
                .as_deref()
                .and_then(extension_names)
                .unwrap_or_default();
            extension_names(extensions).is_some_and(|extensions| {
                extensions
                    .iter()
                    .all(|extension| requested.contains(extension))
            })
        })
    }

    fn append(&self, message: &mut String) {
        if let Some(value) = self.protocol.as_deref() {
            message.push_str("Sec-WebSocket-Protocol: ");
            message.push_str(value);
            message.push_str("\r\n");
        }
        if let Some(value) = self.extensions.as_deref() {
            message.push_str("Sec-WebSocket-Extensions: ");
            message.push_str(value);
            message.push_str("\r\n");
        }
        message.push_str("\r\n");
    }
}

#[cfg(test)]
mod tests;
