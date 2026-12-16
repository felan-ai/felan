use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

struct Peer {
    url: Url,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<Vec<Value>>,
}

impl Peer {
    async fn start(status: u64, destination: Option<&Url>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/mcp", listener.local_addr().unwrap())).unwrap();
        let location = destination.map_or_else(String::new, |url| format!("Location: {url}\r\n"));
        let stop = CancellationToken::new();
        let task = tokio::spawn({
            let stop = stop.clone();
            async move {
                let mut requests = Vec::new();
                loop {
                    let (stream, _) = tokio::select! {
                        _ = stop.cancelled() => return requests,
                        result = listener.accept() => result.unwrap(),
                    };
                    let mut io = BufReader::new(stream);
                    let mut line = String::new();
                    io.read_line(&mut line).await.unwrap();
                    let mut start = line.split_whitespace();
                    let method = start.next().unwrap().to_owned();
                    let path = start.next().unwrap().to_owned();
                    let mut headers = HashMap::new();
                    loop {
                        line.clear();
                        assert_ne!(io.read_line(&mut line).await.unwrap(), 0);
                        if line == "\r\n" {
                            break;
                        }
                        let (key, value) = line.trim_end().split_once(':').unwrap();
                        headers.insert(key.to_ascii_lowercase(), value.trim_start().to_owned());
                    }
                    let len = headers
                        .get("content-length")
                        .map_or(0, |value| value.parse().unwrap());
                    let mut body = vec![0; len];
                    io.read_exact(&mut body).await.unwrap();
                    let headers: serde_json::Map<String, Value> = [
                        "accept",
                        "authorization",
                        "content-type",
                        "x-fixture-secret",
                    ]
                    .into_iter()
                    .filter_map(|key| Some((key.into(), json!(headers.get(key)?))))
                    .collect();
                    requests.push(json!({
                        "method": method,
                        "path": path,
                        "headers": headers,
                        "body": String::from_utf8(body).unwrap(),
                    }));
                    io.get_mut()
                        .write_all(format!("HTTP/1.1 {status} Fixture\r\n{location}Connection: close\r\nContent-Length: 0\r\n\r\n").as_bytes())
                        .await
                        .unwrap();
                }
            }
        });
        Self { url, stop, task }
    }

    async fn finish(self) -> Vec<Value> {
        self.stop.cancel();
        self.task.await.unwrap()
    }
}

#[tokio::test]
async fn cross_origin_redirects_do_not_forward_headers_or_bodies() {
    let cases = felan_json::parse(include_str!("../../tests/fixtures/redirects.json")).unwrap();
    for expected in cases.as_array().unwrap() {
        let target = Peer::start(202, None).await;
        let source = Peer::start(expected["status"].as_u64().unwrap(), Some(&target.url)).await;
        assert_ne!(source.url.origin(), target.url.origin());
        let root = tempfile::tempdir().unwrap();
        let oauth = Arc::new(crate::tests::redirect_oauth(root.path()));
        let wire = Wire {
            name: "docs".into(),
            server: ServerConfig {
                url: source.url.to_string(),
                transport: HttpTransport::StreamableHttp,
                request_timeout_ms: Some(5_000),
                oauth: None,
            },
            client: oauth.http().await.unwrap().clone(),
            oauth: oauth.clone(),
            signal: CancellationToken::new(),
            retry_clock: None,
        };
        let sent = &expected["requests"]["source"][0];
        let mut headers = header::HeaderMap::new();
        for (key, value) in sent["headers"].as_object().unwrap() {
            headers.insert(
                header::HeaderName::from_bytes(key.as_bytes()).unwrap(),
                header::HeaderValue::from_str(value.as_str().unwrap()).unwrap(),
            );
        }
        let response = tokio::time::timeout(
            Duration::from_secs(10),
            wire.request(Method::POST, &source.url, &headers, sent["body"].as_str()),
        )
        .await
        .unwrap()
        .unwrap();
        let status = response.status();
        drop(response);
        oauth.close().await;
        let actual = json!({
            "name": expected["name"],
            "status": status.as_u16(),
            "rejected": !status.is_success(),
            "requests": {"source": source.finish().await, "target": target.finish().await},
        });
        assert_eq!(
            felan_json::to_string(&actual),
            felan_json::to_string(expected),
            "{}",
            expected["name"],
        );
    }
}
