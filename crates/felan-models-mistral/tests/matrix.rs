use felan_models::{Context, Model, StreamFn, StreamOptions};
use felan_models_mistral::{MistralConversations, MistralOptions};
use futures::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::Notify,
};

async fn capture(
    listener: TcpListener,
    fixtures: Vec<Value>,
    interrupt: Arc<Notify>,
) -> Vec<Value> {
    let mut requests = Vec::new();
    for fixture in fixtures {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        let mut fields = line.split_whitespace();
        let method = fields.next().unwrap().to_owned();
        let path = fields.next().unwrap().to_owned();
        let mut headers = json!({});
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            assert_ne!(
                socket.read_until(b'\n', &mut bytes).await.unwrap(),
                0,
                "EOF in request headers"
            );
            if bytes == b"\r\n" {
                break;
            }
            let line: String = bytes.iter().map(|b| char::from(*b)).collect();
            let (name, value) = line.split_once(':').unwrap();
            let name = name.to_ascii_lowercase();
            if !matches!(
                name.as_str(),
                "connection" | "accept-language" | "sec-fetch-mode"
            ) {
                headers[name] = json!(value.trim());
            }
        }
        assert_eq!(headers["host"], listener.local_addr().unwrap().to_string());
        headers["host"] = json!("127.0.0.1:<port>");
        let length = headers["content-length"].as_str().unwrap().parse().unwrap();
        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.unwrap();
        requests.push(json!({"method":method,"path":path,"headers":headers,"body":String::from_utf8(body).unwrap()}));

        if fixture["wait"] == true {
            let _ = socket.read(&mut [0]).await;
            continue;
        }
        let status = fixture["status"].as_u64().unwrap();
        let reason = fixture["reason"].as_str().unwrap_or("Fixture");
        let mime = if status < 300 {
            "text/event-stream"
        } else {
            "text/plain"
        };
        let body = fixture["body"].as_str().unwrap();
        let held = fixture["hold"] == true;
        let interrupted = fixture["interrupt"] == true;
        let mut head = format!(
            "HTTP/1.1 {status} {reason}\r\nconnection: close\r\ncontent-type: {mime}\r\nx-fixture: response\r\n"
        );
        if held {
            head.push_str("transfer-encoding: chunked\r\n");
        } else {
            let length = body.len() + if interrupted { 3 } else { 0 };
            head.push_str(&format!("content-length: {length}\r\n"));
        }
        if let Some(extra) = fixture["headers"].as_object() {
            for (name, value) in extra {
                head.push_str(&format!("{name}: {}\r\n", value.as_str().unwrap()));
            }
        }
        head.push_str("\r\n");
        socket.get_mut().write_all(head.as_bytes()).await.unwrap();
        if held {
            let body = format!("{:x}\r\n{body}\r\n", body.len());
            socket.get_mut().write_all(body.as_bytes()).await.unwrap();
            let _ = socket.read(&mut [0]).await;
        } else {
            for bytes in body.as_bytes().chunks(11) {
                if socket.get_mut().write_all(bytes).await.is_err() {
                    break;
                }
            }
            if interrupted {
                interrupt.notified().await;
            }
            let _ = socket.get_mut().shutdown().await;
        }
    }
    requests
}

fn log(case: &Value, hook: &'static str) -> (Arc<Mutex<Vec<Value>>>, Option<String>) {
    (
        Arc::default(),
        (case["hookError"] == hook).then(|| format!("fixture {hook} error")),
    )
}

fn value<T: Serialize>(item: &T) -> Value {
    felan_json::parse(&felan_json::serialize(item).unwrap()).unwrap()
}

fn time(message: &mut Value) {
    assert!(message["timestamp"].as_i64().is_some_and(|t| t > 0));
    message["timestamp"] = json!(0);
    if let Some(duration) = message.get_mut("durationMs") {
        assert!(duration.is_u64());
        *duration = json!(0);
    }
}

fn compare(actual: &Value, expected: &Value, case: &str, part: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{part} for {case}"
    );
}

async fn replay(case: &Value, client: &reqwest::Client) {
    let name = case["name"].as_str().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = listener.local_addr().unwrap();
    let interrupt = Arc::new(Notify::new());
    let server = tokio::spawn(capture(
        listener,
        case["responses"].as_array().unwrap().clone(),
        interrupt.clone(),
    ));
    let mut model: Model = serde_json::from_value(case["model"].clone()).unwrap();
    assert!(model.base_url.starts_with("http://127.0.0.1"));
    model.base_url = model
        .base_url
        .replacen("http://127.0.0.1", &format!("http://{authority}"), 1);
    assert_eq!(
        url::Url::parse(&model.base_url)
            .unwrap()
            .socket_addrs(|| None)
            .unwrap(),
        [authority]
    );
    let context: Context = serde_json::from_value(case["context"].clone()).unwrap();
    let mut options: StreamOptions = serde_json::from_value(case["options"].clone()).unwrap();
    options.http_client = Some(client.clone());
    let signal = options.signal.clone();
    if case["abort"] == "before" {
        signal.cancel();
    }

    let (payloads, error) = log(case, "payload");
    let out = payloads.clone();
    let replacement = case.get("payloadOverride").cloned();
    options.on_payload = Some(Arc::new(move |v, _| {
        out.lock().unwrap().push(v);
        let result = error.clone().map_or_else(|| Ok(replacement.clone()), Err);
        Box::pin(async { result })
    }));
    let (responses, error) = log(case, "response");
    let out = responses.clone();
    options.on_response = Some(Arc::new(move |status, headers, _| {
        out.lock()
            .unwrap()
            .push(json!({"status":status,"headers":headers}));
        let result = error.clone().map_or(Ok(()), Err);
        Box::pin(async { result })
    }));
    let (chunks, error) = log(case, "chunk");
    let out = chunks.clone();
    let abort_chunk = case["abort"] == "chunk";
    options.on_provider_stream_event = Some(Arc::new(move |v, _| {
        out.lock().unwrap().push(v);
        if abort_chunk {
            signal.cancel();
        }
        interrupt.notify_one();
        let result = error.clone().map_or(Ok(()), Err);
        Box::pin(async { result })
    }));

    let result = if case["full"] == true {
        Ok(MistralConversations.stream_full(
            &model,
            &context,
            options,
            MistralOptions {
                prompt_mode: case["options"]["promptMode"].as_str().map(str::to_owned),
                reasoning_effort: case["options"]["reasoningEffort"]
                    .as_str()
                    .map(str::to_owned),
            },
        ))
    } else {
        MistralConversations.stream(&model, &context, options)
    };
    if let Some(thrown) = case["thrown"].as_str() {
        assert_eq!(
            result.err().as_deref(),
            Some(thrown),
            "synchronous error for {name}"
        );
    } else {
        let mut stream = result.unwrap();
        let events: Vec<_> = (&mut stream).collect().await;
        let expected = case["events"].as_array().unwrap();
        assert_eq!(
            events.len(),
            expected.len(),
            "number of events for {name}: {events:?}"
        );
        for (i, (actual, expected)) in events.iter().zip(expected).enumerate() {
            let mut actual = value(actual);
            let key = match actual["type"].as_str() {
                Some("done") => "message",
                Some("error") => "error",
                _ => "partial",
            };
            time(&mut actual[key]);
            compare(&actual, expected, name, &format!("event {i}"));
        }
        let mut final_message = value(&stream.result().await.unwrap());
        time(&mut final_message);
        compare(&final_message, &case["final"], name, "result");
    }
    let actual = server.await.unwrap();
    let mut expected = case["requests"].clone();
    normalize_identity(&mut expected, &case["options"]["identity"]);
    assert_eq!(
        json!(actual),
        expected,
        "method, URL, headers or wire bytes for {name}"
    );
    compare(
        &json!(*payloads.lock().unwrap()),
        &case["payloads"],
        name,
        "payload hook",
    );
    compare(
        &json!(*responses.lock().unwrap()),
        &case["responsesSeen"],
        name,
        "response hook",
    );
    compare(
        &json!(*chunks.lock().unwrap()),
        &case["chunks"],
        name,
        "provider chunk hook",
    );
}

fn normalize_identity(requests: &mut Value, identity: &Value) {
    if !identity["userAgent"].is_null() {
        return;
    }
    let recorded = felan_json::parse(include_str!("platform.json")).unwrap();
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "ia32",
        other => other,
    };
    for request in requests.as_array_mut().unwrap() {
        if let Some(agent) = request["headers"]["user-agent"].as_str() {
            request["headers"]["user-agent"] = json!(agent.replace(
                &format!(
                    "({}; node/v22.23.4; {})",
                    recorded["platform"].as_str().unwrap(),
                    recorded["arch"].as_str().unwrap()
                ),
                &format!("({platform}; node/v22.23.4; {arch})"),
            ));
        }
    }
}

#[tokio::test]
async fn pi_matrix() {
    let client = felan_tls::http_client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut counts = (0, 0, 0);
    for line in include_str!("matrix.jsonl").lines() {
        let case = felan_json::parse(line).unwrap();
        tokio::time::timeout(Duration::from_secs(30), replay(&case, &client))
            .await
            .unwrap_or_else(|_| panic!("{} timed out", case["name"]));
        counts.0 += 1;
        counts.1 += case["requests"].as_array().unwrap().len();
        counts.2 += case["events"].as_array().unwrap().len();
    }
    assert!(counts.0 >= 200);
    println!(
        "{} cases, {} requests, {} events match Pi",
        counts.0, counts.1, counts.2
    );
}
