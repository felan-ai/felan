use super::*;
use felan_extension::services::ImagesStopReason;
use felan_models::{AssistantMessageEvent, ContentBlock};
use felan_runtime::{ClassifierQuestions, HostAgentRuntime, HostAgentRuntimeOptions};
use serde_json::json;
use std::{fs, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

const RADIUS: &str = include_str!("../../../../../felan-models-pi-messages/tests/matrix.jsonl");
const TYPED: &str = include_str!("../../../../../felan-models-classifiers/tests/matrix.jsonl");

fn recorded(matrix: &str, name: &str) -> Value {
    matrix
        .lines()
        .map(|line| felan_json::parse(line).unwrap())
        .find(|row| row["name"] == name)
        .unwrap()
}

#[test]
fn typed_auth_model_preserves_catalog_rank_and_label() {
    let case = recorded(
        include_str!("../../../../../felan-models-llama/cases/recorded.jsonl"),
        "set-catalog-model-kinds",
    );
    let models = case["expected"]["value"]["classifiers"].as_array().unwrap();
    for row in models {
        let model: ProviderModel = serde_json::from_value(row.clone()).unwrap();
        let projected = auth_model(&model);
        assert_eq!(projected.rank, row["rank"].as_f64(), "{}", model.id);
        assert_eq!(
            projected.label.as_deref(),
            row["label"].as_str(),
            "{}",
            model.id
        );
    }
}

fn configure(path: &Path, provider: &str, config: Value, auth: Value) {
    fs::write(
        path.join("models.json"),
        felan_json::to_string(&json!({"providers": {provider: config}})),
    )
    .unwrap();
    fs::write(path.join("auth.json"), felan_json::to_string(&auth)).unwrap();
}

fn runtime(path: &Path) -> Arc<dyn AgentRuntime> {
    Arc::new(HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap())
}

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    (listener, origin)
}

async fn answer(listener: TcpListener, case: &Value, path: &str, key: &str) -> (String, Value) {
    reply(&listener, key, |actual, _| {
        assert_eq!(actual, path);
        &case["responses"][0]
    })
    .await
}

async fn reply<'a>(
    listener: &TcpListener,
    key: &str,
    response: impl FnOnce(&str, &Value) -> &'a Value,
) -> (String, Value) {
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut request = Vec::new();
    let mut buf = [0; 4096];
    let end = loop {
        let size = socket.read(&mut buf).await.unwrap();
        assert_ne!(size, 0);
        request.extend_from_slice(&buf[..size]);
        if let Some(index) = request.windows(4).position(|s| s == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let head = std::str::from_utf8(&request[..end])
        .unwrap()
        .to_ascii_lowercase();
    let path = head
        .lines()
        .next()
        .unwrap()
        .strip_prefix("post ")
        .unwrap()
        .strip_suffix(" http/1.1")
        .unwrap();
    assert!(
        head.contains(&format!("\r\nauthorization: bearer {key}\r\n")),
        "{head}"
    );
    let bytes: usize = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    while request.len() < end + bytes {
        let size = socket.read(&mut buf).await.unwrap();
        assert_ne!(size, 0);
        request.extend_from_slice(&buf[..size]);
    }
    let body = felan_json::parse(std::str::from_utf8(&request[end..end + bytes]).unwrap()).unwrap();
    let response = response(path, &body);
    assert_eq!(response["status"], 200);
    let payload = response["body"].as_str().unwrap();
    let mime = response["mime"].as_str().unwrap_or("text/event-stream");
    socket.write_all(format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {mime}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}", payload.len(),
    ).as_bytes()).await.unwrap();
    (head, body)
}

struct RadiusRefresh;

#[async_trait]
impl OAuthRuntime for RadiusRefresh {
    fn now(&self) -> i64 {
        500_000
    }

    async fn request(
        &self,
        request: felan_auth::Request,
    ) -> felan_auth::Result<felan_auth::Response> {
        assert_eq!(request.method, "POST");
        assert_eq!(request.url, "https://radius.pi.dev/v1/oauth/token");
        let form = request.body.unwrap();
        assert!(form.contains("grant_type=refresh_token"));
        assert!(form.contains("refresh_token=fixture-refresh"));
        Ok(felan_auth::Response {
            status: 200,
            headers: Default::default(),
            body: felan_json::to_string(
                &json!({"access_token":"fixture-oauth", "refresh_token":"fixture-rotated", "expires_in":1200}),
            ),
        })
    }
}

#[tokio::test]
async fn radius_dispatch_replays_text_tool_calls_and_terminal_errors() {
    for (name, credential, key) in [
        ("text and signatures", "configured", "fixture-configured"),
        (
            "interleaved tools and authoritative arguments",
            "stored",
            "fixture-stored",
        ),
        (
            "terminal error keeps partial output",
            "scoped",
            "fixture-scoped",
        ),
        ("text and signatures", "oauth", "fixture-oauth"),
    ] {
        let case = recorded(RADIUS, name);
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (listener, origin) = listen().await;
        let mut config = json!({"baseUrl":format!("{origin}/v1"), "headers":{"x-test":"before"}});
        let auth = match credential {
            "configured" => {
                config["apiKey"] = key.into();
                json!({})
            }
            "stored" => json!({"radius":{"type":"api_key", "key":key}}),
            "oauth" => {
                json!({"radius":{"type":"oauth", "expires":1, "access":"fixture-expired", "refresh":"fixture-refresh"}})
            }
            _ => json!({}),
        };
        configure(dir.path(), "radius", config, auth);
        let models = LocalModels::with_oauth(
            dir.path(),
            runtime(dir.path()),
            Arc::new(RadiusRefresh),
            None,
            Default::default(),
        );
        let model = models
            .find("radius", felan_catalog::default_model("radius").unwrap())
            .unwrap();
        let ctx = serde_json::from_value(case["context"].clone()).unwrap();
        let mut options = StreamOptions {
            on_headers: Some(Arc::new(|mut headers, _| {
                Box::pin(async move {
                    assert_eq!(headers["x-test"].as_deref(), Some("before"));
                    assert!(
                        !headers
                            .keys()
                            .any(|key| key.eq_ignore_ascii_case("authorization"))
                    );
                    headers.insert("x-test".into(), Some("after".into()));
                    Ok(headers)
                })
            })),
            ..Default::default()
        };
        if credential == "scoped" {
            options.env.insert("RADIUS_API_KEY".into(), key.into());
        }
        let mut stream = models.stream(model, &ctx, options).unwrap();
        let request = answer(listener, &case, "/v1/messages", key);
        let verify = async {
            let mut deltas = 0;
            let mut calls = 0;
            while let Some(event) = stream.next().await {
                match event {
                    AssistantMessageEvent::TextDelta { .. } => deltas += 1,
                    AssistantMessageEvent::ToolcallEnd { .. } => calls += 1,
                    _ => (),
                }
            }
            let expected = case["events"].as_array().unwrap();
            assert_eq!(
                deltas,
                expected
                    .iter()
                    .filter(|e| e["type"] == "text_delta")
                    .count()
            );
            assert_eq!(
                calls,
                expected
                    .iter()
                    .filter(|e| e["type"] == "toolcall_end")
                    .count()
            );
            let result =
                felan_json::parse(&felan_json::serialize(&stream.result().await.unwrap()).unwrap())
                    .unwrap();
            for field in [
                "content",
                "usage",
                "stopReason",
                "errorMessage",
                "responseId",
                "responseModel",
                "providerThinkingLevel",
            ] {
                assert_eq!(result[field], case["final"][field], "{name}: {field}");
            }
        };
        let ((headers, body), ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(request, verify)
        })
        .await
        .unwrap();
        assert!(headers.contains("\r\nx-test: after\r\n"));
        let mut expected =
            felan_json::parse(case["requests"][0]["body"].as_str().unwrap()).unwrap();
        expected["model"] = model.id.as_str().into();
        assert_eq!(
            felan_json::to_string(&body),
            felan_json::to_string(&expected)
        );
        if credential == "oauth" {
            let stored = models.0.storage.read("radius").await.unwrap().unwrap();
            assert_eq!(stored["refresh"], "fixture-rotated");
        }
    }
}

#[tokio::test]
async fn session_classifier_replays_typed_provider_responses() {
    for (provider, id, endpoint) in [
        ("typesafe", "jev-latest", "/v1"),
        ("openai", "gpt-6-luna", "/v1"),
        ("radius", "jev", "/v1"),
        ("baseten", "decision-models/baseten-bison-latest", "/v1"),
        ("opencode-go", "jev-1.14", "/inference/go/systemone/v1"),
        (
            "cloudflare-workers-ai",
            "@cf/cloudflare/clef",
            "/client/v4/accounts/{CLOUDFLARE_ACCOUNT_ID}/{CLOUDFLARE_GATEWAY_ID}/ai",
        ),
    ] {
        let case = recorded(TYPED, &format!("catalog:{provider}/{id}:classifier"));
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (listener, origin) = listen().await;
        configure(
            dir.path(),
            provider,
            json!({"baseUrl":format!("{origin}{endpoint}"), "headers":{"x-test":"typed"}}),
            json!({provider:{"type":"api_key", "key":"fixture-key", "env":{"CLOUDFLARE_ACCOUNT_ID":"fixture-account", "CLOUDFLARE_GATEWAY_ID":"fixture-gateway"}}}),
        );
        let models =
            LocalModels::load(dir.path(), runtime(dir.path()), None, Default::default()).unwrap();
        let (classifier, warnings) = models.classifier(&format!("{provider}/{id}")).await;
        assert!(warnings.is_empty());
        let classifier = classifier.unwrap();
        let state = &case["context"]["state"];
        let questions: ClassifierQuestions =
            serde_json::from_value(case["context"]["questions"].clone()).unwrap();
        let path = if provider == "cloudflare-workers-ai" {
            "/client/v4/accounts/fixture-account/fixture-gateway/ai/run"
        } else {
            case["requests"][0]["path"].as_str().unwrap()
        };
        let ((headers, _), output) = timeout(Duration::from_secs(5), async {
            tokio::join!(
                answer(listener, &case, path, "fixture-key"),
                classifier.classify(state, &questions, None)
            )
        })
        .await
        .unwrap();
        assert!(headers.contains("\r\nx-test: typed\r\n"));
        let output = output.unwrap();
        assert_eq!(
            serde_json::to_value(output.answers).unwrap(),
            case["final"]["answers"]
        );
        let metadata = output.metadata.unwrap();
        assert_eq!(metadata.provider.as_deref(), Some(provider));
        assert_eq!(metadata.model.as_deref(), Some(id));
        let usage = metadata.usage.unwrap();
        assert_eq!(usage.requests, 1);
        assert_eq!(usage.input_tokens, case["final"]["usage"]["input"].as_u64());
    }
}

#[tokio::test]
async fn classifier_discovery_and_copilot_oauth_keep_typed_account_rules() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    fs::write(dir.path().join("auth.json"), felan_json::to_string(&json!({
        "openai":{"type":"oauth", "access":"fixture-openai"},
        "github-copilot":{"type":"oauth", "access":"proxy-ep=proxy.fixture.invalid;fixture-token", "availableModelIds":[], "availableClassifierModelIds":["gpt-6-luna-decisions"]}
    }))).unwrap();
    let models =
        LocalModels::load(dir.path(), runtime(dir.path()), None, Default::default()).unwrap();
    let auth = models
        .0
        .authenticated_providers("classifier", None, &CancellationToken::new())
        .await
        .unwrap();
    let classifiers = available_classifiers(&models.0.catalog, &auth);
    assert!(!classifiers.iter().any(|m| m.provider == "openai"));
    let copilot: Vec<_> = classifiers
        .iter()
        .filter(|m| m.provider == "github-copilot")
        .collect();
    assert_eq!(copilot.len(), 1);
    assert_eq!(copilot[0].id, "gpt-6-luna-decisions");
    let options = models.resolve(copilot[0], None).await.unwrap();
    assert_eq!(
        options.base_url.as_deref(),
        Some("https://api.fixture.invalid")
    );
    let (_, warnings) = models.classifier("openai/gpt-6-luna").await;
    assert_eq!(
        warnings,
        ["Configured classifier model is unavailable; using Auto."]
    );
}

#[tokio::test]
async fn builtin_openrouter_and_radius_image_dispatch_replays_typed_responses() {
    for (provider, id, endpoint) in [
        ("openrouter", "google/gemini-3-pro-image", "/api/v1"),
        ("openrouter", "black-forest-labs/flux-3-image", "/api/v1"),
        ("radius", "flux-3-image", "/v1"),
    ] {
        let case = recorded(TYPED, &format!("catalog:{provider}/{id}:image"));
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (listener, origin) = listen().await;
        configure(
            dir.path(),
            provider,
            json!({"baseUrl":format!("{origin}{endpoint}"), "apiKey":"fixture-key"}),
            json!({}),
        );
        let models =
            LocalModels::load(dir.path(), runtime(dir.path()), None, Default::default()).unwrap();
        let signal = CancellationToken::new();
        let model = ModelReference {
            provider: provider.into(),
            id: id.into(),
        };
        let available = models
            .available_images(Some(provider), &signal)
            .await
            .unwrap();
        assert!(
            available
                .iter()
                .any(|m| m.id == id && m.api == case["model"]["api"])
        );
        let input: Vec<ContentBlock> =
            serde_json::from_value(case["context"]["input"].clone()).unwrap();
        let path = case["requests"][0]["path"].as_str().unwrap();
        let ((_, request), result) = timeout(Duration::from_secs(5), async {
            tokio::join!(
                answer(listener, &case, path, "fixture-key"),
                models.generate_images(&model, ImagesContext { input }, &signal)
            )
        })
        .await
        .unwrap();
        assert_eq!(
            felan_json::to_string(&request),
            case["requests"][0]["body"].as_str().unwrap()
        );
        let result = result.unwrap();
        assert!(matches!(result.stop_reason, ImagesStopReason::Stop));
        assert_eq!(result.api, case["final"]["api"]);
        assert_eq!(
            result.response_id.as_deref(),
            case["final"]["responseId"].as_str()
        );
        assert_eq!(
            serde_json::to_value(result.output).unwrap(),
            case["final"]["output"]
        );
        assert_eq!(
            felan_json::serialize(&result.usage).unwrap(),
            felan_json::to_string(&case["final"]["usage"])
        );
    }
}

#[tokio::test]
async fn stored_radius_typed_catalog_replaces_the_authenticated_baseline() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    configure(
        dir.path(),
        "radius",
        json!({"apiKey":"fixture-key"}),
        json!({}),
    );
    let load =
        || LocalModels::load(dir.path(), runtime(dir.path()), None, Default::default()).unwrap();
    let signal = CancellationToken::new();
    let models = load();
    let baseline = recorded(TYPED, "radius-static");
    let image_ids =
        |images: Vec<ImageModelInfo>| images.into_iter().map(|m| m.id).collect::<IndexSet<_>>();
    let classifier_ids = |classifiers: Vec<ProviderModel>| {
        classifiers
            .into_iter()
            .map(|m| m.id)
            .collect::<IndexSet<_>>()
    };
    let expected = |key| {
        baseline[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| {
                id.as_str()
                    .unwrap()
                    .strip_prefix("radius/")
                    .unwrap()
                    .to_owned()
            })
            .collect::<IndexSet<_>>()
    };
    let auth = models
        .0
        .authenticated_providers("classifier", Some("radius"), &signal)
        .await
        .unwrap();
    assert_eq!(
        classifier_ids(available_classifiers(&models.0.catalog, &auth)),
        expected("available")
    );
    assert_eq!(
        image_ids(
            models
                .available_images(Some("radius"), &signal)
                .await
                .unwrap()
        ),
        expected("imageModels")
    );

    let image = recorded(TYPED, "catalog:radius/flux-3-image:image");
    let classifier = recorded(TYPED, "catalog:radius/jev:classifier");
    FileModelsStore::new(dir.path().join("models-store.json"))
        .write(
            "radius",
            json!({"checkedAt": 0, "models": [image["model"], classifier["model"]]}),
        )
        .unwrap();
    let models = load();
    let auth = models
        .0
        .authenticated_providers("classifier", Some("radius"), &signal)
        .await
        .unwrap();
    assert_eq!(
        classifier_ids(available_classifiers(&models.0.catalog, &auth)),
        [classifier["model"]["id"].as_str().unwrap().to_owned()]
            .into_iter()
            .collect::<IndexSet<_>>()
    );
    assert_eq!(
        image_ids(
            models
                .available_images(Some("radius"), &signal)
                .await
                .unwrap()
        ),
        [image["model"]["id"].as_str().unwrap().to_owned()]
            .into_iter()
            .collect::<IndexSet<_>>()
    );
    let unavailable = ModelReference {
        provider: "radius".into(),
        id: "gemini-3-pro-image".into(),
    };
    let Err(error) = models
        .generate_images(&unavailable, ImagesContext { input: Vec::new() }, &signal)
        .await
    else {
        panic!("Stored Radius catalog must exclude the static image model");
    };
    assert_eq!(
        error.to_string(),
        "Requested image model is unavailable in this session."
    );
}

#[tokio::test]
async fn llama_native_classifier_uses_router_auth_with_no_chat_entry() {
    let case = recorded(TYPED, "catalog:typesafe/jev-latest:classifier");
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (listener, origin) = listen().await;
    configure(
        dir.path(),
        "llama.cpp",
        json!({"baseUrl":format!("{origin}/v1")}),
        json!({
            "llama.cpp":{"type":"api_key", "key":"fixture-key", "env":{"LLAMA_BASE_URL":origin}}
        }),
    );
    let cached = felan_models_llama::Catalog::from_list(&[json!({"id":"fixture-decision", "status":{"value":"sleeping"}, "architecture":{"input_modalities":["text"],"output_modalities":["decisions"]}})], &origin, false).unwrap();
    FileModelsStore::new(dir.path().join("models-store.json"))
        .write(
            "llama.cpp",
            json!({"models":cached.all().collect::<Vec<_>>(),"checkedAt":1}),
        )
        .unwrap();
    let mut models =
        LocalModels::load(dir.path(), runtime(dir.path()), None, Default::default()).unwrap();
    models.enable_llama(dir.path()).unwrap();
    assert!(models.find("llama.cpp", "fixture-decision").is_none());
    let (classifier, warnings) = models.classifier("llama.cpp/fixture-decision").await;
    assert!(warnings.is_empty());
    let classifier = classifier.unwrap();
    let questions: ClassifierQuestions =
        serde_json::from_value(case["context"]["questions"].clone()).unwrap();
    let ((_, request), output) = timeout(Duration::from_secs(5), async {
        tokio::join!(
            answer(listener, &case, "/v1/systemone", "fixture-key"),
            classifier.classify(&case["context"]["state"], &questions, None)
        )
    })
    .await
    .unwrap();
    assert_eq!(request["model"], "fixture-decision");
    let output = output.unwrap();
    assert_eq!(
        serde_json::to_value(output.answers).unwrap(),
        case["final"]["answers"]
    );
    assert_eq!(
        output.metadata.unwrap().provider.as_deref(),
        Some("llama.cpp")
    );
}

#[tokio::test]
async fn llama_fallback_classifier_uses_router_auth() {
    let case = recorded(
        include_str!("../../../../../felan-models-classifiers/tests/llama.jsonl"),
        "llama:standalone-label",
    );
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (listener, origin) = listen().await;
    let router = format!("{origin}/router");
    configure(
        dir.path(),
        "llama.cpp",
        json!({"baseUrl":format!("{router}/v1")}),
        json!({"llama.cpp":{"type":"api_key", "key":"fixture-key", "env":{"LLAMA_BASE_URL":router}}}),
    );
    let cached = felan_models_llama::Catalog::from_list(
        &[json!({"id":"fixture-chat", "status":{"value":"sleeping"},
            "architecture":{"input_modalities":["text"],"output_modalities":["text"]}})],
        &router,
        false,
    )
    .unwrap();
    assert_eq!(cached.classifiers[0]["api"], "llama-cpp-classify");
    FileModelsStore::new(dir.path().join("models-store.json"))
        .write(
            "llama.cpp",
            json!({"models":cached.all().collect::<Vec<_>>(),"checkedAt":1}),
        )
        .unwrap();
    let mut models =
        LocalModels::load(dir.path(), runtime(dir.path()), None, Default::default()).unwrap();
    models.enable_llama(dir.path()).unwrap();
    let (classifier, warnings) = models.classifier("llama.cpp/fixture-chat").await;
    assert!(warnings.is_empty());
    let classifier = classifier.unwrap();
    let questions: ClassifierQuestions =
        serde_json::from_value(case["context"]["questions"].clone()).unwrap();
    let mut requests: Vec<_> = case["requests"]
        .as_array()
        .unwrap()
        .iter()
        .zip(case["responses"].as_array().unwrap())
        .map(|(request, response)| {
            let mut body = felan_json::parse(request["body"].as_str().unwrap()).unwrap();
            body["model"] = json!("fixture-chat");
            (request["path"].as_str().unwrap(), body, response)
        })
        .collect();
    let (_, output) = timeout(Duration::from_secs(5), async {
        tokio::join!(
            async {
                while !requests.is_empty() {
                    reply(&listener, "fixture-key", |path, body| {
                        let index = requests
                            .iter()
                            .position(|(p, b, _)| *p == path && b == body)
                            .unwrap_or_else(|| panic!("Unexpected request: {path} {body}"));
                        requests.remove(index).2
                    })
                    .await;
                }
            },
            classifier.classify(&case["context"]["state"], &questions, None)
        )
    })
    .await
    .unwrap();
    let output = output.unwrap();
    assert_eq!(
        serde_json::to_value(output.answers).unwrap(),
        case["final"]["answers"]
    );
    assert_eq!(
        output.metadata.unwrap().provider.as_deref(),
        Some("llama.cpp")
    );
}
