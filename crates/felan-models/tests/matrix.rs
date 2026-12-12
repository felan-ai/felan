use felan_models::{Context, Model, OpenAiCompletions, StreamFn, StreamOptions};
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
        requests.push(json!({"method":request[0],"path":request[1],"headers":headers,"body":String::from_utf8(body).unwrap()}));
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
    let context: Context = serde_json::from_value(case["context"].clone()).unwrap();
    let mut options: StreamOptions = serde_json::from_value(case["options"].clone()).unwrap();
    let hook_models = case
        .get("hookModels")
        .map(|_| Arc::new(Mutex::new(Vec::new())));
    if hook_models.is_some() {
        let encoded = felan_json::serialize(&model).unwrap();
        assert_eq!(felan_json::parse(&encoded).unwrap(), case["model"]);
    }
    model.base_url = format!("http://{address}/v1");
    let statuses = Arc::new(Mutex::new(Vec::new()));
    let chunks = Arc::new(Mutex::new(Vec::new()));
    let record_model = {
        let hook_models = hook_models.clone();
        let expected = hook_models.as_ref().map(|_| model.clone());
        move |hook: &str, model: &Model| {
            if let Some(log) = &hook_models {
                assert_eq!(Some(model), expected.as_ref());
                log.lock()
                    .unwrap()
                    .push(json!({"hook":hook,"rank":model.rank,"label":model.label}));
            }
        }
    };
    let log = statuses.clone();
    let record_response = record_model.clone();
    options.on_response = Some(Arc::new(move |status, _, model| {
        record_response("response", &model);
        log.lock().unwrap().push(status);
        Box::pin(async { Ok(()) })
    }));
    let log = chunks.clone();
    let record_chunk = record_model.clone();
    options.on_provider_stream_event = Some(Arc::new(move |chunk, model| {
        record_chunk("chunk", &model);
        log.lock().unwrap().push(chunk);
        Box::pin(async { Ok(()) })
    }));
    let payload = case.get("payloadOverride").cloned();
    if payload.is_some() || hook_models.is_some() {
        options.on_payload = Some(Arc::new(move |_, model| {
            record_model("payload", &model);
            let payload = payload.clone();
            Box::pin(async move { Ok(payload) })
        }));
    }
    options
        .env
        .insert("PI_CACHE_RETENTION".into(), "short".into());
    let signal = options.signal.clone();
    if case["abort"] == "before" {
        signal.cancel();
    }
    let mut events = vec![];
    if let Some(body) = case.get("jsonBody") {
        let response = felan_models::post_json_request(
            "fixture",
            &format!("{}/json", model.base_url),
            &model,
            body.clone(),
            &options,
            &[],
        )
        .await
        .unwrap();
        assert_eq!(response, case["jsonResult"]);
    } else {
        let stream = if case["full"] == true {
            Ok(OpenAiCompletions.stream_full(&model, &context, options))
        } else {
            OpenAiCompletions.stream(&model, &context, options)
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
    if let Some(hook_models) = hook_models {
        assert_eq!(
            hook_models.lock().unwrap().as_slice(),
            case["hookModels"].as_array().unwrap().as_slice(),
            "model metadata in hooks for {name}"
        );
    }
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
    for case in fixtures.as_array().unwrap() {
        tokio::time::timeout(Duration::from_secs(30), replay(case))
            .await
            .unwrap_or_else(|_| panic!("{} timed out", case["name"]));
    }
}

#[test]
fn pi_usage() {
    let rows = felan_json::parse(include_str!("pi-usage.json")).unwrap();
    let matrix = felan_json::parse(include_str!("matrix.json")).unwrap();
    let model: Model = serde_json::from_value(matrix[0]["model"].clone()).unwrap();
    for r in rows.as_array().unwrap() {
        let out = felan_models::parse_pi_usage(&r["raw"], &model);
        assert_eq!(
            felan_json::parse(&felan_json::serialize(&out).unwrap()).unwrap(),
            r["result"]
        );
    }
}
