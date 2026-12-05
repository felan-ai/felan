use super::*;
use felan_daemon::provider::ManagedScope;
use felan_extension::services::{ApiTarget, PlatformError, Services as ExtensionServices};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

const KEY: &str = "fixture-platform-key";
const DEADLINE: Duration = Duration::from_secs(10);

fn context(signal: CancellationToken) -> CreateContext {
    CreateContext {
        dependencies: Services::new(),
        options: None,
        signal,
        session: None,
    }
}

async fn configured(base: &str, signal: CancellationToken) -> Arc<dyn FelanPlatform> {
    let instance = PlatformFactory::from_environment(|name| match name {
        "FELAN_API_KEY" => Some(format!("\u{feff} {KEY}\n")),
        "FELAN_API_URL" => Some(format!(" {base} ")),
        "FELAN_DOCS_URL" => Some(format!("{base}/docs")),
        "FELAN_TEAM_SLUG" => Some("  fixture-team ".into()),
        _ => None,
    })
    .create(context(signal))
    .await
    .unwrap();
    let registry = ExtensionServices::default();
    ManagedScope::new(instance.implementations)
        .bind_extension_services(&registry)
        .unwrap();
    registry.get(&FELAN_PLATFORM_SERVICE).unwrap().unwrap()
}

fn request(path: Option<&str>, target: ApiTarget) -> PlatformRequest {
    PlatformRequest {
        method: None,
        target: Some(target),
        path: path.map(str::to_owned),
        query: Default::default(),
        body: None,
    }
}

async fn incoming(listener: &TcpListener) -> (TcpStream, String) {
    timeout(DEADLINE, async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = vec![];
        let mut buf = [0; 1024];
        while !bytes.ends_with(b"\r\n\r\n") {
            let n = socket.read(&mut buf).await.unwrap();
            assert_ne!(n, 0, "socket closed before request headers arrived");
            bytes.extend_from_slice(&buf[..n]);
            assert!(bytes.len() <= 4096);
        }
        (socket, String::from_utf8(bytes).unwrap())
    })
    .await
    .unwrap()
}

async fn reply(socket: &mut TcpStream, headers: &str, body: &[u8]) {
    socket.write_all(headers.as_bytes()).await.unwrap();
    socket.write_all(body).await.unwrap();
}

#[tokio::test]
async fn missing_key_omits_the_platform_service() {
    let instance = PlatformFactory::from_environment(|name| match name {
        "FELAN_API_KEY" => Some("  \u{feff}".into()),
        "FELAN_API_URL" => Some("not an endpoint".into()),
        _ => None,
    })
    .create(context(CancellationToken::new()))
    .await
    .unwrap();
    assert!(instance.implementations.is_empty());
}

#[tokio::test]
async fn binds_typed_platform_and_sends_credentials_only_to_the_api() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let service = configured(
        &format!("http://{}", listener.local_addr().unwrap()),
        CancellationToken::new(),
    )
    .await;
    assert_eq!(service.team_slug(), Some("fixture-team"));
    let server = async {
        let (mut socket, req) = incoming(&listener).await;
        assert!(req.starts_with("GET /api/v1/test HTTP/1.1\r\n"));
        assert!(req.contains(&format!("authorization: Bearer {KEY}\r\n")));
        let body = format!("{{\"echo\":\"{KEY}\"}}");
        reply(&mut socket, &format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()), body.as_bytes()).await;
        let (mut socket, req) = incoming(&listener).await;
        assert!(req.starts_with("GET /docs/llms.txt HTTP/1.1\r\n"));
        assert!(!req.to_ascii_lowercase().contains("authorization:"));
        reply(&mut socket, "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\n", b"docs").await;
    };
    let client = async {
        let api = service
            .execute(request(Some("test"), ApiTarget::Api), None)
            .await
            .unwrap();
        assert!(api.ok);
        assert!(api.text[0].contains("[redacted]"));
        assert!(!api.text[0].contains(KEY));
        let docs = service
            .execute(request(None, ApiTarget::Docs), None)
            .await
            .unwrap();
        assert!(docs.ok);
        assert!(docs.text[0].contains("\"data\":\"docs\""));
    };
    timeout(DEADLINE, async {
        tokio::join!(server, client);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejects_redirects_before_sending_to_the_new_origin() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let service = configured(
        &format!("http://{}", listener.local_addr().unwrap()),
        CancellationToken::new(),
    )
    .await;
    let server = async {
        let (mut socket, _) = incoming(&listener).await;
        reply(&mut socket, &format!("HTTP/1.1 302 Found\r\nLocation: http://{}/new\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", other.local_addr().unwrap()), b"").await;
    };
    let client = async {
        let outcome = tokio::select! {
            biased;
            _ = other.accept() => panic!("the HTTP client followed a redirect"),
            outcome = service.execute(request(Some("test"), ApiTarget::Api), None) => outcome.unwrap(),
        };
        assert!(matches!(outcome.error, Some(PlatformError::NetworkError)));
    };
    timeout(DEADLINE, async {
        tokio::join!(server, client);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stops_reading_chunked_responses_at_the_body_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let service = configured(
        &format!("http://{}", listener.local_addr().unwrap()),
        CancellationToken::new(),
    )
    .await;
    let (done, keep_open) = tokio::sync::oneshot::channel();
    let server = async {
        let (mut socket, _) = incoming(&listener).await;
        let mut body = vec![b' '; 1024 * 1024 + 1];
        body[..2].copy_from_slice(b"{}");
        reply(&mut socket, &format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n", body.len()), &body).await;
        let _ = keep_open.await;
    };
    let client = async {
        let outcome = service
            .execute(request(Some("test"), ApiTarget::Api), None)
            .await
            .unwrap();
        assert!(outcome.ok);
        assert!(outcome.truncated);
        assert!(outcome.text[0].contains("\"responseTruncated\":true"));
        let _ = done.send(());
    };
    timeout(DEADLINE, async {
        tokio::join!(server, client);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn cancels_an_in_flight_response_when_the_provider_scope_closes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let signal = CancellationToken::new();
    let service = configured(
        &format!("http://{}", listener.local_addr().unwrap()),
        signal.clone(),
    )
    .await;
    let (done, keep_open) = tokio::sync::oneshot::channel();
    let server = async {
        let (mut socket, _) = incoming(&listener).await;
        reply(
            &mut socket,
            "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n",
            b"",
        )
        .await;
        signal.cancel();
        let _ = keep_open.await;
    };
    let client = async {
        let outcome = service
            .execute(request(Some("test"), ApiTarget::Api), None)
            .await;
        assert_eq!(outcome.err().as_deref(), Some("This operation was aborted"));
        let _ = done.send(());
    };
    timeout(DEADLINE, async {
        tokio::join!(server, client);
    })
    .await
    .unwrap();
}
