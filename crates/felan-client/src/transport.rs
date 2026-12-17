use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use felan_protocol::{JsonLineDecoder, limits};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
    task::JoinHandle,
};

use crate::{Error, ResolvedDaemonTarget, Result};

pub trait Connection: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Connection for T {}

pub type ConnectFuture = Pin<Box<dyn Future<Output = Result<Box<dyn Connection>>> + Send>>;
pub type Connector = Arc<dyn Fn(&ResolvedDaemonTarget) -> ConnectFuture + Send + Sync>;

pub fn local_connector() -> Connector {
    Arc::new(|target| {
        let target = target.clone();
        Box::pin(async move { local_connection(&target).await })
    })
}

#[cfg(unix)]
async fn local_connection(target: &ResolvedDaemonTarget) -> Result<Box<dyn Connection>> {
    use crate::target::unix::{Pin, pin_directories, private_directory};
    use std::{
        io::ErrorKind,
        os::unix::fs::{FileTypeExt, MetadataExt},
    };
    use tokio::net::UnixStream;
    for pin in &target.pins {
        pin.check()?;
    }
    let mut pins = pin_directories(target.runtime_dir(), target.uid)?;
    private_directory(&target.runtime_dir().symlink_metadata()?, target.uid)?;
    let metadata = target.endpoint().symlink_metadata()?;
    if !metadata.file_type().is_socket()
        || metadata.uid() != target.uid
        || metadata.mode() & 0o077 != 0
    {
        return Err(Error::new(
            "unsafe_endpoint",
            "Endpoint must be an owner-only Unix socket, never a symlink or other file.",
        ));
    }
    pins.push(Pin::new(target.endpoint(), &metadata));
    let socket = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        UnixStream::connect(target.endpoint()),
    )
    .await
    .map_err(|_| Error::new("unavailable", "Unix connection timed out."))?
    .map_err(|e| {
        Error::new(
            match e.kind() {
                ErrorKind::ConnectionRefused => "stale_endpoint",
                ErrorKind::NotFound => "unavailable",
                _ => "native_failure",
            },
            format!(
                "connect failed (errno {}).",
                e.raw_os_error().unwrap_or_default()
            ),
        )
    })?;
    verify_peer_uid(
        socket.peer_cred().map(|credentials| credentials.uid()),
        target.uid,
    )?;
    for pin in pins.iter().chain(&target.pins) {
        pin.check()?;
    }
    Ok(Box::new(socket))
}

#[cfg(unix)]
fn verify_peer_uid(peer_uid: std::io::Result<u32>, uid: u32) -> Result<()> {
    let peer_uid = peer_uid.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotConnected {
            Error::new("transport_lost", error.to_string())
        } else {
            Error::from(error)
        }
    })?;
    if peer_uid != uid {
        return Err(Error::new(
            "forbidden",
            "Unix server belongs to another OS account.",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
async fn local_connection(_: &ResolvedDaemonTarget) -> Result<Box<dyn Connection>> {
    Err(crate::error::platform_blocked())
}

pub(crate) struct FrameReader<R> {
    reader: R,
    decoder: JsonLineDecoder,
    frames: VecDeque<Value>,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self {
            reader,
            decoder: JsonLineDecoder::new(),
            frames: VecDeque::new(),
        }
    }

    pub(crate) async fn next(&mut self) -> Result<Value> {
        let mut bytes = [0; 8192];
        loop {
            if let Some(frame) = self.frames.pop_front() {
                return Ok(frame);
            }
            let len = self
                .reader
                .read(&mut bytes)
                .await
                .map_err(|e| Error::new("transport_lost", e.to_string()))?;
            if len == 0 {
                return Err(Error::new("transport_lost", "Transport is closed"));
            }
            self.frames = self
                .decoder
                .push(&bytes[..len])
                .map_err(|e| Error::new("invalid_frame", e.message))?
                .into();
        }
    }
}

pub(crate) struct Transport {
    send: mpsc::UnboundedSender<Arc<[u8]>>,
    bytes: Arc<AtomicUsize>,
    pub(crate) incoming: mpsc::Receiver<Result<Value>>,
    reader: JoinHandle<()>,
    writer: JoinHandle<()>,
}

impl Transport {
    pub(crate) fn new(socket: Box<dyn Connection>) -> Self {
        let (reader, mut writer) = tokio::io::split(socket);
        let mut frame_reader = FrameReader::new(reader);
        let (in_tx, incoming) = mpsc::channel(16);
        let errors = in_tx.clone();
        let reader = tokio::spawn(async move {
            loop {
                let result = frame_reader.next().await;
                let failed = result.is_err();
                if in_tx.send(result).await.is_err() || failed {
                    break;
                }
            }
        });
        let (send, mut out_rx) = mpsc::unbounded_channel::<Arc<[u8]>>();
        let bytes = Arc::new(AtomicUsize::new(0));
        let writer_bytes = bytes.clone();
        let writer = tokio::spawn(async move {
            while let Some(frame) = out_rx.recv().await {
                let result = writer.write_all(&frame).await;
                writer_bytes.fetch_sub(frame.len(), Ordering::Relaxed);
                if let Err(e) = result {
                    let _ = errors
                        .send(Err(Error::new("transport_lost", e.to_string())))
                        .await;
                    break;
                }
            }
        });
        Self {
            send,
            bytes,
            incoming,
            reader,
            writer,
        }
    }

    pub(crate) fn send(&self, frame: Arc<[u8]>) -> Result<()> {
        if self.send.is_closed() {
            return Err(Error::new("transport_lost", "Transport is closed"));
        }
        let len = frame.len();
        if self.bytes.load(Ordering::Relaxed) + len > limits::UNSENT_BYTES {
            return Err(Error::new("overflow", "Transport output limit exceeded"));
        }
        self.bytes.fetch_add(len, Ordering::Relaxed);
        if self.send.send(frame).is_err() {
            self.bytes.fetch_sub(len, Ordering::Relaxed);
            return Err(Error::new("transport_lost", "Transport is closed"));
        }
        Ok(())
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.reader.abort();
        self.writer.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn a_disconnected_credentials_query_is_transport_loss() {
        let error =
            verify_peer_uid(Err(std::io::ErrorKind::NotConnected.into()), 1000).unwrap_err();
        assert_eq!(error.code, "transport_lost");
    }

    #[cfg(unix)]
    #[test]
    fn peer_verification_preserves_other_errors_and_rejects_another_user() {
        for kind in [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::InvalidInput,
            std::io::ErrorKind::Other,
        ] {
            let error = || std::io::Error::from(kind);
            assert_eq!(
                verify_peer_uid(Err(error()), 1000).unwrap_err(),
                Error::from(error())
            );
        }
        assert_eq!(
            verify_peer_uid(Ok(1001), 1000).unwrap_err().code,
            "forbidden"
        );
        verify_peer_uid(Ok(1000), 1000).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_peer_closed_before_credentials_is_transport_loss() {
        use std::{
            fs,
            os::unix::{
                fs::PermissionsExt,
                net::{UnixListener, UnixStream},
            },
        };

        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let listener = UnixListener::bind(root.path().join("socket")).unwrap();
        let socket = UnixStream::connect(root.path().join("socket")).unwrap();
        let (peer, _) = listener.accept().unwrap();
        socket.set_nonblocking(true).unwrap();
        let socket = tokio::net::UnixStream::from_std(socket).unwrap();
        let uid = nix::unistd::getuid().as_raw();
        verify_peer_uid(socket.peer_cred().map(|credentials| credentials.uid()), uid).unwrap();
        drop(peer);
        let error = verify_peer_uid(socket.peer_cred().map(|credentials| credentials.uid()), uid)
            .unwrap_err();
        assert_eq!(error.code, "transport_lost");
    }

    #[tokio::test]
    async fn split_unicode_and_multiple_frames() {
        let (mut wire, socket) = tokio::io::duplex(128);
        let mut reader = FrameReader::new(socket);
        let text = "{\"text\":\"😀\"}\n".as_bytes();
        wire.write_all(&text[..11]).await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::ZERO, reader.next())
                .await
                .is_err()
        );
        wire.write_all(&text[11..]).await.unwrap();
        wire.write_all(b"{\"id\":1}\n{\"id\":2}\n").await.unwrap();
        assert_eq!(reader.next().await.unwrap(), json!({"text": "😀"}));
        assert_eq!(reader.next().await.unwrap(), json!({"id": 1}));
        assert_eq!(reader.next().await.unwrap(), json!({"id": 2}));
    }

    #[tokio::test]
    async fn closes_for_six_malformed_frames() {
        let deep = format!("{}0{}\n", "{\"x\":".repeat(34), "}".repeat(34));
        for bytes in [
            b"{no}\n".as_slice(),
            b"\xc0\xaf\n",
            b"[]\n",
            b"{\"__proto__\":{}}\n",
            b"{\"x\":1e999}\n",
            deep.as_bytes(),
        ] {
            let (mut wire, socket) = tokio::io::duplex(512);
            let mut transport = Transport::new(Box::new(socket));
            wire.write_all(bytes).await.unwrap();
            wire.shutdown().await.unwrap();
            assert_eq!(
                transport.incoming.recv().await.unwrap().unwrap_err().code,
                "invalid_frame"
            );
        }
    }

    #[tokio::test]
    async fn partial_tail_is_connection_loss() {
        let (mut wire, socket) = tokio::io::duplex(128);
        let mut reader = FrameReader::new(socket);
        wire.write_all(b"{\"complete\":true}\n{\"partial\":")
            .await
            .unwrap();
        wire.shutdown().await.unwrap();
        assert_eq!(reader.next().await.unwrap(), json!({"complete": true}));
        assert_eq!(reader.next().await.unwrap_err().code, "transport_lost");
    }

    #[tokio::test]
    async fn refuses_output_above_limit() {
        let (_wire, socket) = tokio::io::duplex(16);
        let transport = Transport::new(Box::new(socket));
        transport
            .bytes
            .store(limits::UNSENT_BYTES, Ordering::Relaxed);
        let error = transport.send(Arc::from(&b"{}\n"[..])).unwrap_err();
        assert_eq!(error.code, "overflow");
        assert_eq!(error.message, "Transport output limit exceeded");
    }
}
