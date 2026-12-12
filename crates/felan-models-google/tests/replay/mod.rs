use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::StreamExt;
use openssl::{hash::MessageDigest, pkey::PKey, rsa::Rsa, sign::Verifier};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
};
use url::Url;

const HEADERS: &[&str] = &[
    "authorization",
    "content-type",
    "user-agent",
    "x-goog-api-client",
    "x-goog-api-key",
    "x-goog-user-project",
    "x-vertex-ai-llm-request-type",
    "x-model",
    "x-request",
    "x-remove",
    "x-opencode-client",
    "x-billing-invoke-origin",
    "http-referer",
    "x-openrouter-title",
    "x-openrouter-categories",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    model: Model,
    context: Context,
    options: GoogleOptions,
    responses: Vec<Reply>,
    expected: Value,
    credential: Option<String>,
    abort: Option<String>,
    #[serde(default)]
    full: bool,
    payload_config: Option<Map<String, Value>>,
}

#[derive(Deserialize)]
struct Reply {
    status: u16,
    body: String,
    #[serde(default)]
    interrupt: bool,
    #[serde(default)]
    headers: HashMap<String, String>,
}

#[derive(Default)]
struct Capture {
    requests: Vec<Value>,
    tokens: Vec<Value>,
    hooks: Vec<Value>,
    chunks: Vec<Value>,
}

type Captures = Arc<Mutex<Capture>>;

fn expect_running_platform(expected: &mut Value) {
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
    for request in expected["requests"].as_array_mut().unwrap() {
        let Some(user_agent) = request["headers"].get_mut("user-agent") else {
            continue;
        };
        if let Some((product, rest)) = user_agent
            .as_str()
            .and_then(|value| value.split_once(" (darwin; "))
            .filter(|(product, _)| product.starts_with("pi/"))
        {
            // The cases were recorded on an Apple silicon Mac.
            let rest = match rest.strip_suffix("; arm64)") {
                Some(runtime) => format!("{runtime}; {arch})"),
                None => rest.to_owned(),
            };
            *user_agent = json!(format!("{product} ({platform}; {rest}"));
        }
    }
}

#[tokio::test]
async fn replay() {
    let cases = include_str!("../matrix.jsonl")
        .lines()
        .map(|line| serde_json::from_value::<Case>(felan_json::parse(line).unwrap()).unwrap())
        .collect::<Vec<_>>();
    let scratch = tempfile::tempdir_in("/tmp").unwrap();
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let public = key.public_key_to_pem().unwrap();
    let private = String::from_utf8(key.private_key_to_pem_pkcs8().unwrap()).unwrap();
    let service_account = json!({"type":"service_account", "client_email":"fixture@example.invalid", "private_key":private, "project_id":"fixture-project"});
    let authorized_user = json!({"type":"authorized_user","client_id":"fixture-client","client_secret":"fixture-secret","refresh_token":"fixture-refresh","quota_project_id":"fixture-quota"});
    let home = scratch.path();
    let gcloud = if cfg!(windows) {
        home.join("gcloud")
    } else {
        home.join(".config/gcloud")
    };
    std::fs::create_dir_all(&gcloud).unwrap();
    let well_known = gcloud.join("application_default_credentials.json");
    let cloud_sdk = home.join("cloud-sdk");
    std::fs::create_dir_all(&cloud_sdk).unwrap();
    let cloud_sdk_file = cloud_sdk.join("application_default_credentials.json");
    let user = home.join("user.json");
    let service = home.join("service.json");
    let client = felan_tls::http_client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let total = cases.len();
    let (mut requests, mut tokens, mut events, mut chunks) = (0, 0, 0, 0);
    let mut failures = vec![];
    for mut case in cases {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local = Url::parse(&format!("http://{}", server.local_addr().unwrap())).unwrap();
        case.options.common.http_client = Some(client.clone());
        case.options
            .common
            .env
            .insert("HOME".into(), home.display().to_string());
        case.options
            .common
            .env
            .insert("APPDATA".into(), home.display().to_string());
        if let Some(kind) = case.credential.as_deref() {
            let token_uri = local.join("token").unwrap().to_string();
            case.options.adc_token_endpoint = Some(token_uri.clone());
            let (path, mut data) = match kind {
                "service_account" => (&service, service_account.clone()),
                "well-known" => (&well_known, authorized_user.clone()),
                "cloudsdk" => (&cloud_sdk_file, authorized_user.clone()),
                _ => (&user, authorized_user.clone()),
            };
            data["token_uri"] = json!(token_uri);
            std::fs::write(path, felan_json::to_string(&data)).unwrap();
            match kind {
                "service_account" | "authorized_user" => {
                    let path = if kind == "service_account" {
                        &service
                    } else {
                        &user
                    };
                    case.options.common.env.insert(
                        "GOOGLE_APPLICATION_CREDENTIALS".into(),
                        path.display().to_string(),
                    );
                }
                "well-known" | "cloudsdk" | "lowercase" => {
                    for key in [
                        "GOOGLE_APPLICATION_CREDENTIALS",
                        "google_application_credentials",
                        "CLOUDSDK_CONFIG",
                        "GOOGLE_CLOUD_QUOTA_PROJECT",
                    ] {
                        assert!(
                            std::env::var_os(key).is_none(),
                            "Unset {key} before running replay"
                        );
                    }
                    if kind == "cloudsdk" {
                        case.options
                            .common
                            .env
                            .insert("CLOUDSDK_CONFIG".into(), cloud_sdk.display().to_string());
                    } else if kind == "lowercase" {
                        case.options.common.env.insert(
                            "google_application_credentials".into(),
                            user.display().to_string(),
                        );
                    }
                }
                _ => panic!("Invalid case credential: {kind}"),
            }
        }
        if let Some(patch) = case.payload_config.take() {
            case.options.common.on_payload = Some(Arc::new(move |mut params, _| {
                let patch = patch.clone();
                Box::pin(async move {
                    params["config"].as_object_mut().unwrap().extend(patch);
                    Ok(Some(params))
                })
            }));
        }
        let captured = Captures::default();
        let received = Arc::new(Notify::new());
        let signal = case.options.common.signal.clone();
        let do_abort = case.abort.as_deref() == Some("chunk");
        if case.abort.as_deref() == Some("before") {
            signal.cancel();
        }
        let (c, n) = (captured.clone(), received.clone());
        case.options.common.on_provider_stream_event = Some(Arc::new(move |mut value, _| {
            let (c, n, signal) = (c.clone(), n.clone(), signal.clone());
            Box::pin(async move {
                if let Some(h) = value["sdkHttpResponse"]["headers"].as_object_mut() {
                    for key in [
                        "date",
                        "connection",
                        "keep-alive",
                        "transfer-encoding",
                        "content-length",
                    ] {
                        h.shift_remove(key);
                    }
                }
                c.lock().unwrap().chunks.push(value);
                if do_abort {
                    signal.cancel();
                }
                n.notify_one();
                Ok(())
            })
        }));
        let c = captured.clone();
        case.options.common.on_response = Some(Arc::new(move |status, headers, _| {
            let c = c.clone();
            Box::pin(async move {
                c.lock()
                    .unwrap()
                    .hooks
                    .push(json!({"status":status,"headers":headers}));
                Ok(())
            })
        }));
        let count = case.expected["requests"].as_array().unwrap().len()
            + case.expected["tokenRequests"].as_array().unwrap().len();
        let task = tokio::spawn(serve(
            server,
            captured.clone(),
            case.responses,
            count,
            received,
            public.clone(),
        ));
        let adapter = GoogleModels { route: Some(local) };
        let collected = tokio::time::timeout(Duration::from_secs(3), async {
            let stream = if case.full {
                Ok(adapter.stream_full(&case.model, &case.context, case.options))
            } else {
                adapter.stream_with_options(&case.model, &case.context, case.options)
            };
            match stream {
                Ok(mut stream) => {
                    let mut actual_events = vec![];
                    while let Some(event) = stream.next().await {
                        actual_events.push(serde_json::to_value(event).unwrap());
                    }
                    let final_message =
                        serde_json::to_value(stream.result().await.unwrap()).unwrap();
                    json!({"events":actual_events,"final":final_message})
                }
                Err(thrown) => json!({"events":[],"thrown":thrown}),
            }
        })
        .await;
        let mut task = task;
        match tokio::time::timeout(Duration::from_secs(1), &mut task).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => failures.push(format!("{} listener: {e}", case.name)),
            Err(e) => {
                task.abort();
                let _ = task.await;
                failures.push(format!("{} listener: {e}", case.name));
            }
        }
        let mut actual = match collected {
            Ok(value) => value,
            Err(e) => {
                failures.push(format!("{} timeout: {e}", case.name));
                continue;
            }
        };
        let Capture {
            requests: r,
            tokens: t,
            hooks,
            chunks: c,
        } = std::mem::take(&mut *captured.lock().unwrap());
        requests += r.len();
        tokens += t.len();
        events += actual["events"].as_array().unwrap().len();
        chunks += c.len();
        let mut ids = HashMap::new();
        clean(&mut actual["events"], &mut ids);
        if let Some(result) = actual.get_mut("final") {
            clean(result, &mut ids);
        }
        actual["requests"] = json!(r);
        actual["tokenRequests"] = json!(t);
        actual["responseHooks"] = json!(hooks);
        actual["chunks"] = json!(c);
        let actual = felan_json::parse(&felan_json::to_string(&actual)).unwrap();
        expect_running_platform(&mut case.expected);
        if actual != case.expected {
            failures.push(format!(
                "{}: {}",
                case.name,
                first_diff(&actual, &case.expected, "")
            ));
        } else {
            for field in ["events", "final", "chunks"] {
                if felan_json::to_string(&actual[field])
                    != felan_json::to_string(&case.expected[field])
                {
                    failures.push(format!("{}: {field} property order differs", case.name));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {total} cases differed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    println!(
        "{total} matching cases, {requests} model requests, {tokens} token requests, {events} assistant events, {chunks} provider chunks"
    );
}

async fn serve(
    listener: TcpListener,
    captures: Captures,
    responses: Vec<Reply>,
    count: usize,
    received: Arc<Notify>,
    rsa: Vec<u8>,
) {
    let mut responses = responses.into_iter();
    for _ in 0..count {
        let (mut client, address) = listener.accept().await.unwrap();
        assert!(address.ip().is_loopback());
        let (method, path, headers, data) = read_request(&mut client).await;
        if path == "/token" {
            assert_eq!(method, "POST");
            let mut fields: Map<String, Value> = url::form_urlencoded::parse(&data)
                .map(|(key, value)| (key.into_owned(), json!(value)))
                .collect();
            if let Some(assertion) = fields.get_mut("assertion") {
                let [header, claims, signature]: [&str; 3] = assertion
                    .as_str()
                    .unwrap()
                    .split('.')
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                let rsa = PKey::public_key_from_pem(&rsa).unwrap();
                let mut verifier = Verifier::new(MessageDigest::sha256(), &rsa).unwrap();
                assert!(
                    verifier
                        .verify_oneshot(
                            &URL_SAFE_NO_PAD.decode(signature).unwrap(),
                            format!("{header}.{claims}").as_bytes()
                        )
                        .unwrap()
                );
                let header = felan_json::parse(
                    &String::from_utf8(URL_SAFE_NO_PAD.decode(header).unwrap()).unwrap(),
                )
                .unwrap();
                let mut claims = felan_json::parse(
                    &String::from_utf8(URL_SAFE_NO_PAD.decode(claims).unwrap()).unwrap(),
                )
                .unwrap();
                let fields = claims.as_object_mut().unwrap();
                let iat = fields.shift_remove("iat").unwrap().as_i64().unwrap();
                let exp = fields.shift_remove("exp").unwrap().as_i64().unwrap();
                assert!((now_ms() / 1000 - iat).abs() <= 60);
                *assertion = json!({"header":header,"claims":claims,"ttl":exp - iat});
            }
            captures.lock().unwrap().tokens.push(Value::Object(fields));
            let reply = Reply {
                status: 200,
                headers: HashMap::from([("content-type".into(), "application/json".into())]),
                body:
                    r#"{"access_token":"fixture-access","token_type":"Bearer","expires_in":3600}"#
                        .into(),
                interrupt: false,
            };
            write_response(&mut client, reply, &received).await;
        } else {
            let url = headers.get("x-felan-test-url").unwrap();
            let parsed = Url::parse(url).unwrap();
            assert_eq!(
                path,
                format!("{}?{}", parsed.path(), parsed.query().unwrap_or(""))
            );
            let headers: Map<String, Value> = HEADERS
                .iter()
                .filter_map(|&name| headers.get(name).map(|v| (name.to_owned(), json!(v))))
                .collect();
            captures.lock().unwrap().requests.push(json!({"method":method,"url":url,"headers":headers,"body":String::from_utf8(data).unwrap()}));
            let reply = responses.next().unwrap();
            write_response(&mut client, reply, &received).await;
        }
    }
}

async fn read_request(
    client: &mut TcpStream,
) -> (String, String, HashMap<String, String>, Vec<u8>) {
    let mut bytes = vec![];
    let mut buffer = [0; 8192];
    let end = loop {
        let n = client.read(&mut buffer).await.unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&buffer[..n]);
        if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let header = std::str::from_utf8(&bytes[..end]).unwrap();
    let mut lines = header.lines();
    let mut fields = lines.next().unwrap().split_whitespace();
    let method = fields.next().unwrap().to_owned();
    let path = fields.next().unwrap().to_owned();
    let headers: HashMap<_, _> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers["content-length"].parse().unwrap();
    while bytes.len() < end + length {
        let n = client.read(&mut buffer).await.unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&buffer[..n]);
    }
    (method, path, headers, bytes.split_off(end))
}

async fn write_response(client: &mut TcpStream, mut reply: Reply, received: &Notify) {
    let len = reply.body.len() + if reply.interrupt { 99 } else { 0 };
    let status = reply.status;
    let reason = reqwest::StatusCode::from_u16(status)
        .unwrap()
        .canonical_reason()
        .unwrap_or_default();
    let def = if status == 200 {
        "text/event-stream"
    } else {
        "application/json"
    };
    reply
        .headers
        .entry("content-type".into())
        .or_insert_with(|| def.into());
    let mut wire =
        format!("HTTP/1.1 {status} {reason}\r\nContent-Length: {len}\r\nConnection: close\r\n");
    for (name, value) in reply.headers {
        wire.push_str(&format!("{name}: {value}\r\n"));
    }
    wire.push_str("\r\n");
    client.write_all(wire.as_bytes()).await.unwrap();
    client.write_all(reply.body.as_bytes()).await.unwrap();
    if reply.interrupt {
        received.notified().await;
    }
    client.shutdown().await.unwrap();
}

fn clean(value: &mut Value, ids: &mut HashMap<String, String>) {
    static GENERATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"_[0-9]{13}_[0-9]+$").unwrap());
    match value {
        Value::Array(values) => values.iter_mut().for_each(|v| clean(v, ids)),
        Value::Object(object) => {
            object.shift_remove("durationMs");
            for (key, value) in object.iter_mut() {
                if key == "timestamp" {
                    *value = json!(0);
                } else if key == "id"
                    && let Some(id) = value.as_str().filter(|s| GENERATED.is_match(s))
                {
                    let ordinal = ids.len() + 1;
                    let normalized = ids.entry(id.to_owned()).or_insert_with(|| {
                        GENERATED
                            .replace(id, format!("_generated_{ordinal}"))
                            .into_owned()
                    });
                    *value = json!(normalized);
                } else {
                    clean(value, ids);
                }
            }
        }
        _ => {}
    }
}

fn first_diff(actual: &Value, expected: &Value, path: &str) -> String {
    match (actual, expected) {
        (Value::Array(a), Value::Array(e)) => {
            if a.len() != e.len() {
                return format!("{path} length {} != {}", a.len(), e.len());
            }
            for (i, (a, e)) in a.iter().zip(e).enumerate() {
                if a != e {
                    return first_diff(a, e, &format!("{path}/{i}"));
                }
            }
        }
        (Value::Object(a), Value::Object(e)) => {
            for (k, e) in e {
                match a.get(k) {
                    Some(a) if a != e => return first_diff(a, e, &format!("{path}/{k}")),
                    None => return format!("missing {path}/{k}"),
                    _ => {}
                }
            }
            if let Some(k) = a.keys().find(|k| !e.contains_key(*k)) {
                return format!("unexpected {path}/{k}");
            }
        }
        _ => {}
    }
    format!("{path} got {actual}, expected {expected}")
}
