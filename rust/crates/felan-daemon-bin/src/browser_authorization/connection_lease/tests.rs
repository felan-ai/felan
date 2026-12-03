use super::*;
use std::{future::Future, io::ErrorKind, time::Duration};

const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
const ACCEPT: &str = "BACScCJPNqyz+UBoqMH89VmURoA=";
const PATH: &str = "/devtools/browser/safe-id_1.2";
static SOCKET_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn wait<T>(operation: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), operation)
        .await
        .expect("fake lease I/O timed out")
}

struct Fake {
    listener: TcpListener,
    port: u16,
}

impl Fake {
    async fn new() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        Self { listener, port }
    }

    fn endpoint(&self) -> Connection {
        Connection {
            port: self.port.into(),
            web_socket_path: PATH.into(),
        }
    }

    async fn lease(&self, parent: &CancellationToken) -> ChromeLease {
        create(self.endpoint(), parent).await.unwrap()
    }

    async fn approval(&self) -> (TcpStream, String) {
        let (mut stream, _) = wait(self.listener.accept()).await.unwrap();
        let (headers, head) = wait(read_header(&mut stream)).await.unwrap();
        assert!(head.is_empty(), "client data passed before approval");
        (stream, String::from_utf8(headers).unwrap())
    }

    fn assert_not_dialed(&self) {
        assert!(futures::FutureExt::now_or_never(self.listener.accept()).is_none());
    }
}

async fn local(lease: &ChromeLease) -> TcpStream {
    wait(TcpStream::connect((
        Ipv4Addr::LOCALHOST,
        lease.connection.port as u16,
    )))
    .await
    .unwrap()
}

fn request(lease: &ChromeLease, extra: &str) -> String {
    format!(
        "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {KEY}\r\n{extra}\r\n",
        lease.connection.web_socket_path, lease.connection.port
    )
}

fn response(extra: &str) -> String {
    format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {ACCEPT}\r\n{extra}\r\n"
    )
}

async fn assert_closed(mut stream: TcpStream) {
    match wait(stream.read(&mut [0u8; 1])).await {
        Ok(0) => {}
        Err(err) if err.kind() == ErrorKind::ConnectionReset => {}
        other => panic!("expected closed connection without data, got {other:?}"),
    }
}

#[tokio::test]
async fn only_an_unpredictable_loopback_listener_before_upgrade() {
    let _guard = SOCKET_TEST.lock().await;
    let fake = Fake::new().await;
    let lease = fake.lease(&CancellationToken::new()).await;
    assert_ne!(lease.connection.port, i64::from(fake.port));
    let secret = lease
        .connection
        .web_socket_path
        .strip_prefix("/felan-browser/")
        .unwrap();
    assert_eq!(secret.len(), 64);
    assert!(
        secret
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert!(!lease.connected());
    assert!(!lease.signal().is_cancelled());
    let idle = local(&lease).await;
    fake.assert_not_dialed();
    wait(lease.close()).await.unwrap();
    assert_closed(idle).await;
    assert!(lease.signal().is_cancelled());
}

#[tokio::test]
async fn rejects_invalid_upgrades_without_consuming_the_slot() {
    let _guard = SOCKET_TEST.lock().await;
    let fake = Fake::new().await;
    let lease = fake.lease(&CancellationToken::new()).await;
    let good = request(&lease, "");
    let path = &lease.connection.web_socket_path;
    let host = format!("Host: 127.0.0.1:{}\r\n", lease.connection.port);
    for (from, to) in [
        (path.as_str(), "/felan-browser/wrong"),
        (" HTTP/1.1", "?extra=1 HTTP/1.1"),
        ("GET /", "GET http://example.invalid/"),
        ("GET ", "POST "),
        ("HTTP/1.1", "HTTP/1.0"),
        ("Version: 13", "Version: 12"),
        ("Sec-WebSocket-Version: 13\r\n", ""),
        ("Version: 13", "Version: 13\r\nSec-WebSocket-Version: 13"),
        (KEY, "not-a-key"),
        (KEY, "MDEyMzQ1Njc4OWFiY2RlZh=="),
        ("Sec-WebSocket-Key: MDEyMzQ1Njc4OWFiY2RlZg==\r\n", ""),
        (
            "\r\n\r\n",
            "\r\nSec-WebSocket-Key: MDEyMzQ1Njc4OWFiY2RlZg==\r\n\r\n",
        ),
        ("Upgrade: websocket", "Upgrade: other"),
        ("Connection: Upgrade", "Connection: close"),
        (&host, ""),
        ("\r\n\r\n", "\r\nOrigin: https://example.invalid\r\n\r\n"),
        ("\r\n\r\n", "\r\noRiGiN:\r\n\r\n"),
        ("\r\n\r\n", "\r\nContent-Length: 1\r\n\r\nx"),
        ("\r\n\r\n", "\r\nTransfer-Encoding: chunked\r\n\r\n"),
        (
            "\r\n\r\n",
            "\r\nSec-WebSocket-Protocol: not a token\r\n\r\n",
        ),
        (
            "\r\n\r\n",
            "\r\nSec-WebSocket-Extensions: extension; bad=\"\r\n\r\n",
        ),
    ] {
        let mut client = local(&lease).await;
        let bad = good.replace(from, to);
        wait(client.write_all(bad.as_bytes())).await.unwrap();
        assert_closed(client).await;
        fake.assert_not_dialed();
        assert!(!lease.signal().is_cancelled());
    }
    let mut valid = local(&lease).await;
    wait(valid.write_all(good.as_bytes())).await.unwrap();
    let (_remote, _) = fake.approval().await;
    wait(lease.close()).await.unwrap();
}

#[tokio::test]
async fn an_invalid_upgrade_does_not_hide_a_client_that_connected_before_it() {
    let _guard = SOCKET_TEST.lock().await;
    let fake = Fake::new().await;
    let lease = fake.lease(&CancellationToken::new()).await;
    let mut valid = local(&lease).await;
    let mut invalid = local(&lease).await;
    let wrong_path = request(&lease, "").replace(
        lease.connection.web_socket_path.as_str(),
        "/felan-browser/wrong",
    );
    wait(invalid.write_all(wrong_path.as_bytes()))
        .await
        .unwrap();
    assert_closed(invalid).await;
    fake.assert_not_dialed();
    wait(valid.write_all(request(&lease, "").as_bytes()))
        .await
        .unwrap();
    let (_remote, _) = fake.approval().await;
    wait(lease.close()).await.unwrap();
}

#[tokio::test]
async fn consumes_once_and_relays_only_safe_headers_and_streams() {
    let _guard = SOCKET_TEST.lock().await;
    let fake = Fake::new().await;
    let lease = fake.lease(&CancellationToken::new()).await;
    let mut client = local(&lease).await;
    let competing = local(&lease).await;
    let extensions = "permessage-deflate; client_max_window_bits, x-example; value=\"a,b\"";
    let offer = request(
        &lease,
        &format!(
            "Cookie: fake-cookie\r\nAuthorization: fake-authorization\r\nX-Private: fake-private-data\r\nSec-WebSocket-Protocol: cdp, other\r\nSec-WebSocket-Extensions: {extensions}\r\n"
        ),
    );
    let local_head = [0x81, 0x80, 0, 0xff, 0, 0x42, 0x13];
    wait(client.write_all(&[offer.as_bytes(), &local_head].concat()))
        .await
        .unwrap();
    let (mut remote, upstream_request) = fake.approval().await;
    assert_closed(competing).await;
    assert_eq!(
        upstream_request,
        format!(
            "GET {PATH} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {KEY}\r\nSec-WebSocket-Protocol: cdp, other\r\nSec-WebSocket-Extensions: {extensions}\r\n\r\n",
            fake.port
        )
    );
    assert!(!lease.connected());
    assert!(!lease.signal().is_cancelled());
    let negotiate = "Sec-WebSocket-Protocol: cdp\r\nSec-WebSocket-Extensions: permessage-deflate; server_no_context_takeover, x-example; value=\"c,d\"\r\n";
    let upstream_response = response(&format!(
        "{negotiate}X-Private: ws://127.0.0.1/private-endpoint\r\nSet-Cookie: fake-private-cookie\r\n"
    ));
    let remote_head = [0xff, 0, 0x81, 0x42, 0x80, 0];
    wait(remote.write_all(&[upstream_response.as_bytes(), &remote_head].concat()))
        .await
        .unwrap();
    let (headers, mut head) = wait(read_header(&mut client)).await.unwrap();
    assert_eq!(String::from_utf8(headers).unwrap(), response(negotiate));
    let have = head.len();
    head.resize(remote_head.len(), 0);
    wait(client.read_exact(&mut head[have..])).await.unwrap();
    assert_eq!(head, remote_head);
    let mut received = [0; 7];
    wait(remote.read_exact(&mut received)).await.unwrap();
    assert_eq!(received, local_head);
    assert!(lease.connected());
    fake.assert_not_dialed();
    let transfer = vec![0x42; 4 * 1024 * 1024];
    let mut actual = vec![0; transfer.len()];
    let (written, read) =
        wait(async { tokio::join!(client.write_all(&transfer), remote.read_exact(&mut actual)) })
            .await;
    written.unwrap();
    read.unwrap();
    assert_eq!(actual, transfer);
    assert!(lease.connected());
    wait(lease.close()).await.unwrap();
}

#[tokio::test]
async fn rejects_upstream_responses_without_forwarding_or_retrying() {
    let _guard = SOCKET_TEST.lock().await;
    let fake = Fake::new().await;
    for bad in [
        "HTTP/1.1 403 Forbidden\r\nContent-Length: 21\r\n\r\nprivate-upstream-data".to_owned(),
        "HTTP/1.1 302 Found\r\nLocation: ws://127.0.0.1/private-upstream\r\nContent-Length: 0\r\n\r\n".to_owned(),
        "not-http private-upstream-data\r\n\r\n".to_owned(),
        response("").replace(&format!("Sec-WebSocket-Accept: {ACCEPT}\r\n"), ""),
        response("").replace(ACCEPT, "private-upstream-data"),
        response(&format!("Sec-WebSocket-Accept: {ACCEPT}\r\n")),
        response("").replace("Upgrade: websocket", "Upgrade: other"),
        response("").replace("Upgrade: websocket\r\n", ""),
        response("").replace("Connection: Upgrade", "Connection: close"),
        response("").replace("HTTP/1.1", "HTTP/1.0"),
        response("Sec-WebSocket-Protocol: private-upstream-data\r\n"),
        response("Sec-WebSocket-Extensions: private-upstream-data\r\n"),
        response("Content-Length: 0\r\n"),
    ] {
        let lease = fake.lease(&CancellationToken::new()).await;
        let mut client = local(&lease).await;
        wait(client.write_all(request(&lease, "").as_bytes())).await.unwrap();
        let (mut remote, _) = fake.approval().await;
        wait(remote.write_all(bad.as_bytes())).await.unwrap();
        wait(lease.signal().cancelled()).await;
        wait(lease.close()).await.unwrap();
        assert_closed(client).await;
        assert_closed(remote).await;
        assert!(!lease.connected());
        fake.assert_not_dialed();
    }
}

#[tokio::test]
async fn revokes_on_cancellation_close_or_either_peer_disconnect() {
    let _guard = SOCKET_TEST.lock().await;
    let fake = Fake::new().await;
    for approved in [false, true] {
        for action in ["parent", "close", "local", "remote", "late data"] {
            let parent = CancellationToken::new();
            let lease = fake.lease(&parent).await;
            let mut client = local(&lease).await;
            wait(client.write_all(request(&lease, "").as_bytes()))
                .await
                .unwrap();
            let (mut remote, _) = fake.approval().await;
            if approved {
                wait(remote.write_all(response("").as_bytes()))
                    .await
                    .unwrap();
                assert!(wait(read_header(&mut client)).await.is_some());
            }
            assert_eq!(lease.connected(), approved);
            match action {
                "parent" => parent.cancel(),
                "close" => {
                    wait(lease.close()).await.unwrap();
                    assert!(!parent.is_cancelled());
                }
                "local" => wait(client.shutdown()).await.unwrap(),
                "remote" => wait(remote.shutdown()).await.unwrap(),
                _ if !approved => {
                    wait(client.write_all(&[0xa7; 1024])).await.unwrap();
                    wait(client.shutdown()).await.unwrap();
                }
                _ => {
                    wait(lease.close()).await.unwrap();
                }
            }
            wait(lease.signal().cancelled()).await;
            let (first, second) = wait(async { tokio::join!(lease.close(), lease.close()) }).await;
            first.unwrap();
            second.unwrap();
            assert!(!lease.connected());
            assert_closed(client).await;
            assert_closed(remote).await;
            fake.assert_not_dialed();
        }
    }
}

#[tokio::test]
async fn rejects_invalid_endpoint_and_pre_cancelled_signal() {
    let _guard = SOCKET_TEST.lock().await;
    let fake = Fake::new().await;
    let signal = CancellationToken::new();
    for path in [
        "",
        "/devtools/browser/",
        "/devtools/browser/.",
        "/devtools/browser/..",
        "/devtools/page/id",
        "/devtools/browser/id/other",
        "/devtools/browser/id?private=value",
        "/devtools/browser/id#private",
        "/devtools/browser/id\r\nX-Private: value",
        "/devtools/browser/%2e%2e",
        "ws://127.0.0.1/devtools/browser/id",
        "//example.invalid/devtools/browser/id",
        &format!("/devtools/browser/{}", "x".repeat(4096)),
    ] {
        let input = Connection {
            port: i64::from(fake.port),
            web_socket_path: path.into(),
        };
        assert_eq!(
            create(input, &signal).await.err().as_deref(),
            Some("Chrome connection is invalid.")
        );
    }
    for port in [-1, 0, 65_536] {
        let input = Connection {
            port,
            web_socket_path: PATH.into(),
        };
        assert_eq!(
            create(input, &signal).await.err().as_deref(),
            Some("Chrome connection is invalid.")
        );
    }
    signal.cancel();
    assert_eq!(
        create(fake.endpoint(), &signal).await.err().as_deref(),
        Some(CANCELLED)
    );
    fake.assert_not_dialed();
}
