use base64::{Engine, engine::general_purpose::STANDARD};
use felan_models::{Context, Model, StopReason, StreamFn, StreamOptions};
use felan_models_responses::{OpenAiResponses, ResponsesOptions};
use futures::StreamExt;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

async fn capture(listener: TcpListener, responses: Vec<Value>) -> Vec<Value> {
    let mut requests = vec![];
    for response in responses {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        let request: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
        let mut headers = json!({});
        loop {
            line.clear();
            socket.read_line(&mut line).await.unwrap();
            if line == "\r\n" {
                break;
            }
            let (k, v) = line.split_once(':').unwrap();
            headers[k.to_ascii_lowercase()] = json!(v.trim());
        }
        let mut body = vec![0; headers["content-length"].as_str().unwrap().parse().unwrap()];
        socket.read_exact(&mut body).await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(headers["host"], addr.to_string());
        headers["host"] = json!("127.0.0.1:<port>");
        requests.push(json!({"method":request[0],"path":request[1],"headers":headers,"body":STANDARD.encode(body)}));
        let body = response["body"].as_str().unwrap();
        let status = response["status"].as_u64().unwrap();
        let mut head = format!(
            "HTTP/1.1 {status} Script\r\nConnection: close\r\nContent-Type: {}\r\n",
            if status == 200 {
                "text/event-stream"
            } else {
                "text/plain"
            }
        );
        if response["hold"] != true {
            head.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        if let Some(h) = response["headers"].as_object() {
            for (k, v) in h {
                head.push_str(&format!("{k}: {}\r\n", v.as_str().unwrap()));
            }
        }
        head.push_str("\r\n");
        socket.get_mut().write_all(head.as_bytes()).await.unwrap();
        if response["hold"] == true {
            socket.get_mut().write_all(body.as_bytes()).await.unwrap();
            let mut b = [0];
            let _ = socket.read(&mut b).await;
        } else {
            for bytes in body.as_bytes().chunks(11) {
                socket.get_mut().write_all(bytes).await.unwrap();
            }
            socket.get_mut().shutdown().await.unwrap();
        }
    }
    requests
}
fn normalize(m: &mut Value) {
    assert!(m["timestamp"].as_i64().is_some_and(|t| t > 0));
    m["timestamp"] = json!(0);
    if let Some(elapsed) = m.get_mut("durationMs") {
        assert!(elapsed.is_u64());
        *elapsed = json!(0)
    }
}
async fn replay(case: &Value) {
    let name = case["name"].as_str().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(capture(
        listener,
        case["responses"].as_array().unwrap().clone(),
    ));
    let mut model: Model = serde_json::from_value(case["model"].clone()).unwrap();
    model.base_url = format!("http://{address}/v1");
    let context: Context = serde_json::from_value(case["context"].clone()).unwrap();
    let mut options: ResponsesOptions = serde_json::from_value(case["options"].clone()).unwrap();
    options.http_client = Some(reqwest::Client::builder().no_proxy().build().unwrap());
    options
        .env
        .insert("AZURE_OPENAI_BASE_URL".into(), model.base_url.clone());
    options
        .env
        .entry("AZURE_OPENAI_API_VERSION".into())
        .or_insert_with(|| "v1".into());
    options
        .env
        .entry("AZURE_OPENAI_DEPLOYMENT_NAME_MAP".into())
        .or_insert_with(|| "other=ignored".into());
    let statuses = Arc::new(Mutex::new(Vec::new()));
    let chunks = Arc::new(Mutex::new(Vec::new()));
    let log = statuses.clone();
    options.on_response = Some(Arc::new(move |status, _, _| {
        log.lock().unwrap().push(status);
        Box::pin(async { Ok(()) })
    }));
    let log = chunks.clone();
    options.on_provider_stream_event = Some(Arc::new(move |chunk, _| {
        log.lock().unwrap().push(chunk);
        Box::pin(async { Ok(()) })
    }));
    if let Some(payload) = case.get("payloadOverride") {
        let payload = payload.clone();
        options.on_payload = Some(Arc::new(move |_, _| {
            let payload = payload.clone();
            Box::pin(async move { Ok(Some(payload)) })
        }));
    }
    options
        .env
        .entry("PI_CACHE_RETENTION".into())
        .or_insert_with(|| "short".into());
    let signal = options.signal.clone();
    if case["abort"] == "before" {
        signal.cancel();
    }
    let mut events = vec![];
    {
        let adapter = OpenAiResponses::default();
        let stream = if case["full"] == true {
            Ok(adapter.stream_full(&model, &context, options))
        } else {
            adapter.stream_with_options(&model, &context, options)
        };
        if let Some(expected) = case["thrown"].as_str() {
            assert_eq!(stream.err().as_deref(), Some(expected));
        } else {
            let mut stream = stream.unwrap();
            while let Some(e) = stream.next().await {
                let mut e = felan_json::parse(&felan_json::serialize(&e).unwrap()).unwrap();
                if case["abort"] == e["type"] {
                    signal.cancel();
                }
                let key = match e["type"].as_str() {
                    Some("done") => "message",
                    Some("error") => "error",
                    _ => "partial",
                };
                normalize(&mut e[key]);
                events.push(e);
            }
            let mut final_message =
                felan_json::parse(&felan_json::serialize(&stream.result().await.unwrap()).unwrap())
                    .unwrap();
            normalize(&mut final_message);
            assert_eq!(final_message, case["final"], "final message for {name}");
        }
    }
    let actual = server.await.unwrap();
    let mut expected = case["requests"].clone();
    let fixture_platform = felan_json::parse(include_str!("platform.json")).unwrap();
    for req in expected.as_array_mut().unwrap() {
        let h = &mut req["headers"];
        let os = match std::env::consts::OS {
            "linux" => "Linux",
            "windows" => "Windows",
            "macos" => "MacOS",
            s => s,
        };
        let platform = match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            s => s,
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            "x86" => "x32",
            s => s,
        };
        if fixture_platform["platform"] != platform && h.get("x-stainless-os").is_some() {
            h["x-stainless-os"] = os.into();
        }
        if fixture_platform["arch"] != arch && h.get("x-stainless-arch").is_some() {
            h["x-stainless-arch"] = arch.into();
        }
        let agent = h["user-agent"]
            .as_str()
            .unwrap()
            .replace(
                &format!("({}; node/", fixture_platform["platform"].as_str().unwrap()),
                &format!("({platform}; node/"),
            )
            .replace(
                &format!("; {})", fixture_platform["arch"].as_str().unwrap()),
                &format!("; {arch})"),
            );
        h["user-agent"] = agent.into();
    }
    assert_eq!(
        json!(*statuses.lock().unwrap()),
        case["statuses"],
        "response hook for {name}"
    );
    assert_eq!(
        json!(*chunks.lock().unwrap()),
        case["chunks"],
        "chunk hook for {name}"
    );
    assert_eq!(json!(actual), expected, "requests for {name}");
    assert_eq!(
        events.len(),
        case["events"].as_array().unwrap().len(),
        "number of events for {name}"
    );
    for (i, (a, e)) in events
        .iter()
        .zip(case["events"].as_array().unwrap())
        .enumerate()
    {
        assert_eq!(a, e, "event {i} for {name}");
    }
}
#[tokio::test]
async fn pi_matrix() {
    let fixtures = felan_json::parse(include_str!("matrix.json")).unwrap();
    assert!(fixtures.as_array().unwrap().len() >= 60);
    for case in fixtures.as_array().unwrap() {
        tokio::time::timeout(Duration::from_secs(30), replay(case))
            .await
            .unwrap_or_else(|_| panic!("{} timed out", case["name"]));
    }
}

#[tokio::test]
async fn codex_stream_options_reach_the_http_request() {
    let fixtures = felan_json::parse(include_str!("matrix.json")).unwrap();
    let case = fixtures
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "openai-codex-responses:full")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut model: Model = serde_json::from_value(case["model"].clone()).unwrap();
    model.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = tokio::spawn(capture(
        listener,
        case["responses"].as_array().unwrap().clone(),
    ));
    let context = serde_json::from_value(case["context"].clone()).unwrap();
    let mut options: StreamOptions = serde_json::from_value(case["options"].clone()).unwrap();
    options.http_client = Some(reqwest::Client::builder().no_proxy().build().unwrap());
    options.on_headers = Some(Arc::new(|mut headers, model| {
        Box::pin(async move {
            assert_eq!(model.api, "openai-codex-responses");
            assert_eq!(headers["content-encoding"].as_deref(), Some("zstd"));
            assert_eq!(
                headers["chatgpt-account-id"].as_deref(),
                Some("fixture-account")
            );
            headers.insert("originator".into(), None);
            headers.insert("x-request-hook".into(), Some("applied".into()));
            Ok(headers)
        })
    }));
    let events = OpenAiResponses::default()
        .stream(&model, &context, options)
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(30), events.result())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        result.stop_reason,
        StopReason::Stop,
        "{:?}",
        result.error_message
    );
    let requests = server.await.unwrap();
    let request = &requests[0];
    assert_eq!(request["headers"]["x-request-hook"], "applied");
    assert!(request["headers"].get("originator").is_none());
    let encoded = STANDARD.decode(request["body"].as_str().unwrap()).unwrap();
    let body = zstd::stream::decode_all(encoded.as_slice()).unwrap();
    let body = felan_json::parse(std::str::from_utf8(&body).unwrap()).unwrap();
    assert_eq!(body["service_tier"], case["options"]["serviceTier"]);
    assert_eq!(body["text"]["verbosity"], case["options"]["textVerbosity"]);
}

#[test]
#[ignore = "regenerates matrix.json using Pi 1.7.0"]
fn regenerate_reference() {
    for script in ["generate.mjs", "generate-websocket.mjs"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(script);
        match std::process::Command::new("node").arg(path).status() {
            Ok(status) => assert!(status.success(), "Pi recording failed: {status}"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!(
                    "Skipping regeneration: Node is not installed. Rust replay uses checked-in recordings."
                );
                break;
            }
            Err(e) => panic!("Cannot run Node: {e}"),
        }
    }
}
