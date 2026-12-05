use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::StreamExt;
use serde::de::DeserializeOwned;
use std::{io, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn parse(input: &str) -> Value {
    felan_json::parse(input).unwrap()
}
fn as_type<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}

fn clean_message(msg: &mut Value) {
    if let Some(map) = msg.as_object_mut() {
        map.shift_remove("durationMs");
    }
}

fn normalize_transport(headers: &mut Value, original_os: &str) {
    if let Some(agent) = headers["user-agent"].as_str() {
        let local_os = match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            other => other,
        };
        let agent = agent
            .split(' ')
            .map(|part| {
                if let Some(os) = part.strip_prefix("os/") {
                    assert!(
                        os == local_os || os.starts_with(&format!("{original_os}#")),
                        "Unexpected OS token {os}"
                    );
                    "os/<platform>"
                } else {
                    part
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        headers["user-agent"] = Value::String(agent);
    }
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> io::Result<Value> {
    let mut buffer = vec![];
    let end = loop {
        let read = socket.read_buf(&mut buffer).await?;
        if read == 0 {
            return Err(io::Error::other("empty request"));
        }
        if let Some(end) = buffer.windows(4).position(|s| s == b"\r\n\r\n") {
            break end;
        }
    };
    let head = std::str::from_utf8(&buffer[..end]).unwrap();
    let mut lines = head.split("\r\n");
    let mut head = lines.next().unwrap().split(' ');
    let method = head.next().unwrap().to_owned();
    let path = head.next().unwrap().to_owned();
    assert_eq!(head.next(), Some("HTTP/1.1"));
    let mut headers = serde_json::Map::new();
    for line in lines {
        let (key, value) = line.split_once(':').unwrap();
        assert!(
            headers
                .insert(key.to_ascii_lowercase(), json!(value.trim()))
                .is_none()
        );
    }
    let start = end + 4;
    let len = headers["content-length"]
        .as_str()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    while buffer.len() < start + len {
        if socket.read_buf(&mut buffer).await? == 0 {
            return Err(io::Error::other("incomplete request"));
        }
    }
    assert_eq!(buffer.len(), start + len);
    let body = std::str::from_utf8(&buffer[start..]).unwrap();
    Ok(json!({"method":method,"path":path,"headers":headers,"body":body}))
}

async fn serve(
    listener: TcpListener,
    responses: Value,
    signal: felan_models::CancellationToken,
) -> io::Result<Vec<Value>> {
    let mut requests = Vec::new();
    for script in responses.as_array().unwrap() {
        let (mut socket, peer) = listener.accept().await?;
        assert!(peer.ip().is_loopback());
        requests.push(read_request(&mut socket).await?);
        let status = script["status"].as_u64().unwrap_or(200);
        let content_type = if script["bytes"].is_array() {
            "application/vnd.amazon.eventstream"
        } else {
            "application/json"
        };
        let mut headers = json!({"content-type":content_type,"x-amzn-requestid":"fixture-request","x-gateway":"loopback"});
        if let Some(extra) = script["headers"].as_object() {
            headers.as_object_mut().unwrap().extend(extra.clone());
        }
        let mut head = format!("HTTP/1.1 {status} fixture\r\n");
        for (k, v) in headers.as_object().unwrap() {
            head.push_str(&format!("{k}: {}\r\n", v.as_str().unwrap()));
        }
        head.push_str(
            "connection: keep-alive\r\nkeep-alive: timeout=5\r\ntransfer-encoding: chunked\r\n\r\n",
        );
        socket.write_all(head.as_bytes()).await?;
        let mut chunks = script["bytes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|value| STANDARD.decode(value.as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();
        if let Some(text) = script["body"].as_str() {
            chunks.push(text.as_bytes().to_vec());
        }
        if script["interrupt"] == true {
            chunks.push(vec![0; 4]);
        }
        for chunk in chunks {
            for bytes in chunk.chunks(31) {
                socket
                    .write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
                    .await?;
                socket.write_all(bytes).await?;
                socket.write_all(b"\r\n").await?;
            }
        }
        if script["hold"] == true {
            signal.cancelled().await;
        } else if script["interrupt"] != true && script["disconnect"] != true {
            socket.write_all(b"0\r\n\r\n").await?;
        }
        socket.shutdown().await?;
    }
    Ok(requests)
}

fn canonical(v: Value) -> Value {
    parse(&felan_json::to_string(&v))
}

fn first_diff(actual: &Value, expected: &Value, path: &str) -> Option<String> {
    if actual == expected {
        return None;
    }
    match (actual, expected) {
        (Value::Array(a), Value::Array(e)) if a.len() == e.len() => a
            .iter()
            .zip(e)
            .enumerate()
            .find_map(|(i, (a, e))| first_diff(a, e, &format!("{path}[{i}]"))),
        (Value::Object(a), Value::Object(e)) => a.keys().chain(e.keys()).find_map(|k| {
            let path = format!("{path}.{k}");
            match (a.get(k), e.get(k)) {
                (Some(a), Some(e)) => first_diff(a, e, &path),
                (a, e) => Some(format!("{path}: expected {e:?}, got {a:?}")),
            }
        }),
        (Value::String(a), Value::String(e)) => {
            let index = a
                .bytes()
                .zip(e.bytes())
                .position(|(a, e)| a != e)
                .unwrap_or(a.len().min(e.len()));
            let span = |s: &str| {
                s[s.floor_char_boundary(index.saturating_sub(20))
                    ..s.ceil_char_boundary((index + 70).min(s.len()))]
                    .to_owned()
            };
            Some(format!(
                "{path}, byte {index}: expected {:?}, got {:?}",
                span(e),
                span(a)
            ))
        }
        _ => Some(format!(
            "{path}: expected {}, got {}",
            brief(expected),
            brief(actual)
        )),
    }
}

fn brief(value: &Value) -> String {
    if let Some(array) = value.as_array() {
        return format!("{} entries", array.len());
    }
    let text = felan_json::to_string(value);
    text[..text.floor_char_boundary(text.len().min(160))].to_owned()
}

async fn replay_case(
    adapter: &mut Bedrock,
    meta: &Value,
    case: &Value,
    files: &Path,
) -> Vec<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    adapter.route_port = Some(listener.local_addr().unwrap().port());
    let port = meta["port"].as_u64().unwrap();
    let base_url = format!("http://127.0.0.1:{port}/proxy");
    let mut model = case["model"].clone();
    if model["baseUrl"].is_null() {
        model["baseUrl"] = json!(base_url);
    }
    let model: Model = as_type(&model);
    let context: Context = as_type(&case["context"]);
    let mut options: BedrockOptions = as_type(&case["options"]);
    let mut ambient: IndexMap<String, String> =
        case.get("ambient").map(as_type).unwrap_or_default();
    ambient.insert("HOME".into(), files.display().to_string());
    if case["name"] != "home default profile files" {
        ambient.insert(
            "AWS_CONFIG_FILE".into(),
            files.join("config").display().to_string(),
        );
        let credentials = if case["name"]
            .as_str()
            .unwrap()
            .starts_with("missing credentials")
        {
            "missing"
        } else {
            "credentials"
        };
        ambient.insert(
            "AWS_SHARED_CREDENTIALS_FILE".into(),
            files.join(credentials).display().to_string(),
        );
    }
    ambient
        .entry("AWS_MAX_ATTEMPTS".into())
        .or_insert_with(|| "3".into());
    if case["name"] == "signed" {
        options.credentials = Some(StaticCredentials {
            access_key_id: options
                .common
                .env
                .shift_remove("AWS_ACCESS_KEY_ID")
                .unwrap(),
            secret_access_key: options
                .common
                .env
                .shift_remove("AWS_SECRET_ACCESS_KEY")
                .unwrap(),
            session_token: options.common.env.shift_remove("AWS_SESSION_TOKEN"),
        });
    }
    options.ambient_env = Some(ambient);
    options.common.http_client = Some(http::builder().pool_max_idle_per_host(0).build().unwrap());

    let payloads = Arc::new(Mutex::new(Vec::new()));
    let statuses = Arc::new(Mutex::new(Vec::new()));
    let chunks = Arc::new(Mutex::new(Vec::new()));
    let replacement = case.get("replace").cloned();
    options.common.on_payload = Some(Arc::new({
        let out = payloads.clone();
        move |payload, _| {
            out.lock().unwrap().push(payload);
            let value = replacement.clone();
            Box::pin(async move { Ok(value) })
        }
    }));
    options.common.on_response = Some(Arc::new({
        let out = statuses.clone();
        move |status, headers, _| {
            out.lock()
                .unwrap()
                .push(json!({"status":status,"headers":headers}));
            Box::pin(async { Ok(()) })
        }
    }));
    options.common.on_provider_stream_event = Some(Arc::new({
        let out = chunks.clone();
        move |chunk, _| {
            out.lock().unwrap().push(chunk);
            Box::pin(async { Ok(()) })
        }
    }));
    let signal = options.common.signal.clone();
    if case["abort"] == "before" {
        signal.cancel();
    }
    let mut server = tokio::spawn(serve(listener, case["responses"].clone(), signal.clone()));
    let simple = case["full"] != true;
    let mut stream = if simple {
        adapter.launch(&model, &context, options, true)
    } else {
        adapter.stream_full(&model, &context, options)
    };
    let mut events = Vec::new();
    let timed = tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(event) = stream.next().await {
            let mut value = serde_json::to_value(event).unwrap();
            let key = if value["type"] == "done" {
                "message"
            } else if value["type"] == "error" {
                "error"
            } else {
                "partial"
            };
            clean_message(&mut value[key]);
            if case["abort"] == value["type"] {
                signal.cancel();
            }
            events.push(value);
        }
    })
    .await;
    if timed.is_err() {
        server.abort();
        let _ = server.await;
        return vec!["stream timed out".into()];
    }
    let mut final_message = serde_json::to_value(stream.result().await.unwrap()).unwrap();
    clean_message(&mut final_message);
    let mut findings = Vec::new();
    let actual = match tokio::time::timeout(Duration::from_secs(2), &mut server).await {
        Ok(Ok(Ok(result))) => result,
        error => {
            server.abort();
            findings.push(format!(
                "missing requests: {error:?}; final {}",
                brief(&final_message)
            ));
            vec![]
        }
    };
    let mut actual = json!(actual);
    let mut requests = case["requests"].clone();
    for set in [&mut actual, &mut requests] {
        for value in set.as_array_mut().unwrap() {
            normalize_transport(&mut value["headers"], meta["platform"].as_str().unwrap());
        }
    }
    for (sent, reference) in actual
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(requests.as_array().unwrap())
    {
        if reference["headers"].get("accept").is_none() {
            assert_eq!(
                sent["headers"]
                    .as_object_mut()
                    .unwrap()
                    .shift_remove("accept"),
                Some(json!("*/*"))
            );
        }
    }
    for (key, actual, expected) in [
        ("requests", actual, requests),
        (
            "statuses",
            json!(*statuses.lock().unwrap()),
            case["statuses"].clone(),
        ),
        (
            "chunks",
            json!(*chunks.lock().unwrap()),
            case["chunks"].clone(),
        ),
        ("events", json!(events), case["events"].clone()),
        ("final", final_message, case["final"].clone()),
    ] {
        if let Some(diff) = first_diff(&canonical(actual), &expected, key) {
            findings.push(diff);
        }
    }
    let actual = json!(*payloads.lock().unwrap());
    if felan_json::to_string(&actual) != felan_json::to_string(&case["payloads"]) {
        findings.push(
            first_diff(&canonical(actual), &case["payloads"], "payloads")
                .unwrap_or_else(|| "payload key order".into()),
        );
    }
    findings
}

#[tokio::test]
async fn reference_matrix() {
    let mut matrix = include_str!("../matrix.jsonl").lines().map(parse);
    let meta = matrix.next().unwrap();
    let time = OffsetDateTime::from_unix_timestamp_nanos(
        i128::from(meta["epoch"].as_i64().unwrap()) * 1_000_000,
    )
    .unwrap();
    let invocation = meta["invocation"].as_str().unwrap().to_owned();
    let mut adapter = Bedrock::with_clock(move || time);
    adapter.invocation = Arc::new(move || invocation.clone());
    let files = tempfile::tempdir_in("/tmp").unwrap();
    tokio::fs::create_dir(files.path().join(".aws"))
        .await
        .unwrap();
    for (file, contents) in meta["awsFiles"].as_object().unwrap() {
        tokio::fs::write(files.path().join(file), contents.as_str().unwrap())
            .await
            .unwrap();
        tokio::fs::write(
            files.path().join(".aws").join(file),
            contents.as_str().unwrap(),
        )
        .await
        .unwrap();
    }
    let mut failed = Vec::new();
    let mut counts = [0; 4];
    for case in matrix {
        counts[0] += 1;
        counts[1] += case["requests"].as_array().unwrap().len();
        counts[2] += case["events"].as_array().unwrap().len();
        let findings = replay_case(&mut adapter, &meta, &case, files.path()).await;
        if findings.is_empty() {
            counts[3] += 1;
        } else {
            failed.push(format!("{}: {}", case["name"], findings.join("; ")));
        }
    }
    eprintln!(
        "{}/{} Bedrock cases matched ({} recorded requests and {} events)",
        counts[3], counts[0], counts[1], counts[2]
    );
    assert!(failed.is_empty(), "{}\n{}", failed.len(), failed.join("\n"));
}

#[test]
fn catalog_coverage() {
    fn comparison_fields(model: &Value) -> Value {
        let mut fields = model.clone();
        select(
            &mut fields,
            &[
                "id",
                "name",
                "api",
                "provider",
                "baseUrl",
                "input",
                "cost",
                "maxTokens",
                "contextWindow",
                "reasoning",
                "thinkingLevelMap",
                "compat",
            ],
        );
        if fields["compat"].is_null() {
            fields["compat"] = json!({});
        }
        fields
    }
    fn collect(value: &Value, models: &mut IndexMap<String, Value>) {
        if value["api"] == API
            && let Some(id) = value["id"].as_str()
        {
            models.insert(id.into(), comparison_fields(value));
        } else if let Some(object) = value.as_object() {
            for entry in object.values() {
                collect(entry, models);
            }
        } else if let Some(array) = value.as_array() {
            for entry in array {
                collect(entry, models);
            }
        }
    }
    let mut models = IndexMap::new();
    collect(
        &parse(include_str!("../../../felan-catalog/data/catalog.json")),
        &mut models,
    );
    let recorded: IndexMap<String, Value> = include_str!("../matrix.jsonl")
        .lines()
        .skip(1)
        .map(parse)
        .filter(|case| case["catalog"] == true)
        .map(|case| {
            (
                case["model"]["id"].as_str().unwrap().to_owned(),
                comparison_fields(&case["model"]),
            )
        })
        .collect();
    assert_eq!(recorded.len(), models.len());
    for (id, model) in models {
        assert_eq!(
            recorded.get(&id),
            Some(&model),
            "stale catalog fixture for {id}"
        );
    }
}
