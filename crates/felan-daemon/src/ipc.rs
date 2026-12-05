use crate::{
    Error, Result,
    native_ownership::{exists, peer_uid},
    ownership::{DaemonOwnership, PathWatch},
    target::{PathIdentity, ResolvedDaemonTarget, check, pins},
};
use felan_protocol::{DaemonIdentity, JsonLineDecoder, encode_frame, wire};
use nix::{
    fcntl::AT_FDCWD,
    sys::stat::{FchmodatFlags, Mode, fchmodat},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    future::Future,
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd},
    os::unix::fs::{FileTypeExt, MetadataExt},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{UnixListener, UnixSocket, UnixStream},
    sync::oneshot,
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use uuid::Uuid;
const PROBE: Duration = Duration::from_secs(2);
fn validate_socket(t: &ResolvedDaemonTarget) -> Result<PathIdentity> {
    let m = t.endpoint.symlink_metadata()?;
    if !m.file_type().is_socket() || m.uid() != t.uid || m.mode() & 0o077 != 0 {
        return Err(Error::new(
            "unsafe_endpoint",
            "Endpoint must be an owner-only Unix socket, never a symlink or other file.",
        ));
    }
    check(&pins(&t.runtime, Some(t.uid))?)?;
    PathIdentity::read(&t.endpoint)
}
async fn connect_native(t: &ResolvedDaemonTarget, wait: Duration) -> Result<UnixStream> {
    if t.canonical(&t.endpoint)? != t.endpoint {
        return Err(Error::new(
            "unsafe_endpoint",
            "Endpoint must be an owner-only Unix socket, never a symlink or other file.",
        ));
    }
    let timed = || Error::new("unavailable", "Unix connection timed out.");
    timeout(wait, async {
        let s = UnixStream::connect(&t.endpoint).await.map_err(|e| {
            Error::new(
                match e.kind() {
                    io::ErrorKind::ConnectionRefused => "stale_endpoint",
                    io::ErrorKind::NotFound => "unavailable",
                    _ => "native_failure",
                },
                format!(
                    "connect failed (errno {}).",
                    e.raw_os_error().unwrap_or_default()
                ),
            )
        })?;
        loop {
            match peer_uid(&s) {
                Ok(uid) if uid == t.uid => return Ok(s),
                Ok(_) => {
                    return Err(Error::new(
                        "forbidden",
                        "Unix server belongs to another OS account.",
                    ));
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    })
    .await
    .map_err(|_| timed())?
}
pub async fn connect_local_ipc(t: &ResolvedDaemonTarget) -> Result<UnixStream> {
    if t.canonical(&t.runtime)? != t.runtime {
        return Err(Error::new(
            "ownership_lost",
            "A daemon-owned path was replaced or removed. Stop this instance before recovery.",
        ));
    }
    let mut p = pins(&t.runtime, Some(t.uid))?;
    p.push(validate_socket(t)?);
    let s = connect_native(t, PROBE).await?;
    check(&p)?;
    Ok(s)
}
struct BoundPath {
    owner: DaemonOwnership,
    pin: PathIdentity,
    watch: Option<PathWatch>,
}
impl Drop for BoundPath {
    fn drop(&mut self) {
        let remove = self.owner.assert_current().is_ok() && self.pin.check().is_ok();
        drop(self.watch.take());
        if remove {
            let _ = std::fs::remove_file(&self.pin.path);
        }
    }
}
pub struct LocalIpcListener {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}
impl LocalIpcListener {
    pub async fn close(self) {
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
}
type Peers = Arc<Mutex<HashSet<RawFd>>>;

pub struct LocalConnection {
    stream: UnixStream,
    peers: Peers,
}
#[cfg(test)]
impl LocalConnection {
    pub(crate) fn for_test(stream: UnixStream) -> Self {
        Self {
            stream,
            peers: Default::default(),
        }
    }
}
impl AsFd for LocalConnection {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}
impl AsyncRead for LocalConnection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}
impl AsyncWrite for LocalConnection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
impl Drop for LocalConnection {
    fn drop(&mut self) {
        self.peers.lock().unwrap().remove(&self.stream.as_raw_fd());
    }
}
async fn bind_owned(owner: &DaemonOwnership) -> Result<(BoundPath, UnixListener)> {
    owner.assert_current()?;
    let t = owner.target();
    if exists(&t.endpoint)? {
        let stale = validate_socket(t)?;
        match connect_native(t, Duration::from_millis(200)).await {
            Ok(_) => {
                return Err(Error::new(
                    "endpoint_live",
                    "A live endpoint exists; never unlink it to force startup.",
                ));
            }
            Err(e) if e.code == "stale_endpoint" => (),
            Err(e) => return Err(e),
        }
        owner.assert_current()?;
        stale.check()?;
        std::fs::remove_file(&t.endpoint)?;
    }
    owner.assert_current()?;
    let socket = UnixSocket::new_stream()?;
    socket.bind(&t.endpoint)?;
    let listener = socket.listen(64)?;
    fchmodat(
        AT_FDCWD,
        &t.endpoint,
        Mode::from_bits_truncate(0o600),
        FchmodatFlags::NoFollowSymlink,
    )?;
    let pin = validate_socket(t)?;
    Ok((
        BoundPath {
            owner: owner.clone(),
            pin,
            watch: None,
        },
        listener,
    ))
}
fn start_listener<F, Fut>(
    mut path: BoundPath,
    listener: UnixListener,
    lookup: impl Fn(&UnixStream) -> Result<u32> + Send + 'static,
    handler: F,
) -> Result<LocalIpcListener>
where
    F: Fn(LocalConnection) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let owner = path.owner.clone();
    path.watch = Some(owner.watch_path(owner.target().endpoint())?);
    let mut lost = owner.subscribe();
    owner.assert_current()?;
    path.pin.check()?;
    let (stop, mut closed) = oneshot::channel();
    let task = tokio::spawn(async move {
        let _path = path;
        let peers: Peers = Arc::default();
        let mut handlers = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = &mut closed => break,
                _ = lost.changed() => break,
                Some(_) = handlers.join_next(), if !handlers.is_empty() => (),
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    if owner.assert_current().is_err() { break; }
                    if lookup(&stream).ok() != Some(owner.target().uid) { continue; }
                    if owner.assert_current().is_err() { break; }
                    {
                        let mut active = peers.lock().unwrap();
                        if active.len() >= 64 { continue; }
                        active.insert(stream.as_raw_fd());
                    }
                    handlers.spawn(handler(LocalConnection { stream, peers: peers.clone() }));
                }
            }
        }
        for &fd in peers.lock().unwrap().iter() {
            let _ = nix::sys::socket::shutdown(fd, nix::sys::socket::Shutdown::Both);
        }
        handlers.shutdown().await;
    });
    Ok(LocalIpcListener { stop, task })
}
pub async fn listen_local_ipc<F, Fut>(
    owner: DaemonOwnership,
    handler: F,
) -> Result<LocalIpcListener>
where
    F: Fn(LocalConnection) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let (path, listener) = bind_owned(&owner).await?;
    start_listener(path, listener, peer_uid, handler)
}
pub fn readiness_response(owner: &DaemonOwnership, version: &str, re: &str) -> Result<Value> {
    owner.assert_current()?;
    Ok(
        json!({"control":1,"re":re,"identity":owner.identity(),"daemonVersion":version,"supportedProtocol":1,"state":"ready","outcome":"accepted"}),
    )
}
async fn one_frame(
    stream: &mut (impl AsyncRead + Unpin),
    owner: Option<&DaemonOwnership>,
) -> Result<Value> {
    let mut decoder = JsonLineDecoder::new();
    let mut buf = vec![0; 16385];
    let mut bytes = 0;
    loop {
        let n = stream
            .read(&mut buf)
            .await
            .map_err(|_| Error::new("unavailable", "Daemon readiness connection failed."))?;
        if n == 0 {
            return Err(Error::new("unavailable", "Daemon closed before readiness."));
        }
        if let Some(o) = owner {
            o.assert_current()?;
        }
        bytes += n;
        let malformed = || {
            Error::new(
                "invalid_readiness",
                "Malformed or oversized daemon readiness response.",
            )
        };
        if bytes > 16384 {
            return Err(malformed());
        }
        let frames = decoder.push(&buf[..n]).map_err(|_| malformed())?;
        if owner.is_none() && frames.len() > 1 {
            return Err(malformed());
        }
        if let Some(v) = frames.into_iter().next() {
            return Ok(v);
        }
    }
}
pub async fn serve_readiness(
    owner: &DaemonOwnership,
    version: &str,
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
) -> Result<()> {
    timeout(PROBE, async {
        let req = wire::parse_control_request(&one_frame(&mut stream, Some(owner)).await?)?;
        if req["op"] != "host.status" {
            return Err(Error::new("forbidden", "readiness is read-only"));
        }
        owner
            .target()
            .assert_identity(&identity(&req["params"]["expected"])?, owner.identity())?;
        let v = readiness_response(owner, version, req["id"].as_str().unwrap())?;
        stream.write_all(&encode_frame(&v)?).await?;
        stream.shutdown().await?;
        Ok(())
    })
    .await
    .map_err(|_| readiness_timeout())?
}
fn identity(v: &Value) -> Result<DaemonIdentity> {
    serde_json::from_value(v.clone()).map_err(|e| Error::new("invalid_readiness", e.to_string()))
}
fn readiness_timeout() -> Error {
    Error::new(
        "readiness_timeout",
        "Daemon did not become ready before the deadline.",
    )
}
pub async fn read_control_frame(
    stream: &mut (impl AsyncRead + Unpin),
    wait: Duration,
) -> Result<Value> {
    timeout(wait, async {
        let v = one_frame(stream, None).await?;
        wire::parse_control_response(&v).map_err(|_| {
            Error::new(
                "invalid_readiness",
                "Malformed or oversized daemon readiness response.",
            )
        })
    })
    .await
    .map_err(|_| readiness_timeout())?
}
pub async fn probe_daemon(
    t: &ResolvedDaemonTarget,
    expected: &DaemonIdentity,
    wait: Duration,
) -> Result<Value> {
    let mut s = connect_local_ipc(t).await?;
    let id = Uuid::new_v4().to_string();
    s.write_all(&encode_frame(
        &json!({"control":1,"id":id,"op":"host.status","params":{"expected":expected}}),
    )?)
    .await?;
    let r = read_control_frame(&mut s, wait).await?;
    t.assert_identity(expected, &identity(&r["identity"])?)?;
    if r["re"] != id
        || r["outcome"] != "accepted"
        || r["state"] != "ready"
        || r["supportedProtocol"] != 1
    {
        return Err(Error::new(
            "invalid_readiness",
            "Daemon is not ready for this protocol.",
        ));
    }
    Ok(r)
}
pub async fn publish_readiness(
    owner: &DaemonOwnership,
    version: &str,
    mut channel: impl AsyncRead + AsyncWrite + Unpin,
    wait: Duration,
) -> Result<()> {
    let frame = encode_frame(&readiness_response(owner, version, "launch")?)?;
    let failed = |_| Error::new("launch_aborted", "Launch channel failed.");
    timeout(wait, async {
        channel.write_all(&frame).await.map_err(failed)?;
        let mut ack = [0; 16];
        match channel.read(&mut ack).await.map_err(failed)? {
            1 if ack[0] == 1 => owner.assert_current(),
            0 => Err(Error::new(
                "launch_aborted",
                "Launcher left before readiness.",
            )),
            _ => Err(Error::new(
                "launch_aborted",
                "Invalid readiness acknowledgement.",
            )),
        }
    })
    .await
    .map_err(|_| Error::new("launch_aborted", "Launcher did not acknowledge readiness."))?
}

#[cfg(test)]
#[path = "../tests/support/ipc_faults.rs"]
mod tests;
