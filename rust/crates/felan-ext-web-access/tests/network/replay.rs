use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use felan_runtime::CancellationToken;
use reqwest::header::{HeaderName, HeaderValue};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};

use super::*;
use crate::http::{
    EndpointTransport, combined_signal, read_json_response, read_response_bytes, read_response_text,
};
use crate::providers::{ProviderRequest, ProviderTransport};

const HEADERS: [&str; 8] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "x-api-key",
    "x-subscription-token",
    "chatgpt-account-id",
    "cf-access-secret",
    "accept",
];

fn cases() -> Value {
    felan_json::parse(include_str!("cases.json")).unwrap()
}

fn recorded() -> Value {
    felan_json::parse(include_str!("recorded.json")).unwrap()
}

fn capture(result: Result<impl serde::Serialize, String>) -> Value {
    match result {
        Ok(value) => json!({"ok": value}),
        Err(error) => json!({"error": error}),
    }
}

fn compare(actual: Value, expected: &Value, label: &str) {
    assert_eq!(
        felan_json::to_string(&actual),
        felan_json::to_string(expected),
        "{label}"
    );
}

#[tokio::test]
async fn matches_original_url_and_policy_cases() {
    let cases = cases();
    let expected = recorded();
    let canonical = cases["canonical"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| canonical_url_key(case.as_str().unwrap()))
        .collect::<Vec<_>>();
    compare(json!(canonical), &expected["canonical"], "canonical keys");
    for (index, config) in cases["settings"].as_array().unwrap().iter().enumerate() {
        let expected = &expected["settings"][index];
        match ssrf_settings(config) {
            Ok(settings) => {
                assert_eq!(
                    settings.allow_ranges.len(),
                    expected["ok"]["allowRanges"].as_array().unwrap().len()
                );
                compare(
                    json!(settings.allow_domains),
                    &expected["ok"]["domainPolicy"]["allow"],
                    "allow",
                );
                compare(
                    json!(settings.deny_domains),
                    &expected["ok"]["domainPolicy"]["deny"],
                    "deny",
                );
            }
            Err(error) => compare(json!({"error": error}), expected, "settings error"),
        }
    }
    for (index, case) in cases["validation"].as_array().unwrap().iter().enumerate() {
        let input = case["url"].as_str().unwrap();
        let settings = ssrf_settings(&case["config"]).unwrap();
        let signal = combined_signal(None, 30_000);
        let lookups = RefCell::new(Vec::new());
        let result = async {
            let url = parse_url(input)?;
            resolve_remote_url(&url, &settings, &signal, |host, port| {
                lookups.borrow_mut().push(host);
                if let Some(error) = case["lookupError"].as_str() {
                    return std::future::ready(Err(io::Error::other(error)));
                }
                let addresses = case["answers"]
                    .as_array()
                    .expect("unexpected fixture DNS lookup")
                    .iter()
                    .map(|ip| SocketAddr::new(ip.as_str().unwrap().parse().unwrap(), port))
                    .collect();
                std::future::ready(Ok(addresses))
            })
            .await?;
            Ok(url.to_string())
        }
        .await;
        let mut actual = capture(result);
        actual["lookups"] = json!(lookups.into_inner());
        compare(actual, &expected["validation"][index], input);
    }
}

#[tokio::test]
async fn pins_every_hop_and_matches_original_redirects() {
    let cases = cases();
    let expected = recorded();
    let fixture = Fixture::start().await;
    for (index, case) in cases["requests"].as_array().unwrap().iter().enumerate() {
        let method = case["method"].as_str().unwrap_or("GET").parse().unwrap();
        let body = matches!(method, Method::POST | Method::PUT).then(|| "fixture body".to_owned());
        let mut headers = HeaderMap::new();
        for name in HEADERS {
            headers.insert(
                HeaderName::from_static(name),
                format!("fixture-{name}").parse().unwrap(),
            );
        }
        headers.insert(
            reqwest::header::HOST,
            HeaderValue::from_static("untrusted.test"),
        );
        let request = RemoteRequest {
            method,
            headers,
            body,
            allow_cross_origin_redirects: !case["sameOriginOnly"].as_bool().unwrap_or_default(),
        };
        let config = json!({"ssrf":{"allowRanges":["127.0.0.1"]}});
        let mut settings = ssrf_settings(&config).unwrap();
        if let Some(domains) = case["domains"].as_array() {
            settings.allow_domains = domains
                .iter()
                .map(|value| value.as_str().unwrap().into())
                .collect();
        }
        let url = fixture.url("fetch.test.", case["path"].as_str().unwrap());
        let signal = combined_signal(None, 30_000);
        let lookups = RefCell::new(Vec::new());
        let result = async {
            let response = fetch_with_lookup(&url, request, &settings, &signal, |host, port| {
                let addr = match host.as_str() {
                    "fetch.test" | "redirect.test" => Ipv4Addr::LOCALHOST,
                    "private.test" => Ipv4Addr::new(127, 0, 0, 2),
                    _ => return std::future::ready(Err(io::Error::other("unexpected lookup"))),
                };
                lookups.borrow_mut().push(host);
                std::future::ready(Ok(vec![SocketAddr::new(addr.into(), port)]))
            })
            .await
            .map_err(|error| fixture.normalize(&error))?;
            let status = response.status().as_u16();
            let url = fixture.normalize(response.url().as_str());
            let text = read_response_text(response, 100, &signal).await?;
            Ok(json!({"status": status, "url": url, "text": text}))
        }
        .await;
        let mut actual = capture(result);
        actual["lookups"] = json!(lookups.into_inner());
        actual["requests"] = json!(fixture.take_requests());
        compare(
            actual,
            &expected["transport"][index],
            case["name"].as_str().unwrap(),
        );
    }
}

#[tokio::test]
async fn matches_original_bounded_body_readers() {
    let cases = cases();
    let expected = recorded();
    let fixture = Fixture::start().await;
    let settings = endpoint_ssrf_settings(&fixture_config()).unwrap();
    for (index, case) in cases["bodies"].as_array().unwrap().iter().enumerate() {
        let signal = combined_signal(None, 30_000);
        let response = fetch_remote_url(
            &fixture.url("127.0.0.1", case["path"].as_str().unwrap()),
            RemoteRequest::default(),
            &settings,
            &signal,
        )
        .await
        .unwrap();
        let limit = case["limit"].as_u64().unwrap() as usize;
        let result = match case["type"].as_str().unwrap() {
            "bytes" => capture(read_response_bytes(response, limit, &signal).await),
            "json" => capture(read_json_response(response, limit, "Fixture", &signal).await),
            "text" => capture(read_response_text(response, limit, &signal).await),
            name => panic!("unknown response type: {name}"),
        };
        compare(
            result,
            &expected["bodies"][index],
            case["name"].as_str().unwrap(),
        );
    }
}

#[tokio::test]
async fn endpoint_transport_applies_endpoint_only_policy_and_request_limits() {
    let fixture = Fixture::start().await;
    let config = fixture_config();
    let token = CancellationToken::new();
    let endpoint = EndpointTransport {
        config: &config,
        signal: &token,
    };
    let request = |path| ProviderRequest {
        url: fixture.url("127.0.0.1", path),
        method: "POST",
        headers: vec![("X-API-Key".into(), "fixture-credential".into())],
        body: Some("fixture payload".into()),
        timeout_ms: 30_000,
        max_response_bytes: 4,
    };
    let response = endpoint.send(request("/echo")).await.unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, "done");
    let request_seen = &fixture.take_requests()[0];
    assert_eq!(request_seen["method"], "POST");
    assert_eq!(request_seen["body"], "fixture payload");
    assert_eq!(request_seen["headers"]["x-api-key"], "fixture-credential");

    let response = endpoint.send(request("/body/overflow")).await.unwrap_err();
    assert_eq!(response, recorded()["bodies"][1]["error"].as_str().unwrap());
    let response = endpoint.send(request("/provider/error")).await.unwrap();
    assert_eq!(response.status, 502);
    assert!(response.body.is_empty());

    fixture.take_requests();
    let error = endpoint
        .send(request("/provider/redirect"))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        format!(
            "Cross-origin redirect blocked: http://127.0.0.1:{} to http://127.0.0.1:1",
            fixture.port
        )
    );
    assert_eq!(fixture.take_requests().len(), 1);

    token.cancel();
    assert!(endpoint.is_cancelled());
    assert_eq!(
        endpoint.send(request("/echo")).await.unwrap_err(),
        recorded()["cancelled"].as_str().unwrap()
    );
    assert!(fixture.take_requests().is_empty());
}

#[tokio::test]
async fn rejects_unpinned_names_and_non_public_ipv6() {
    let resolver = PinnedDns {
        hostname: "pinned.test".into(),
        addresses: vec![SocketAddr::from(([127, 0, 0, 1], 0))],
    };
    assert!(
        resolver
            .resolve("different.test".parse().unwrap())
            .await
            .is_err()
    );
    assert_eq!(
        resolver
            .resolve("pinned.test".parse().unwrap())
            .await
            .unwrap()
            .collect::<Vec<_>>(),
        resolver.addresses
    );
    let signal = combined_signal(None, 30_000);
    let settings = ssrf_settings(&json!({})).unwrap();
    for ip in ["::127.0.0.1", "2001::1", "3fff::1", "fec0::1"] {
        assert!(
            validate_remote_url(&format!("http://[{ip}]/"), &settings, &signal)
                .await
                .unwrap_err()
                .starts_with("Blocked internal address")
        );
    }
}

#[tokio::test(start_paused = true)]
async fn deadline_and_cancellation_stop_pending_dns() {
    let expected = recorded();
    let token = CancellationToken::new();
    let settings = ssrf_settings(&json!({})).unwrap();
    let url = parse_url("http://pending.test").unwrap();
    let signal = combined_signal(None, 1);
    let error = resolve_remote_url(&url, &settings, &signal, |_, _| std::future::pending())
        .await
        .unwrap_err();
    assert_eq!(error, expected["timedOut"].as_str().unwrap());

    let started = Notify::new();
    let signal = combined_signal(Some(&token), 30_000);
    let (result, ()) = tokio::join!(
        resolve_remote_url(&url, &settings, &signal, |_, _| {
            started.notify_one();
            std::future::pending()
        }),
        async {
            started.notified().await;
            token.cancel();
        },
    );
    assert_eq!(result.unwrap_err(), expected["cancelled"].as_str().unwrap());
}

#[tokio::test]
async fn cancellation_interrupts_pending_headers_and_body() {
    let fixture = Fixture::start().await;
    let expected = recorded();
    let settings = endpoint_ssrf_settings(&fixture_config()).unwrap();
    let token = CancellationToken::new();
    let signal = combined_signal(Some(&token), 30_000);
    let url = fixture.url("127.0.0.1", "/pending-headers");
    let (result, ()) = tokio::join!(
        fetch_remote_url(&url, RemoteRequest::default(), &settings, &signal),
        async {
            signal.run(fixture.seen.notified()).await.unwrap();
            token.cancel();
        },
    );
    assert_eq!(result.unwrap_err(), expected["cancelled"].as_str().unwrap());

    let token = CancellationToken::new();
    let signal = combined_signal(Some(&token), 30_000);
    let url = fixture.url("127.0.0.1", "/pending-body");
    let response = fetch_remote_url(&url, RemoteRequest::default(), &settings, &signal)
        .await
        .unwrap();
    let (result, ()) = tokio::join!(read_response_bytes(response, 10, &signal), async {
        tokio::task::yield_now().await;
        token.cancel();
    },);
    assert_eq!(result.unwrap_err(), expected["cancelled"].as_str().unwrap());
}

fn fixture_config() -> Value {
    json!({"ssrf":{"allowRanges":["127.0.0.1"]},"fetchContent":{"domainPolicy":{"deny":["127.0.0.1"]}}})
}

struct Fixture {
    port: u16,
    requests: Arc<Mutex<Vec<Value>>>,
    seen: Arc<Notify>,
    server: JoinHandle<()>,
}

impl Fixture {
    async fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::new(Notify::new());
        let server_requests = Arc::clone(&requests);
        let server_seen = Arc::clone(&seen);
        let gzip = recorded()["gzip"]
            .as_array()
            .unwrap()
            .iter()
            .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
            .collect::<Arc<[_]>>();
        let server = tokio::spawn(async move {
            let mut active = JoinSet::new();
            loop {
                tokio::select! {
                    connection = listener.accept() => {
                        let (socket, addr) = connection.unwrap();
                        assert!(addr.ip().is_loopback());
                        let requests = Arc::clone(&server_requests);
                        let seen = Arc::clone(&server_seen);
                        let gzip = Arc::clone(&gzip);
                        active.spawn(async move { serve(socket, port, &requests, &seen, &gzip).await });
                    }
                    joined = active.join_next(), if !active.is_empty() => {
                        if let Some(result) = joined { result.unwrap().unwrap(); }
                    }
                }
            }
        });
        Self {
            port,
            requests,
            seen,
            server,
        }
    }

    fn url(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{path}", self.port)
    }

    fn normalize(&self, s: &str) -> String {
        s.replace(&format!(":{}", self.port), ":PORT")
    }

    fn take_requests(&self) -> Vec<Value> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn serve(
    socket: TcpStream,
    port: u16,
    requests: &Mutex<Vec<Value>>,
    seen: &Notify,
    gzip: &[u8],
) -> io::Result<()> {
    let mut socket = BufReader::new(socket);
    let mut request_line = String::new();
    socket.read_line(&mut request_line).await?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap();
    let path = parts.next().unwrap();
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        if socket.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    let mut body = vec![
        0;
        headers
            .get("content-length")
            .map_or(0, |s| s.parse().unwrap())
    ];
    socket.read_exact(&mut body).await?;
    let recorded_headers = HEADERS
        .into_iter()
        .map(|name| (name.into(), json!(headers.get(name))))
        .collect::<serde_json::Map<_, _>>();
    requests.lock().unwrap().push(json!({
        "host": headers["host"].replace(&format!(":{port}"), ":PORT"),
        "path": path,
        "method": method,
        "body": String::from_utf8(body).unwrap(),
        "headers": recorded_headers,
    }));
    seen.notify_one();

    if path == "/pending-headers" {
        return socket.read_to_end(&mut Vec::new()).await.map(|_| ());
    }
    if path == "/pending-body" {
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\na")
            .await?;
        return socket.read_to_end(&mut Vec::new()).await.map(|_| ());
    }
    if let Some(code) = path.strip_prefix("/redirect/") {
        return socket.write_all(format!("HTTP/1.1 {code} Redirect\r\nLocation: http://redirect.test:{port}/echo#fragment\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await;
    }
    if matches!(path, "/body/exact" | "/body/overflow") {
        let chunks: &[u8] = if path == "/body/exact" {
            b"2\r\n\x01\x02\r\n2\r\n\x03\x04\r\n0\r\n\r\n"
        } else {
            b"3\r\n\x01\x02\x03\r\n2\r\n\x04\x05\r\n0\r\n\r\n"
        };
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            )
            .await?;
        return socket.write_all(chunks).await;
    }
    let (status, extra, body): (&str, String, &[u8]) = match path {
        "/same" => ("302", "Location: /echo\r\n".into(), b""),
        "/private" => (
            "302",
            format!("Location: http://private.test:{port}/echo\r\n"),
            b"",
        ),
        "/loop" => ("302", "Location: /loop\r\n".into(), b""),
        "/bad-location" => ("302", "Location: http://[\r\n".into(), b""),
        "/not-redirect" => ("300", "Location: /echo\r\n".into(), b""),
        "/no-location" => ("302", String::new(), b""),
        "/body/gzip" => ("200", "Content-Encoding: gzip\r\n".into(), gzip),
        "/body/lossy" => ("200", String::new(), b"\xef\xbb\xbfa\xff"),
        "/body/json" => ("200", String::new(), b"\xef\xbb\xbf{\"pass\":true}"),
        "/body/invalid-json" => ("200", String::new(), b"{"),
        "/provider/error" => ("502", String::new(), b"body exceeds cap"),
        "/provider/redirect" => ("302", "Location: http://127.0.0.1:1/echo\r\n".into(), b""),
        _ => ("200", String::new(), b"done"),
    };
    socket.write_all(format!("HTTP/1.1 {status} Fixture\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await?;
    if method != "HEAD" {
        socket.write_all(body).await?;
    }
    Ok(())
}
