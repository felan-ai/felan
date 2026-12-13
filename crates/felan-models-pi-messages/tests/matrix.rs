use felan_models::{Context, Model, StreamFn, StreamOptions};
use felan_models_pi_messages::{PiMessages, PiMessagesOptions};
use futures::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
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
        let method = fields.next().unwrap();
        let path = fields.next().unwrap();
        let mut headers = BTreeMap::new();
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
            let line: String = bytes.iter().copied().map(char::from).collect();
            let (name, value) = line.split_once(':').unwrap();
            let name = name.to_ascii_lowercase();
            if !matches!(
                name.as_str(),
                "connection" | "accept-language" | "sec-fetch-mode"
            ) {
                headers.insert(name, value.trim().to_owned());
            }
        }
        assert_eq!(headers["host"], listener.local_addr().unwrap().to_string());
        headers.insert("host".into(), "127.0.0.1:<port>".into());
        let length = headers["content-length"].parse().unwrap();
        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.unwrap();
        requests.push(json!({"method":method, "path":path, "headers":headers, "body":String::from_utf8(body).unwrap()}));

        let status = fixture["status"].as_u64().unwrap();
        let reason = fixture["reason"].as_str().unwrap_or("Fixture");
        let mime = if status < 300 {
            "text/event-stream"
        } else {
            "text/plain"
        };
        let body = fixture["body"].as_str().unwrap();
        let hold = fixture["hold"] == true;
        let interrupted = fixture["interrupt"] == true;
        let mut head = format!(
            "HTTP/1.1 {status} {reason}\r\nconnection: close\r\ncontent-type: {mime}\r\nx-fixture: response\r\n"
        );
        if hold {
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
        if hold {
            let chunk = format!("{:x}\r\n{body}\r\n", body.len());
            socket.get_mut().write_all(chunk.as_bytes()).await.unwrap();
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

fn normalize(message: &mut Value, origin: &str) {
    assert!(message["timestamp"].as_i64().is_some_and(|t| t > 0));
    message["timestamp"] = json!(0);
    if let Some(duration) = message.get_mut("durationMs") {
        assert!(duration.is_u64());
        *duration = json!(0);
    }
    if let Some(diagnostics) = message["diagnostics"].as_array() {
        assert!(!diagnostics.is_empty());
        for diag in message["diagnostics"].as_array_mut().unwrap() {
            assert!(diag["timestamp"].as_i64().is_some_and(|t| t > 0));
            diag["timestamp"] = json!(0);
            if diag["type"] == "pi_messages_response_failure" {
                assert!(
                    diag["details"]["timestampMs"]
                        .as_i64()
                        .is_some_and(|t| t > 0)
                );
                diag["details"]["timestampMs"] = json!(0);
                let suffix = diag["details"]["url"]
                    .as_str()
                    .unwrap()
                    .strip_prefix(origin)
                    .unwrap();
                assert!(suffix.starts_with('/'));
                diag["details"]["url"] = json!(format!("http://127.0.0.1:<port>{suffix}"));
            }
        }
    }
}

fn normalize_identity(requests: &mut Value) {
    let recorded = felan_json::parse(include_str!("platform.json")).unwrap();
    let os = match std::env::consts::OS {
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
    let recorded = format!(
        "({}; node/v22.23.4; {})",
        recorded["platform"].as_str().unwrap(),
        recorded["arch"].as_str().unwrap()
    );
    for request in requests.as_array_mut().unwrap() {
        if let Some(agent) = request["headers"]["user-agent"]
            .as_str()
            .filter(|a| a.starts_with("pi/"))
        {
            request["headers"]["user-agent"] =
                json!(agent.replace(&recorded, &format!("({os}; node/v22.23.4; {arch})")));
        }
    }
}

fn compare(actual: &Value, expected: &Value, name: &str, part: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{part} for {name}"
    );
}

fn shared_error_order(expected: &mut Value) {
    let map = expected.as_object_mut().unwrap();
    if let Some(error) = map.shift_remove("errorMessage") {
        let duration = map.shift_remove("durationMs");
        map.insert("errorMessage".into(), error);
        if let Some(duration) = duration {
            map.insert("durationMs".into(), duration);
        }
    }
}

fn compare_event(actual: &Value, expected: &Value, name: &str, i: usize) -> bool {
    let mut projected = expected.clone();
    if projected["type"] == "error" {
        shared_error_order(&mut projected["error"]);
    }
    if let Some(index) = projected["contentIndex"].as_u64() {
        let fields: &[(&str, &str)] = match projected["type"].as_str() {
            Some("text_end") => &[("contentSignature", "textSignature")],
            Some("thinking_end") => &[
                ("contentSignature", "thinkingSignature"),
                ("redacted", "redacted"),
            ],
            Some("toolcall_start") => &[("id", "id"), ("toolName", "name")],
            _ => &[],
        };
        for (outer, inner) in fields {
            if let Some(value) = projected.as_object_mut().unwrap().shift_remove(*outer) {
                compare(
                    &actual["partial"]["content"][index as usize][*inner],
                    &value,
                    name,
                    outer,
                );
            }
        }
    }
    compare(actual, &projected, name, &format!("event {i}"));
    felan_json::to_string(&projected) == felan_json::to_string(expected)
}

async fn replay(case: &Value, client: &reqwest::Client) -> (usize, bool) {
    let name = case["name"].as_str().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = listener.local_addr().unwrap();
    let origin = format!("http://{authority}");
    let interrupt = Arc::new(Notify::new());
    let server = tokio::spawn(capture(
        listener,
        case["responses"].as_array().unwrap().clone(),
        interrupt.clone(),
    ));
    let mut model: Model = serde_json::from_value(case["model"].clone()).unwrap();
    model.base_url = model.base_url.replacen("http://127.0.0.1", &origin, 1);
    if let Ok(url) = url::Url::parse(&format!(
        "{}/messages",
        model.base_url.trim_end_matches('/')
    )) {
        assert_eq!(url.origin().ascii_serialization(), origin);
    }
    let context: Context = serde_json::from_value(case["context"].clone()).unwrap();
    let mut options: StreamOptions = serde_json::from_value(case["options"].clone()).unwrap();
    if name == "basic" {
        options.http_client = Some(client.clone());
    }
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
    let abort_delta = case["abort"] == "delta";
    options.on_provider_stream_event = Some(Arc::new(move |v, _| {
        if abort_delta && v["type"] == "text_delta" {
            signal.cancel();
        }
        out.lock().unwrap().push(v);
        interrupt.notify_one();
        let result = error.clone().map_or(Ok(()), Err);
        Box::pin(async { result })
    }));

    let mut stream = if case["full"] == true || case["options"]["debug"] == true {
        PiMessages.stream_full(
            &model,
            &context,
            options,
            PiMessagesOptions {
                debug: case["options"]["debug"] == true,
            },
        )
    } else {
        PiMessages.stream(&model, &context, options).unwrap()
    };
    let events: Vec<_> = (&mut stream).collect().await;
    let expected = case["events"].as_array().unwrap();
    let (expected, unrepresentable) = if name == "unknown provider event is not representable" {
        let (skipped, rest): (Vec<_>, Vec<_>) =
            expected.iter().partition(|e| e["type"] == "future_event");
        assert_eq!(skipped.len(), 1);
        (rest, 1)
    } else {
        (expected.iter().collect(), 0)
    };
    assert_eq!(
        events.len(),
        expected.len(),
        "number of events for {name}: {events:?}"
    );
    let mut different = unrepresentable;
    for (i, (actual, expected)) in events.iter().zip(expected).enumerate() {
        let mut actual = value(actual);
        let key = match actual["type"].as_str().unwrap() {
            "done" => "message",
            "error" => "error",
            _ => "partial",
        };
        normalize(&mut actual[key], &origin);
        different += usize::from(!compare_event(&actual, expected, name, i));
    }
    let mut final_message = value(&stream.result().await.unwrap());
    normalize(&mut final_message, &origin);
    let mut final_expected = case["final"].clone();
    if matches!(
        final_expected["stopReason"].as_str(),
        Some("error" | "aborted")
    ) {
        shared_error_order(&mut final_expected);
    }
    compare(&final_message, &final_expected, name, "result");

    let actual = server.await.unwrap();
    let mut expected = case["requests"].clone();
    normalize_identity(&mut expected);
    compare(
        &json!(actual),
        &expected,
        name,
        "method, URL, headers or wire bytes",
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
    (
        different,
        felan_json::to_string(&final_expected) == felan_json::to_string(&case["final"]),
    )
}

fn cases() -> impl Iterator<Item = Value> {
    include_str!("matrix.jsonl")
        .lines()
        .chain(include_str!("system-patch.jsonl").lines())
        .map(|line| felan_json::parse(line).unwrap())
}

#[tokio::test]
async fn pi_matrix() {
    let client = felan_tls::http_client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let (mut cases_total, mut cases_exact, mut requests, mut events_total, mut events_exact) =
        (0, 0, 0, 0, 0);
    for case in cases() {
        let name = case["name"].as_str().unwrap();
        let (different, final_exact) =
            tokio::time::timeout(Duration::from_secs(30), replay(&case, &client))
                .await
                .unwrap_or_else(|_| panic!("{name} timed out"));
        let exact = different == 0 && final_exact;
        if !exact {
            println!(
                "Declared difference: {name}, {different} non-identical events, final exact: {final_exact}"
            );
        }
        cases_total += 1;
        cases_exact += usize::from(exact);
        requests += case["requests"].as_array().unwrap().len();
        let events = case["events"].as_array().unwrap().len();
        events_total += events;
        events_exact += events - different;
    }
    assert!(cases_total > 300);
    println!(
        "{cases_exact}/{cases_total} exact cases, {requests} exact requests, {events_exact}/{events_total} exact events"
    );
}

#[test]
fn checked_in_catalog_has_a_recording_for_each_model_and_declared_thinking_level() {
    let catalog = felan_json::parse(include_str!("../../felan-catalog/data/catalog.json")).unwrap();
    let fixtures: BTreeMap<_, _> = cases()
        .filter(|c| c["name"].as_str().unwrap().starts_with("catalog "))
        .map(|case| (case["name"].as_str().unwrap().to_owned(), case))
        .collect();
    let mut count = 0;
    for source in catalog["providers"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["models"].as_array().unwrap())
        .filter(|m| m["api"] == "pi-messages")
    {
        let id = source["id"].as_str().unwrap();
        let provider = source["provider"].as_str().unwrap();
        let path = url::Url::parse(source["baseUrl"].as_str().unwrap()).unwrap();
        let mut model = source.clone();
        model["baseUrl"] = json!(format!("http://127.0.0.1{}", path.path()));
        let levels = source["thinkingLevelMap"]
            .as_object()
            .into_iter()
            .flat_map(|object| object.keys().map(String::as_str));
        for level in std::iter::once("default").chain(levels) {
            let name = format!("catalog {provider}/{id} {level}");
            let fixture = fixtures
                .get(&name)
                .unwrap_or_else(|| panic!("Missing {name}"));
            assert_eq!(fixture["model"], model, "model for {name}");
            if level == "default" {
                assert!(fixture["options"].get("reasoning").is_none());
            } else {
                assert_eq!(fixture["options"]["reasoning"], level);
            }
            count += 1;
        }
    }
    assert!(count > 0);
    assert_eq!(fixtures.len(), count);
}
