use super::*;
use reqwest::Client;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

#[test]
fn proxy_environment_has_precedence_and_no_proxy_matches_ports() {
    let settings = HttpSettings::new(
        &json!({"httpProxy":"http://127.0.0.1:8081"}),
        |key| match key {
            "http_proxy" => Some("http://127.0.0.1:8082".into()),
            "HTTP_PROXY" => Some("http://127.0.0.1:8083".into()),
            "no_proxy" => Some("127.0.0.1:8170 *.example.test, [::1]:8170".into()),
            "NO_PROXY" => Some("*".into()),
            _ => None,
        },
    );
    let selects = |url| {
        settings
            .proxies
            .select(&Url::parse(url).unwrap())
            .and_then(Url::port)
    };
    assert_eq!(selects("http://127.0.0.1:8171"), Some(8082));
    assert_eq!(selects("https://127.0.0.1:8171"), Some(8081));
    assert_eq!(selects("http://127.0.0.1:8170"), None);
    assert_eq!(selects("http://[::1]:8170"), None);
    assert_eq!(selects("http://sub.example.test."), None);
    assert_eq!(selects("http://example.test"), Some(8082));
}

#[test]
fn changing_normalized_http_settings_requires_restart() {
    let settings = HttpSettings::new(&json!({"httpIdleTimeoutMs":" 0x100 "}), |_| None);
    assert!(
        settings
            .check(&json!({"httpIdleTimeoutMs":256}))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        settings
            .check(&json!({"httpIdleTimeoutMs":"disabled"}))
            .unwrap_err()
            .message,
        "HTTP idle timeout configuration changed; restart the daemon to apply it"
    );
    assert_eq!(
        settings
            .check(&json!({"httpIdleTimeoutMs":256, "httpProxy":"http://127.0.0.1:9090"}))
            .unwrap_err()
            .message,
        "HTTP proxy configuration changed; restart the daemon to apply it"
    );
    let warnings = settings
        .check(&json!({"httpIdleTimeoutMs":256, "httpProxy":"file:///tmp/fixture"}))
        .unwrap();
    assert_eq!(
        warnings,
        ["settings.json.httpProxy must be an HTTP(S) URL; ignoring it."]
    );
}

async fn ready_body(client: Client, listener: &TcpListener) -> (reqwest::Response, TcpStream) {
    let addr = listener.local_addr().unwrap();
    let request = client.get(format!("http://{addr}")).send();
    let peer = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            header.push(socket.read_u8().await.unwrap());
        }
        socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 20\r\n\r\ndata: ok\n\n").await.unwrap();
        socket
    };
    let (response, socket) = tokio::join!(request, peer);
    (response.unwrap(), socket)
}

#[tokio::test]
async fn idle_timeout_applies_after_the_first_stream_chunk() {
    let settings = HttpSettings::new(&json!({"httpIdleTimeoutMs":1000}), |_| None);
    let client = settings
        .configure(felan_tls::http_client_builder())
        .build()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    timeout(Duration::from_secs(10), async {
        let (mut response, _peer) = ready_body(client, &listener).await;
        assert_eq!(response.chunk().await.unwrap().unwrap(), "data: ok\n\n");
        let error = response.chunk().await.unwrap_err();
        assert!(error.is_timeout(), "{error}");
    })
    .await
    .expect("stalled body was not timed out");
}
