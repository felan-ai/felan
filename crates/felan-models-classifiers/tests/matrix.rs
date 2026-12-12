use async_trait::async_trait;
use felan_catalog::{discovery, registry::ModelRegistry};
use felan_extension::services::{AssistantImages, ImagesContext, ImagesStopReason};
use felan_models::ContentBlock;
use felan_models_classifiers::{
    ClassifierContext, ClassifierImage, ClassifierRequestResolver, ModelsClient, ProviderModel,
    RequestOptions, RuntimeClassifier, available_classifiers, available_image_models,
    select_classifier,
};
use felan_runtime::{CancellationToken, Classifier, ClassifierQuestions};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

fn short_difference(expected: &str, actual: &str) -> String {
    let offset = expected
        .chars()
        .zip(actual.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let context = |s: &str| {
        s.chars()
            .skip(offset.saturating_sub(32))
            .take(133)
            .collect::<String>()
    };
    format!(
        "offset {offset}, expected {:?}, actual {:?}",
        context(expected),
        context(actual)
    )
}

fn compare(part: &str, actual: &Value, expected: &Value) -> Result<(), String> {
    let (a, e) = (
        felan_json::to_string(actual),
        felan_json::to_string(expected),
    );
    if a == e {
        Ok(())
    } else {
        Err(format!("{part}: {}", short_difference(&e, &a)))
    }
}

fn match_llama_numbers(actual: &mut Value, expected: &Value) {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => {
            for (key, actual) in actual {
                if let Some(expected) = expected.get(key) {
                    match_llama_numbers(actual, expected);
                }
            }
        }
        (actual @ Value::Number(_), expected @ Value::Number(_)) => {
            let (a, e) = (actual.as_f64().unwrap(), expected.as_f64().unwrap());
            if a.to_bits().abs_diff(e.to_bits()) <= 4 {
                *actual = expected.clone();
            }
        }
        _ => {}
    }
}

fn matrix() -> impl Iterator<Item = Value> {
    include_str!("matrix.jsonl")
        .lines()
        .map(|line| felan_json::parse(line).unwrap())
}

async fn capture(
    listener: TcpListener,
    responses: Vec<Value>,
    finished: CancellationToken,
    initial_wave: usize,
) -> Vec<Value> {
    let mut pending = Vec::new();
    let mut requests = Vec::new();
    loop {
        let (socket, _) = tokio::select! {
            biased;
            accepted = listener.accept() => accepted.unwrap(),
            _ = finished.cancelled() => break,
        };
        let fixture = responses.get(requests.len());
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        let mut request_line = line.split_whitespace();
        let method = request_line.next().unwrap();
        let path = request_line.next().unwrap();
        let mut headers = std::collections::BTreeMap::new();
        loop {
            let mut wire = Vec::new();
            let count = socket.read_until(b'\n', &mut wire).await.unwrap();
            assert_ne!(count, 0, "Request headers ended before the empty line");
            let line: String = wire.into_iter().map(char::from).collect();
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').unwrap();
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
        let mut bytes = vec![
            0;
            headers
                .get("content-length")
                .map_or(0, |v| v.parse().unwrap())
        ];
        socket.read_exact(&mut bytes).await.unwrap();
        assert_eq!(headers["host"], listener.local_addr().unwrap().to_string());
        headers.insert("host".into(), "127.0.0.1:<port>".into());
        if let Some(agent) = headers.get_mut("user-agent")
            && agent.contains("; rust; ")
            && let Some((product, _)) = agent.split_once(" (")
        {
            *agent = format!("{product} (<runtime>)");
        }
        for name in [
            "connection",
            "accept-language",
            "sec-fetch-mode",
            "accept-encoding",
            "x-stainless-lang",
            "x-stainless-package-version",
            "x-stainless-os",
            "x-stainless-arch",
            "x-stainless-runtime",
            "x-stainless-runtime-version",
        ] {
            headers.remove(name);
        }
        requests.push(json!({"method":method,"path":path,"headers":headers,"body":String::from_utf8(bytes).unwrap()}));
        let Some(fixture) = fixture else {
            break;
        };
        pending.push((socket, fixture));
        if requests.len() >= initial_wave {
            for (socket, fixture) in pending.drain(..) {
                respond(socket, fixture, &finished).await;
            }
        }
    }
    requests
}

async fn respond(
    mut socket: BufReader<tokio::net::TcpStream>,
    fixture: &Value,
    finished: &CancellationToken,
) {
    if fixture["wait"] == true {
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
        return;
    }
    let status = reqwest::StatusCode::from_u16(fixture["status"].as_u64().unwrap() as u16).unwrap();
    let body = fixture["body"].as_str().unwrap();
    let mime = fixture["mime"].as_str().unwrap();
    let mut head = format!(
        "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-type: {mime}\r\ncontent-length: {}\r\nx-fixture: response\r\n",
        body.len()
    );
    for (name, value) in fixture["headers"].as_object().unwrap() {
        head.push_str(&format!("{name}: {}\r\n", value.as_str().unwrap()));
    }
    head.push_str("\r\n");
    socket.get_mut().write_all(head.as_bytes()).await.unwrap();
    if fixture["hold"] == true {
        let mut buffer = [0];
        tokio::select! {
            result = socket.read(&mut buffer) => assert_eq!(result.unwrap(), 0),
            _ = finished.cancelled() => {},
        }
        return;
    }
    socket.get_mut().write_all(body.as_bytes()).await.unwrap();
    socket.get_mut().shutdown().await.unwrap();
}

struct Resolver {
    options: RequestOptions,
    keys: Vec<String>,
    calls: AtomicUsize,
}

#[async_trait]
impl ClassifierRequestResolver for Resolver {
    async fn resolve(
        &self,
        _: &ProviderModel,
        _: Option<&CancellationToken>,
    ) -> Result<RequestOptions, String> {
        let mut options = self.options.clone();
        if !self.keys.is_empty() {
            options.api_key = self
                .keys
                .get(self.calls.fetch_add(1, Ordering::Relaxed))
                .cloned();
        }
        Ok(options)
    }
}

fn image_json(result: AssistantImages) -> Value {
    let pi_image = result.api == "pi-image";
    let output: Vec<_> = result
        .output
        .into_iter()
        .map(|block| match block {
            ContentBlock::Image { data, mime_type } if !pi_image => {
                json!({"type":"image","mimeType":mime_type,"data":data})
            }
            block => json!(block),
        })
        .collect();
    let reason = match result.stop_reason {
        ImagesStopReason::Stop => "stop",
        ImagesStopReason::Error => "error",
        ImagesStopReason::Aborted => "aborted",
    };
    let mut value = json!({"api":result.api,"provider":result.provider,"model":result.model,"output":output,"stopReason":reason,"timestamp":result.timestamp});
    if let Some(id) = result.response_id {
        value["responseId"] = json!(id);
    }
    if let Some(usage) = result.usage {
        value["usage"] = json!(usage);
    }
    if let Some(error) = result.error_message {
        value["errorMessage"] = json!(error);
    }
    value
}

async fn replay(case: &Value, client: &ModelsClient) -> Vec<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let responses = case["responses"].as_array().unwrap().clone();
    let finished = CancellationToken::new();
    let initial_wave = case["initialWave"].as_u64().unwrap_or_default() as usize;
    let server = tokio::spawn(capture(listener, responses, finished.clone(), initial_wave));
    let control = CancellationToken::new();
    if case["abort"] == "before" {
        control.cancel();
    }
    let payloads = Arc::new(Mutex::new(Vec::new()));
    let responses_seen = Arc::new(Mutex::new(Vec::new()));
    let mut options = RequestOptions::deserialize(&case["options"]).unwrap();
    let payload_override = case.get("payloadOverride").cloned();
    let payload_error = case["hookError"] == "payload";
    let response_error = case["hookError"] == "response";
    let log = payloads.clone();
    options.on_payload = Some(Arc::new(move |mut value, _| {
        let log = log.clone();
        let payload_override = payload_override.clone();
        Box::pin(async move {
            felan_json::order_keys(&mut value);
            log.lock().unwrap().push(value);
            if payload_error {
                Err("fixture payload error".into())
            } else {
                Ok(payload_override)
            }
        })
    }));
    let log = responses_seen.clone();
    let abort_on_response = (case["abort"] == "on-response").then(|| control.clone());
    options.on_response = Some(Arc::new(move |status, headers, _| {
        let log = log.clone();
        let abort_on_response = abort_on_response.clone();
        Box::pin(async move {
            log.lock()
                .unwrap()
                .push(json!({"status":status,"headers":headers}));
            if let Some(token) = abort_on_response {
                token.cancel();
            }
            if response_error {
                Err("fixture response error".into())
            } else {
                Ok(())
            }
        })
    }));
    let mut model = ProviderModel::deserialize(&case["model"]).unwrap();
    let loopback = |base: &str| {
        let url = url::Url::parse(base).unwrap();
        assert_eq!(url.origin().ascii_serialization(), "http://127.0.0.1");
        assert!(url.username().is_empty() && url.password().is_none());
        assert!(base.starts_with("http://127.0.0.1"));
        assert!(url.port().is_none());
        base.replacen("http://127.0.0.1", &format!("http://{address}"), 1)
    };
    model.base_url = loopback(&model.base_url);
    if let Some(base) = case["baseUrlOverride"].as_str() {
        options.base_url = Some(loopback(base));
    }
    let input = &case["context"];
    let mut issues = Vec::new();
    let operation = async {
        if model.kind == "image" {
            let context = ImagesContext {
                input: Vec::<ContentBlock>::deserialize(&input["input"]).unwrap(),
            };
            image_json(
                client
                    .generate_images(&model, &context, &options, Some(&control))
                    .await,
            )
        } else {
            let questions = ClassifierQuestions::deserialize(&input["questions"]).unwrap();
            if case["runtime"] == true {
                let keys = case
                    .get("requestKeys")
                    .map(Vec::<String>::deserialize)
                    .transpose()
                    .unwrap_or_default()
                    .unwrap_or_default();
                let resolver = Resolver {
                    options,
                    keys,
                    calls: AtomicUsize::new(0),
                };
                let runtime = RuntimeClassifier::new(client.clone(), model, Arc::new(resolver));
                let allowed = runtime.can_evaluate(&input["state"], &questions);
                if let Err(message) = compare("canEvaluate", &json!(allowed), &case["canEvaluate"])
                {
                    issues.push(message);
                }
                match runtime
                    .classify(&input["state"], &questions, Some(&control))
                    .await
                {
                    Ok(result) => {
                        let mut result = json!(result);
                        assert!(result["metadata"]["elapsedMs"].as_f64().unwrap() >= 0.);
                        result["metadata"]["elapsedMs"] = json!(0);
                        result
                    }
                    Err(err) => json!({"error":err.to_string()}),
                }
            } else {
                let images = input
                    .get("images")
                    .map(Vec::<ClassifierImage>::deserialize)
                    .transpose()
                    .unwrap()
                    .unwrap_or_default();
                let context = ClassifierContext {
                    state: &input["state"],
                    questions: &questions,
                    images: &images,
                };
                json!(
                    client
                        .classify(&model, context, &options, Some(&control))
                        .await
                )
            }
        }
    };
    let status = tokio::time::timeout(Duration::from_secs(20), operation).await;
    finished.cancel();
    if let Ok(mut actual) = status {
        if let Some(timestamp) = actual.get_mut("timestamp") {
            assert!(timestamp.as_i64().is_some_and(|n| n > 0));
            *timestamp = json!(0);
        }
        felan_json::order_keys(&mut actual);
        if case["model"]["api"] == "llama-cpp-classify" {
            match_llama_numbers(&mut actual["answers"], &case["final"]["answers"]);
        }
        if let Err(message) = compare("result", &actual, &case["final"]) {
            issues.push(message);
        }
    } else {
        issues.push("operation exceeded test deadline".into());
    }
    let mut server = server;
    match tokio::time::timeout(Duration::from_secs(10), &mut server).await {
        Ok(Ok(actual)) => {
            if let Err(message) = compare("requests", &json!(actual), &case["requests"]) {
                issues.push(message);
            }
        }
        Ok(Err(err)) => issues.push(format!("loopback server failed: {err}")),
        Err(_) => {
            server.abort();
            let _ = server.await;
            issues.push("loopback server exceeded test deadline".into());
        }
    }
    for (field, actual) in [("payloads", &payloads), ("responsesSeen", &responses_seen)] {
        if let Err(message) = compare(field, &json!(*actual.lock().unwrap()), &case[field]) {
            issues.push(message);
        }
    }
    issues
}

#[tokio::test]
async fn operations_match_pi() {
    replay_cases(
        "operation",
        matrix().filter(|case| case.get("final").is_some()),
    )
    .await;
}

#[tokio::test]
async fn llama_matches_pi() {
    replay_cases(
        "llama.cpp",
        include_str!("llama.jsonl")
            .lines()
            .map(|line| felan_json::parse(line).unwrap()),
    )
    .await;
}

async fn replay_cases(label: &str, cases: impl Iterator<Item = Value>) {
    let client = ModelsClient::with_client(
        felan_tls::http_client_builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
    );
    let mut failures = Vec::new();
    let (mut count, mut requests) = (0, 0);
    for case in cases {
        let issues = replay(&case, &client).await;
        if !issues.is_empty() {
            failures.push(format!("{}: {}", case["name"], issues.join("; ")));
        }
        count += 1;
        requests += case["requests"].as_array().unwrap().len();
    }
    println!(
        "{}/{} {label} cases matched, {} recorded requests",
        count - failures.len(),
        count,
        requests
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn discovery_and_selection_match_pi() {
    let registry = ModelRegistry::default();
    let cases: Vec<_> = matrix()
        .filter(|case| case.get("final").is_none() && case.get("radiusRefresh").is_none())
        .collect();
    let mut failures = Vec::new();
    for case in &cases {
        if let Some(models) = case.get("models") {
            let models = Vec::<ProviderModel>::deserialize(models).unwrap();
            let selection = select_classifier(&models, case["configured"].as_str().unwrap());
            for (field, result) in [
                ("selected", json!(selection.model.map(|m| &m.id))),
                ("warnings", json!(selection.warnings)),
            ] {
                if let Err(message) = compare(field, &result, &case[field]) {
                    failures.push(format!("{}: {message}", case["name"]));
                }
            }
            continue;
        }
        failures.extend(discovery_issues(&registry, case));
    }
    println!(
        "{} discovery cases, {} mismatches",
        cases.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn discovery_issues(registry: &ModelRegistry, case: &Value) -> Vec<String> {
    let credentials = IndexMap::deserialize(&case["credentials"]).unwrap();
    let available = available_classifiers(registry, &credentials);
    let images = available_image_models(registry, &credentials);
    let selection = select_classifier(&available, case["configured"].as_str().unwrap());
    let reference = |model: &ProviderModel| format!("{}/{}", model.provider, model.id);
    [
        (
            "available",
            json!(available.iter().map(reference).collect::<Vec<_>>()),
        ),
        (
            "imageModels",
            json!(images.iter().map(reference).collect::<Vec<_>>()),
        ),
        ("selected", json!(selection.model.map(reference))),
        ("warnings", json!(selection.warnings)),
    ]
    .into_iter()
    .filter_map(|(field, result)| compare(field, &result, &case[field]).err())
    .map(|message| format!("{}: {message}", case["name"]))
    .collect()
}

#[tokio::test]
async fn radius_account_catalog_replaces_static_offerings() {
    let case = matrix()
        .find(|case| case.get("radiusRefresh").is_some())
        .unwrap();
    let refresh = &case["radiusRefresh"];
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let finished = CancellationToken::new();
    let server = tokio::spawn(capture(
        listener,
        refresh["responses"].as_array().unwrap().clone(),
        finished.clone(),
        0,
    ));
    let client = felan_tls::http_client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let mut registry = ModelRegistry::default();
    let result = discovery::refresh(
        &client,
        discovery::Source::Radius {
            gateway: &format!("http://{address}"),
            key: case["credentials"]["radius"]["key"].as_str(),
        },
        discovery::RefreshInput {
            provider: "radius",
            baseline: registry.provider_models("radius"),
            stored: None,
            local_generated_at: None,
            force: true,
            now_ms: || 0,
        },
    )
    .await;
    finished.cancel();
    let requests = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
    let expected = refresh["requests"].as_array().unwrap();
    assert_eq!(requests.len(), expected.len());
    for (actual, expected) in requests.iter().zip(expected) {
        for field in ["method", "path", "body"] {
            compare(field, &actual[field], &expected[field]).unwrap();
        }
        for field in ["host", "accept", "authorization"] {
            compare(
                field,
                &actual["headers"][field],
                &expected["headers"][field],
            )
            .unwrap();
        }
    }
    assert!(result.error.is_none(), "{:?}", result.error);
    registry
        .insert_session_provider(
            "radius",
            registry.provider("radius").unwrap().clone(),
            result.models,
        )
        .unwrap();
    let issues = discovery_issues(&registry, &case);
    assert!(issues.is_empty(), "{}", issues.join("\n"));
    println!(
        "1 Radius catalog case matched, {} recorded request",
        requests.len()
    );
}
