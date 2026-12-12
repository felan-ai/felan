use async_trait::async_trait;
use felan_models::{
    CancellationToken, Context, Model, StreamOptions, build_request, clamp_thinking_level,
};
use felan_models_llama::{
    Catalog, Error, FetchError, HuggingFaceClient, LlamaClient, RefreshContext, Request, Response,
    Result, Transport, check_auth, find_hugging_face_token, format_bytes, llama_inference_url,
    login, normalize_llama_server_url, refresh_models_with_env, resolve_auth,
};
use futures::{StreamExt, stream};
use hyper::body::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
    time::Duration,
};
use url::Url;

const LLAMA: &str = "http://127.0.0.1:39101";
const HF: &str = "http://127.0.0.1:39102";
const GONE: &str = "http://127.0.0.1:39103";
const GONE_HOST: &str = "127.0.0.1:39103";

#[derive(Deserialize)]
struct Case {
    module: String,
    name: String,
    op: String,
    args: Value,
    routes: Routes,
    expected: Value,
}

#[derive(Deserialize)]
struct Reply {
    status: Option<u16>,
    headers: Option<BTreeMap<String, String>>,
    json: Option<Value>,
    text: Option<String>,
    chunks: Option<Vec<String>>,
    delay: Option<u64>,
    hang: Option<bool>,
    cut: Option<bool>,
    abort: Option<bool>,
    #[serde(rename = "afterProgress")]
    after_progress: Option<bool>,
    #[serde(rename = "afterRequests")]
    after_requests: Option<bool>,
}

type Routes = BTreeMap<String, VecDeque<Reply>>;

#[derive(Default)]
struct Script {
    routes: Mutex<Routes>,
    requests: Mutex<Vec<Value>>,
    progress: tokio::sync::Notify,
    request_count: usize,
    all_requests: tokio::sync::Notify,
    signal: CancellationToken,
}

#[async_trait]
impl Transport for Script {
    async fn fetch(&self, request: Request) -> std::result::Result<Response, FetchError> {
        let parsed = Url::parse(&request.url).expect("valid HTTP URL");
        let mut path = parsed.path().to_owned();
        if let Some(query) = parsed.query() {
            path.push('?');
            path.push_str(query);
        }
        if parsed.origin().ascii_serialization() == GONE {
            return Err(FetchError {
                error: Error::new("TypeError", "fetch failed"),
                cause: Some(format!("connect ECONNREFUSED {GONE_HOST}")),
            });
        }
        assert!(
            [LLAMA, HF, felan_models_llama::DEFAULT_LLAMA_SERVER_URL]
                .contains(&parsed.origin().ascii_serialization().as_str()),
            "unexpected request origin: {}",
            parsed.origin().ascii_serialization()
        );
        let route = format!("{} {path}", request.method);
        {
            let mut requests = self.requests.lock().unwrap();
            requests.push(json!({
                "method": request.method, "path": path, "headers": request.headers, "body": request.body,
            }));
            if requests.len() == self.request_count {
                self.all_requests.notify_one();
            }
        }
        let reply = self
            .routes
            .lock()
            .unwrap()
            .get_mut(&route)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| panic!("No fixture reply for {route}"));
        if reply.abort == Some(true) {
            self.signal.cancel();
            std::future::pending::<()>().await;
        }
        if reply.after_progress == Some(true) {
            self.progress.notified().await;
        }
        if reply.after_requests == Some(true) {
            self.all_requests.notified().await;
        }
        if reply.hang == Some(true) {
            std::future::pending::<()>().await;
        }
        if let Some(delay) = reply.delay {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        let status = reply.status.unwrap_or(200);
        let body = (!matches!(status, 204 | 205 | 304)).then(|| {
            let chunks = reply.chunks.unwrap_or_else(|| {
                vec![
                    reply
                        .json
                        .map(|value| felan_json::to_string(&value))
                        .or(reply.text)
                        .unwrap_or_default(),
                ]
            });
            let mut chunks: Vec<_> = chunks
                .into_iter()
                .map(|line| Ok(Bytes::from(line)))
                .collect();
            if reply.cut == Some(true) {
                chunks.push(Err(Error::new("TypeError", "terminated")));
            }
            stream::iter(chunks).boxed()
        });
        Ok(Response {
            status,
            headers: reply.headers.unwrap_or_default(),
            body,
        })
    }
}

fn rewrite(value: &mut Value, replacements: &[(&str, &str)]) {
    match value {
        Value::String(value) => {
            for &(from, to) in replacements {
                *value = value.replace(from, to);
            }
        }
        Value::Array(values) => values.iter_mut().for_each(|v| rewrite(v, replacements)),
        Value::Object(values) => values.values_mut().for_each(|v| rewrite(v, replacements)),
        _ => {}
    }
}

fn cases() -> impl Iterator<Item = Case> {
    include_str!("../cases/recorded.jsonl").lines().map(|line| {
        let mut data = felan_json::parse(line).expect("valid case JSON");
        rewrite(
            &mut data["args"],
            &[("$LLAMA", LLAMA), ("$HF", HF), ("$GONE", GONE)],
        );
        Case::deserialize(data).expect("case schema")
    })
}

async fn call(
    op: &str,
    a: &Value,
    transport: &Script,
    signal: &CancellationToken,
    updates: &Mutex<Vec<Value>>,
) -> Result<Value> {
    let update = |value| {
        updates.lock().unwrap().push(value);
        transport.progress.notify_one();
    };
    let flag = |name| a[name] == true;
    let env_url = a["envUrl"].as_str();
    let credential = a.get("credential");
    match op {
        "normalize" => Ok(json!(normalize_llama_server_url(
            a["value"].as_str().unwrap()
        )?)),
        "inference" => Ok(json!(llama_inference_url(a["value"].as_str().unwrap())?)),
        "bytes" => Ok(json!(
            a["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| format_bytes(v.as_f64().unwrap()))
                .collect::<Vec<_>>()
        )),
        "token" => {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            for (file, content) in a["files"].as_object().unwrap() {
                let path = dir.path().join(file);
                tokio::fs::create_dir_all(path.parent().unwrap())
                    .await
                    .unwrap();
                tokio::fs::write(path, content.as_str().unwrap())
                    .await
                    .unwrap();
            }
            let env = a["env"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(key, value)| {
                    let value = value.as_str().unwrap();
                    let resolved = if key == "HF_TOKEN" {
                        value.into()
                    } else {
                        dir.path().join(value).to_string_lossy().into_owned()
                    };
                    (key.as_str(), resolved)
                })
                .collect::<BTreeMap<_, _>>();
            Ok(json!(
                find_hugging_face_token(|key| env.get(key).map(String::as_str), dir.path()).await
            ))
        }
        "search" | "details" => {
            let base = format!("{HF}/hf///");
            let client = HuggingFaceClient::new(
                transport,
                a["token"].as_str().map(str::to_owned),
                a["base"].as_str().unwrap_or(&base),
            );
            if op == "search" {
                Ok(json!(
                    client.search(a["query"].as_str().unwrap(), signal).await?
                ))
            } else {
                Ok(json!(
                    client.details(a["model"].as_str().unwrap(), signal).await?
                ))
            }
        }
        "set" => Ok(json!(Catalog::from_list(
            a["catalog"].as_array().unwrap(),
            a["base"].as_str().unwrap(),
            flag("autoload")
        )?)),
        "check" => Ok(json!(check_auth(credential, env_url)?)),
        "resolve" => Ok(json!(resolve_auth(
            credential,
            env_url,
            a["envKey"].as_str()
        )?)),
        "login" => {
            login(
                transport,
                a["enteredUrl"].as_str().unwrap(),
                env_url,
                a["enteredKey"].as_str().unwrap(),
                signal,
            )
            .await
        }
        "refresh" => {
            let mut stored = a["stored"].as_array().cloned();
            for _ in 0..a["refreshes"].as_u64().unwrap_or(1) {
                let context = RefreshContext {
                    stored_models: stored.as_deref(),
                    allow_network: !flag("offline"),
                    credential,
                    signal,
                    now_ms: || 1760000000456,
                };
                let mut next = None;
                refresh_models_with_env(transport, context, env_url, a["envKey"].as_str(), |publication| {
                    let mut value = json!({"catalog": publication.catalog});
                    if let Some(checked_at) = publication.checked_at {
                        value["persist"] = json!({"models": publication.catalog.all().collect::<Vec<_>>(), "checkedAt": checked_at});
                        next = Some(publication.catalog.chat.into_iter().chain(publication.catalog.classifiers).collect());
                    } else if flag("rejectRestore") {
                        return false;
                    }
                    update(value);
                    true
                }).await?;
                if next.is_some() {
                    stored = next;
                }
            }
            Ok(a["requestLevels"].as_array().map_or(Value::Null, |levels| {
                thinking_payloads(stored.unwrap().into_iter().next().unwrap(), levels)
            }))
        }
        _ => {
            let base = format!("{LLAMA}/llama/v1");
            let client = LlamaClient::new(
                transport,
                a["base"].as_str().unwrap_or(&base),
                a["key"].as_str().map(str::to_owned),
            )?;
            let model = a["model"].as_str().unwrap_or_default();
            match op {
                "list" => Ok(json!(client.list(flag("reload"), signal).await?)),
                "props" => Ok(json!(client.props(a["model"].as_str(), signal).await?)),
                "watch" => {
                    client.watch(update, signal).await?;
                    Ok(Value::Null)
                }
                "load" => {
                    client.load(model, signal).await?;
                    Ok(Value::Null)
                }
                "unload" => {
                    client.unload(model, signal).await?;
                    Ok(Value::Null)
                }
                "download" => {
                    client.download(model, signal).await?;
                    Ok(Value::Null)
                }
                "load_wait" => {
                    client
                        .load_and_wait(model, |p| update(json!(p)), signal)
                        .await
                }
                "unload_wait" => {
                    client.unload_and_wait(model, signal).await?;
                    Ok(Value::Null)
                }
                "download_wait" => Ok(json!(
                    client
                        .download_and_wait(model, |p| update(json!(p)), signal)
                        .await?
                )),
                _ => panic!("Unknown fixture action: {op}"),
            }
        }
    }
}

fn thinking_payloads(model: Value, requested: &[Value]) -> Value {
    let model: Model = serde_json::from_value(model).unwrap();
    let levels: Vec<_> = ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .filter(|level| clamp_thinking_level(&model, level) == *level)
        .collect();
    let payloads: Vec<_> = requested
        .iter()
        .map(|reasoning| {
            let options = StreamOptions {
                reasoning: reasoning.as_str().map(str::to_owned),
                cache_retention: Some("none".into()),
                ..StreamOptions::default()
            };
            let request = build_request(&model, &Context::default(), &options).unwrap();
            let mut payload = json!({});
            for key in ["reasoning_effort", "chat_template_kwargs"] {
                if let Some(value) = request.get(key) {
                    payload[key] = value.clone();
                }
            }
            payload
        })
        .collect();
    json!({"levels": levels, "payloads": payloads})
}

async fn check_module(module: &str) {
    let mut matched = 0;
    for case in cases().filter(|case| case.module == module) {
        let script = Script {
            request_count: case.routes.values().map(VecDeque::len).sum(),
            routes: Mutex::new(case.routes),
            ..Script::default()
        };
        let updates = Mutex::new(Vec::new());
        let signal = script.signal.clone();
        if case.args["aborted"] == true {
            signal.cancel();
        }
        let result = call(&case.op, &case.args, &script, &signal, &updates).await;
        let mut actual = json!({"requests": script.requests.into_inner().unwrap(), "updates": updates.into_inner().unwrap()});
        match result {
            Ok(value) => actual["value"] = value,
            Err(error) => actual["error"] = json!(error),
        }
        rewrite(
            &mut actual,
            &[
                (LLAMA, "$LLAMA"),
                (HF, "$HF"),
                (GONE, "$GONE"),
                (GONE_HOST, "$GONE_HOST"),
            ],
        );
        assert_eq!(
            felan_json::to_string(&actual),
            felan_json::to_string(&case.expected),
            "{}",
            case.name
        );
        assert!(
            script
                .routes
                .into_inner()
                .unwrap()
                .values()
                .all(VecDeque::is_empty),
            "{} has unused replies",
            case.name
        );
        matched += 1;
    }
    assert!(matched > 0);
    println!("{module}: {matched} recorded cases matched");
}

#[tokio::test(start_paused = true)]
async fn client_cases() {
    check_module("client").await;
}

#[tokio::test(start_paused = true)]
async fn hugging_face_cases() {
    check_module("huggingface").await;
}

#[tokio::test(start_paused = true)]
async fn provider_cases() {
    check_module("provider").await;
}

#[tokio::test]
async fn refused_connection_uses_the_node_error_format() {
    let case = cases().find(|case| case.name == "catalog-refused").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let base = format!("http://{address}");
    drop(listener);
    let http = felan_tls::http_client_builder().no_proxy().build().unwrap();
    let client = LlamaClient::new(&http, &base, None).unwrap();
    let mut error = json!(
        client
            .list(false, &CancellationToken::new())
            .await
            .unwrap_err()
    );
    rewrite(&mut error, &[(&base, "$GONE"), (&address, "$GONE_HOST")]);
    assert_eq!(error, case.expected["error"]);
}

#[tokio::test]
async fn reqwest_sends_the_recorded_command() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let case = cases().find(|case| case.name == "post-load").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/llama", listener.local_addr().unwrap());
    let http = felan_tls::http_client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let client =
        LlamaClient::new(&http, &base, case.args["key"].as_str().map(str::to_owned)).unwrap();
    let signal = CancellationToken::new();
    let model = case.args["model"].as_str().unwrap();
    let server = async {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        let mut words = line.split_ascii_whitespace();
        let method = words.next().unwrap().to_owned();
        let path = words.next().unwrap().to_owned();
        let mut headers = BTreeMap::new();
        let mut len = 0;
        loop {
            line.clear();
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').unwrap();
            if matches!(name, "authorization" | "content-type") {
                headers.insert(name.to_owned(), value.trim().to_owned());
            } else if name == "content-length" {
                len = value.trim().parse::<usize>().unwrap();
            }
        }
        let mut body = vec![0; len];
        socket.read_exact(&mut body).await.unwrap();
        socket
            .get_mut()
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        json!({"method": method, "path": path, "headers": headers, "body": String::from_utf8(body).unwrap()})
    };
    let (result, request) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(client.load(model, &signal), server)
    })
    .await
    .unwrap();
    assert_eq!(json!(result.unwrap()), case.expected["value"]);
    assert_eq!(
        felan_json::to_string(&request),
        felan_json::to_string(&case.expected["requests"][0])
    );
}

#[tokio::test]
async fn credentials_in_urls_are_not_sent_or_reported() {
    let script = Script::default();
    let url = "http://fixture:password@127.0.0.1:9931";
    let signal = CancellationToken::new();
    let llama = LlamaClient::new(&script, url, None).unwrap();
    let hf = HuggingFaceClient::new(&script, None, url);
    for err in [
        llama.list(false, &signal).await.unwrap_err(),
        hf.search("test", &signal).await.unwrap_err(),
    ] {
        assert!(!err.message.contains("password"));
        assert!(err.message.contains("URL that includes credentials"));
    }
    assert!(script.requests.into_inner().unwrap().is_empty());
}
