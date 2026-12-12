mod common;

use felan_catalog::discovery::{RefreshInput, Source, refresh};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[tokio::test]
async fn catalog_discovery_matches_pi_over_loopback() {
    replay(include_str!("discovery.json")).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn catalog_discovery_matches_installed_pi_over_loopback() {
    let Some(text) = common::node("tests/discovery.mjs") else {
        return;
    };
    replay(&text).await;
}

async fn replay(text: &str) {
    let data = felan_json::parse(text).unwrap();
    let cases = data["cases"].as_array().unwrap();
    let mut total_requests = 0;
    fn now() -> u64 {
        1_800_000_000_000
    }
    assert_eq!(data["now"], now());
    for case in cases {
        tokio::time::timeout(Duration::from_secs(8), run(case, data["local"].as_u64()))
            .await
            .unwrap_or_else(|_| panic!("timed out: {}", case["name"]));
        total_requests += case["requests"].as_array().unwrap().len();
    }
    eprintln!(
        "checked {} catalog refresh cases and {total_requests} HTTP requests",
        cases.len()
    );

    async fn run(case: &Value, local_generated_at: Option<u64>) {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let replies = case["replies"].as_array().unwrap();
        let requests = case["requests"].as_array().unwrap();
        let input = &case["input"];
        let key = input["credential"]["key"]
            .as_str()
            .or(input["credential"]["access"].as_str());
        let user_agent = requests
            .first()
            .and_then(|r| r["userAgent"].as_str())
            .unwrap_or("fixture");
        let base_url = format!("{origin}/api/v1/");
        let gateway = format!("{origin}/ignored-path/");
        let source = match case["kind"].as_str().unwrap() {
            "remote" => Source::Remote {
                catalog_url: &origin,
                user_agent,
            },
            "openrouter" => Source::OpenRouter {
                catalog_url: &origin,
                user_agent,
                base_url: Some(&base_url),
                key,
            },
            "radius" => Source::Radius {
                gateway: &gateway,
                key,
            },
            _ => panic!("unexpected source"),
        };
        let client = felan_tls::http_client_builder().no_proxy().build().unwrap();
        let refresh = refresh(
            &client,
            source,
            RefreshInput {
                provider: case["id"].as_str().unwrap(),
                baseline: case["baseline"].as_array().unwrap(),
                stored: case.get("stored"),
                local_generated_at,
                force: input["force"] == true,
                now_ms: now,
            },
        );
        let replay = async {
            let mut observed = vec![];
            for reply in replies {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut raw = Vec::new();
                let mut buf = [0; 1024];
                while !raw.ends_with(b"\r\n\r\n") {
                    let n = socket.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&buf[..n]);
                    assert!(raw.len() < 8192);
                }
                let raw = String::from_utf8(raw).unwrap();
                let mut lines = raw.lines();
                let mut request = lines.next().unwrap().split_ascii_whitespace();
                assert_eq!(request.next(), Some("GET"));
                let mut seen = json!({"path": request.next().unwrap()});
                for line in lines {
                    if let Some((header, value)) = line.split_once(": ") {
                        match header.to_ascii_lowercase().as_str() {
                            "accept" | "authorization" => {
                                seen[header.to_ascii_lowercase()] = value.into()
                            }
                            "if-none-match" => seen["etag"] = value.into(),
                            "user-agent" if value.starts_with("pi/") => {
                                seen["userAgent"] = value.into()
                            }
                            _ => {}
                        }
                    }
                }
                observed.push(seen);
                let body = reply.get("body").map_or_else(String::new, |v| {
                    v.as_str()
                        .map_or_else(|| felan_json::to_string(v), str::to_owned)
                });
                let mut head = format!(
                    "HTTP/1.1 {} Test\r\nConnection: close\r\nContent-Length: {}\r\n",
                    reply["status"],
                    body.len()
                );
                if let Some(headers) = reply["headers"].as_object() {
                    for (name, value) in headers {
                        head.push_str(&format!("{name}: {}\r\n", value.as_str().unwrap()));
                    }
                }
                socket
                    .write_all(format!("{head}\r\n{body}").as_bytes())
                    .await
                    .unwrap();
            }
            drop(server);
            observed
        };
        let (actual, observed) = tokio::join!(refresh, replay);
        assert_eq!(&observed, requests, "requests: {}", case["name"]);
        assert_eq!(
            felan_json::to_string(&json!(actual.models)),
            felan_json::to_string(&case["models"]),
            "models: {}",
            case["name"]
        );
        assert_eq!(
            actual.persist.as_ref().map(felan_json::to_string),
            case.get("persist").map(felan_json::to_string),
            "persist: {}",
            case["name"]
        );
        assert_eq!(
            actual
                .error
                .map(|e| e.replace(&origin, "{origin}"))
                .as_deref(),
            case["error"].as_str(),
            "error: {}",
            case["name"]
        );
    }
}
