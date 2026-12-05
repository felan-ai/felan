use felan_models::{Context, Model, StreamFn, StreamOptions};
use felan_models_anthropic::AnthropicMessages;
use futures::StreamExt;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};

const TOKEN_HEADERS: &[&str] = &[
    "anthropic-beta",
    "authorization",
    "content-type",
    "user-agent",
    "x-api-key",
];
const MESSAGE_HEADERS: &[&str] = &[
    "anthropic-beta",
    "anthropic-version",
    "anthropic-workspace-id",
    "authorization",
    "content-type",
    "x-api-key",
    "x-app",
];

async fn capture(listener: TcpListener, case: &Value) -> (Vec<Value>, Vec<Value>) {
    let mut token_requests = Vec::new();
    let mut message_requests = Vec::new();
    let limit =
        case["tokens"].as_array().unwrap().len() + case["messages"].as_array().unwrap().len();
    for _ in 0..limit {
        let mut socket = BufReader::new(listener.accept().await.unwrap().0);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        let mut request = line.split_whitespace();
        let method = request.next().unwrap();
        let path = request.next().unwrap();
        let (names, requests, responses) = match path {
            "/proxy/v1/oauth/token" => (TOKEN_HEADERS, &mut token_requests, &case["tokens"]),
            "/proxy/v1/messages?beta=true" => {
                (MESSAGE_HEADERS, &mut message_requests, &case["messages"])
            }
            _ => panic!("unexpected path: {path}"),
        };
        let mut headers = serde_json::Map::new();
        let mut length = None;
        loop {
            let mut line = String::new();
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (key, value) = line.split_once(':').unwrap();
            if key.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse::<usize>().unwrap());
            } else if key.eq_ignore_ascii_case("host") {
                assert_eq!(value.trim(), listener.local_addr().unwrap().to_string());
            } else if names.iter().any(|name| key.eq_ignore_ascii_case(name)) {
                headers.insert(key.to_ascii_lowercase(), json!(value.trim()));
            }
        }
        headers.sort_keys();
        let mut body = vec![0; length.unwrap()];
        socket.read_exact(&mut body).await.unwrap();
        let response = &responses[requests.len()];
        requests.push(json!({"method": method, "path": path, "headers": headers, "body": String::from_utf8(body).unwrap()}));
        let body = response["body"].as_str().unwrap();
        let mut head = format!(
            "HTTP/1.1 {} Fixture\r\nConnection: close\r\nContent-Length: {}\r\n",
            response["status"],
            body.len()
        );
        for (name, value) in response["headers"].as_object().unwrap() {
            head.push_str(&format!("{name}: {}\r\n", value.as_str().unwrap()));
        }
        head.push_str("\r\n");
        socket.write_all(head.as_bytes()).await.unwrap();
        socket.write_all(body.as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
    }
    (token_requests, message_requests)
}

fn normalize(value: &mut Value, file: &Path) {
    assert!(value["timestamp"].as_i64().is_some_and(|t| t > 0));
    value["timestamp"] = json!(0);
    if let Some(d) = value.get_mut("durationMs") {
        assert!(d.is_u64());
        *d = json!(0);
    }
    if let Some(error) = value["errorMessage"].as_str() {
        value["errorMessage"] = json!(error.replace(&file.to_string_lossy()[..], "<identity>"));
    }
}

async fn replay(case: Value, listener: TcpListener, file: &Path) {
    let server = {
        let case = case.clone();
        tokio::spawn(async move { capture(listener, &case).await })
    };
    struct AbortOnDrop(tokio::task::AbortHandle);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _capture = AbortOnDrop(server.abort_handle());
    let name = case["name"].as_str().unwrap();
    let context: Context = serde_json::from_value(case["context"].clone()).unwrap();
    let adapter = AnthropicMessages::default();
    tokio::fs::write(file, " \nprojected-assertion\n")
        .await
        .unwrap();
    for (index, turn) in case["turns"].as_array().unwrap().iter().enumerate() {
        if let Some(identity) = turn["identity"].as_str() {
            tokio::fs::write(file, identity).await.unwrap();
        }
        let mut model: Model = serde_json::from_value(case["model"].clone()).unwrap();
        if let Some(provider) = turn["provider"].as_str() {
            model.provider = provider.to_owned();
        }
        let mut options: StreamOptions = serde_json::from_value(turn.clone()).unwrap();
        options.cache_retention = Some("none".into());
        options.env =
            serde_json::from_value(turn.get("env").unwrap_or(&case["env"]).clone()).unwrap();
        assert_eq!(options.env["ANTHROPIC_IDENTITY_TOKEN_FILE"], "<identity>");
        options.env.insert(
            "ANTHROPIC_IDENTITY_TOKEN_FILE".into(),
            file.to_str().unwrap().into(),
        );
        let stream = adapter.stream(&model, &context, options);
        if let Some(thrown) = turn["thrown"].as_str() {
            assert_eq!(
                stream.err().as_deref(),
                Some(thrown),
                "{name}, turn {index}"
            );
            continue;
        }
        let mut stream = stream.unwrap_or_else(|e| panic!("{name}, turn {index}: {e}"));
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let mut event = felan_json::parse(&felan_json::serialize(&event).unwrap()).unwrap();
            let key = match event["type"].as_str() {
                Some("done") => "message",
                Some("error") => "error",
                _ => "partial",
            };
            normalize(&mut event[key], file);
            events.push(event);
        }
        let mut result =
            felan_json::parse(&felan_json::serialize(&stream.result().await.unwrap()).unwrap())
                .unwrap();
        normalize(&mut result, file);
        assert_eq!(result, turn["final"], "{name}, turn {index}, final message");
        assert_eq!(
            json!(events),
            turn["events"],
            "{name}, turn {index}, events"
        );
    }
    let (tokens, messages) = server.await.unwrap();
    assert_eq!(
        json!(tokens),
        case["tokenRequests"],
        "{name}, token requests"
    );
    assert_eq!(
        json!(messages),
        case["messageRequests"],
        "{name}, Messages requests"
    );
}

#[tokio::test]
async fn pi_federation() {
    let cases = felan_json::parse(include_str!("federation.json")).unwrap();
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let path =
        std::env::temp_dir().join(format!("felan-federation-{:032x}", rand::random::<u128>()));
    std::fs::create_dir(&path).unwrap();
    let dir = Scratch(path);
    for (index, case) in cases.as_array().unwrap().iter().enumerate() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut replay_case = case.clone();
        let base = case["model"]["baseUrl"].as_str().unwrap();
        replay_case["model"]["baseUrl"] =
            json!(format!("http://{}{base}", listener.local_addr().unwrap()));
        timeout(
            Duration::from_secs(10),
            replay(replay_case, listener, &dir.0.join(index.to_string())),
        )
        .await
        .unwrap_or_else(|_| panic!("timeout in {}", case["name"]));
    }
}
