use super::*;
use crate::data::*;
use felan_extension::{
    Binding, ExtensionContext, HostActions, LoadResult, MessageOptions, Runner,
    hooks::CustomMessage,
};
use felan_models::ModelRegistry;
use felan_runtime as runtime;
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

fn fixture() -> Value {
    felan_json::parse(include_str!("../tests/reference.json")).unwrap()
}

fn bytes<T: Serialize>(actual: &T, expected: &Value, case: &str) {
    assert_eq!(
        felan_json::serialize(actual).unwrap(),
        felan_json::to_string(expected),
        "{case}"
    );
}

fn decode<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

struct FakeRuntime {
    env: Mutex<IndexMap<String, String>>,
    logger: Arc<dyn runtime::Logger>,
}

impl FakeRuntime {
    fn new(env: &Value) -> Self {
        Self {
            env: Mutex::new(decode::<Option<_>>(env).unwrap_or_default()),
            logger: runtime::create_silent_logger(),
        }
    }
}

#[async_trait]
impl AgentRuntime for FakeRuntime {
    fn kind(&self) -> runtime::RuntimeKind {
        runtime::RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }
    fn logger(&self) -> &dyn runtime::Logger {
        &*self.logger
    }
    fn storage(&self, _: runtime::StorageScope) -> &dyn runtime::AgentRuntimeStorage {
        unreachable!()
    }
    async fn exec(
        &self,
        _: &str,
        _: &[String],
        _: &runtime::ExecOptions,
    ) -> runtime::Result<runtime::ExecResult> {
        unreachable!()
    }
    async fn shell(
        &self,
        _: &str,
        _: &runtime::ShellOptions,
    ) -> runtime::Result<runtime::ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, _: &Path, _: &runtime::FileReadOptions) -> runtime::Result<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(
        &self,
        _: &Path,
        _: &[u8],
        _: &runtime::FileWriteOptions,
    ) -> runtime::Result<()> {
        unreachable!()
    }
    async fn list_files(
        &self,
        _: &Path,
        _: &runtime::ListFilesOptions,
    ) -> runtime::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> runtime::Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> runtime::Result<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> runtime::Result<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, name: &str) -> runtime::Result<Option<String>> {
        assert!(matches!(
            name,
            DISCRETESTACK_API_KEY_ENV | DISCRETESTACK_KEY_TYPE_ENV
        ));
        Ok(self.env.lock().unwrap().get(name).cloned())
    }
}

struct Stored(Option<Credential>);

#[async_trait]
impl CredentialLookup for Stored {
    async fn read(&self) -> Result<Option<Credential>> {
        Ok(self.0.clone())
    }
}

fn stored(input: &Value) -> Arc<dyn CredentialLookup> {
    let credential = input["runtimeKey"]
        .as_str()
        .filter(|key| !key.is_empty())
        .map(|key| Credential::personal(key.into()))
        .or_else(|| decode(&input["credential"]));
    Arc::new(Stored(credential))
}

fn provider(input: &Value) -> DiscreteStackProvider {
    create_discrete_stack_provider(
        Arc::new(FakeRuntime::new(&input["env"])),
        Some(stored(input)),
    )
}

fn options(input: &Value) -> StreamOptions {
    decode::<Option<_>>(&input["options"]).unwrap_or_default()
}

struct Actions;
#[async_trait]
impl HostActions for Actions {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}

async fn register(extension: &DiscreteStackExtension, runtime: Arc<FakeRuntime>) -> Runner {
    let mut runner = Runner::default();
    assert!(matches!(
        runner
            .load(extension, &[], Binding::new(runtime, Arc::new(Actions)))
            .await
            .unwrap(),
        LoadResult::Loaded
    ));
    runner
}

#[tokio::test]
async fn registers_only_the_native_provider() {
    let fixture = fixture();
    let input = &fixture["authCases"][7]["input"];
    for entry in fixture["entries"].as_array().unwrap() {
        let runtime = Arc::new(FakeRuntime::new(&input["env"]));
        let extension = match entry["entry"].as_str().unwrap() {
            "default" => DiscreteStackExtension::default(),
            "factory" => DiscreteStackExtension::with_credentials(stored(input)),
            _ => panic!("unknown extension entry"),
        };
        assert!(extension.config_definition().is_none());
        assert!(extension.service_requirements().required.is_empty());
        assert!(extension.service_requirements().optional.is_empty());
        let runner = register(&extension, runtime.clone()).await;
        assert!(runner.tools().is_empty());
        assert!(runner.commands().is_empty());
        assert!(runner.capabilities().is_empty());
        assert_eq!(runner.execution_contributions().count(), 0);
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let registry = runner.model_registry(Arc::new(ModelRegistry::load(temp.path())));
        let models = registry.get_all();
        let provider = create_discrete_stack_provider(runtime, None);
        bytes(
            &json!([{
                "id": provider.id(), "name": provider.name(), "modelIds": models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), "loginName": LOGIN_NAME,
            }]),
            &entry["providers"],
            "provider registry",
        );
        assert!(models.iter().all(|model| model.provider == provider.id()));
        let expected = if entry["entry"] == "factory" {
            DISCRETESTACK_PROVIDER_BASE_URL
        } else {
            DISCRETESTACK_USER_BASE_URL
        };
        let auth = registry
            .get_provider_auth(provider.id())
            .await
            .unwrap()
            .unwrap();
        let resolved = provider
            .resolve_discrete_stack_auth(&StreamOptions {
                api_key: auth.api_key,
                env: auth.env,
                ..Default::default()
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resolved.auth.base_url, expected);
        assert_eq!(registry.get_available().await.unwrap(), models);
    }
}

fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn model_data_and_package_attribution() {
    let fixture = fixture();
    let data = &fixture["data"];
    for (actual, key) in [
        (DISCRETESTACK_PROVIDER_ID, "id"),
        (DISCRETESTACK_PROVIDER_NAME, "name"),
        (DISCRETESTACK_API_KEY_ENV, "keyVar"),
        (DISCRETESTACK_KEY_TYPE_ENV, "typeVar"),
    ] {
        assert_eq!(actual, data[key]);
    }
    assert_eq!(DISCRETESTACK_USER_BASE_URL, data["baseUrls"]["user"]);
    assert_eq!(
        DISCRETESTACK_PROVIDER_BASE_URL,
        data["baseUrls"]["provider"]
    );
    for (i, model) in DISCRETESTACK_MODELS.iter().enumerate() {
        assert_eq!(*model, decode(&data["models"][i]));
        let levels: Vec<_> = model
            .thinking_level_map
            .as_ref()
            .unwrap()
            .iter()
            .filter_map(|(level, effort)| effort.as_ref().map(|_| level))
            .collect();
        bytes(&levels, &data["levels"][i], &model.id);
        assert_eq!(model.context_window + model.max_tokens, 1_048_576.);
    }
    let manifest = include_str!("../Cargo.toml");
    assert!(manifest.contains("name = \"felan-ext-discretestack\""));
    assert!(manifest.contains("license.workspace = true"));
    assert_eq!(
        include_str!("../LICENSE"),
        repository_text("original/packages/ext-discretestack/LICENSE")
    );
    assert_eq!(
        include_str!("../NOTICE"),
        repository_text("original/packages/ext-discretestack/NOTICE")
    );
}

#[tokio::test]
async fn credential_availability_and_resolution() {
    let fixture = fixture();
    for row in fixture["authCases"].as_array().unwrap() {
        let input = &row["input"];
        let expected = &row["expected"];
        let name = input["name"].as_str().unwrap();
        let runtime = Arc::new(FakeRuntime::new(&input["env"]));
        let lookup = stored(input);
        let provider = create_discrete_stack_provider(runtime.clone(), Some(lookup.clone()));
        bytes(
            &provider.check_auth().await.unwrap(),
            &expected["check"],
            name,
        );
        let runner = register(&DiscreteStackExtension::with_credentials(lookup), runtime).await;
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let registry = runner.model_registry(Arc::new(ModelRegistry::load(temp.path())));
        let available: Vec<_> = registry
            .get_available()
            .await
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        bytes(&available, &expected["available"], name);
        assert_eq!(
            registry.has_configured_auth(provider.id()).await.unwrap(),
            expected["status"]["configured"].as_bool().unwrap(),
            "{name}"
        );
        let opts = options(input);
        let resolved = provider.resolve_discrete_stack_auth(&opts).await;
        let model = provider.models().first().unwrap();
        let shared_auth = registry.get_api_key_and_headers(model, &opts).await;
        if let Some(error) = expected["error"]["message"].as_str() {
            assert_eq!(resolved.err().as_deref(), Some(error), "{name}");
            assert_eq!(shared_auth.err().as_deref(), Some(error), "{name}");
            assert_eq!(expected["error"]["cause"], INVALID_KEY_TYPE);
        } else {
            let resolved = resolved.unwrap();
            bytes(&resolved, &expected["auth"], name);
            let shared = shared_auth.unwrap();
            if let Some(resolved) = resolved {
                assert_eq!(shared.api_key, Some(resolved.auth.api_key), "{name}");
                assert_eq!(shared.env, resolved.env, "{name}");
            } else {
                assert!(shared.api_key.is_none() && shared.env.is_empty(), "{name}");
            }
        }
    }
}

#[tokio::test]
async fn login_returns_a_personal_credential_and_environment_changes_are_visible() {
    let fixture = fixture();
    let expected = &fixture["login"];
    let mut prompts = Vec::new();
    let fake_key = expected["credential"]["key"].as_str().unwrap().to_owned();
    let credential = login(|prompt| {
        prompts.push(prompt);
        std::future::ready(Ok(fake_key))
    })
    .await
    .unwrap();
    bytes(&prompts, &expected["prompts"], "login prompts");
    bytes(&credential, &expected["credential"], "login credential");
    bytes(
        &credential,
        &expected["persisted"],
        "stored credential shape",
    );
    let failed = login(|_| std::future::ready(Err("Cancelled".into()))).await;
    assert_eq!(failed.err().as_deref(), Some("Cancelled"));

    let provider_env = &fixture["chatCases"][1]["input"]["env"];
    let reopened = create_discrete_stack_provider(
        Arc::new(FakeRuntime::new(provider_env)),
        Some(Arc::new(Stored(Some(credential)))),
    );
    bytes(
        &reopened
            .resolve_discrete_stack_auth(&StreamOptions::default())
            .await
            .unwrap(),
        &expected["auth"],
        "reopened auth",
    );
    let runtime = Arc::new(FakeRuntime::new(&Value::Null));
    let pending = create_discrete_stack_provider(runtime.clone(), None);
    assert!(!pending.configured().await.unwrap());
    *runtime.env.lock().unwrap() = decode(&fixture["chatCases"][0]["input"]["env"]);
    let refresh = &fixture["afterRefresh"];
    bytes(
        &pending.check_auth().await.unwrap(),
        &refresh["check"],
        "refreshed check",
    );
    bytes(
        &pending
            .resolve_discrete_stack_auth(&StreamOptions::default())
            .await
            .unwrap(),
        &refresh["auth"],
        "refreshed auth",
    );
    assert_eq!(
        pending.configured().await.unwrap(),
        refresh["status"]["configured"].as_bool().unwrap()
    );
}

struct Loopback {
    address: SocketAddr,
    origin: Arc<Mutex<Option<String>>>,
    client: reqwest::Client,
}

impl StreamFn for Loopback {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        mut options: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        let target = reqwest::Url::parse(&model.base_url).unwrap();
        *self.origin.lock().unwrap() = Some(target.origin().ascii_serialization());
        let mut model = model.clone();
        model.base_url = format!("http://{}{}", self.address, target.path());
        options.http_client = Some(self.client.clone());
        OpenAiCompletions.stream(&model, context, options)
    }
}

async fn capture(
    listener: TcpListener,
    response: &str,
    origin: Arc<Mutex<Option<String>>>,
) -> Value {
    let (socket, _) = listener.accept().await.unwrap();
    let mut socket = BufReader::new(socket);
    let mut line = String::new();
    socket.read_line(&mut line).await.unwrap();
    let mut request_line = line.split_whitespace();
    let method = request_line.next().unwrap().to_owned();
    let path = request_line.next().unwrap().to_owned();
    let mut headers = IndexMap::new();
    loop {
        line.clear();
        assert!(socket.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    let mut body = vec![0; headers["content-length"].parse().unwrap()];
    socket.read_exact(&mut body).await.unwrap();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
        response.len()
    );
    socket.write_all(reply.as_bytes()).await.unwrap();
    let origin = origin.lock().unwrap().take().unwrap();
    json!({
        "method": method, "url": format!("{origin}{path}"),
        "headers": {
            "authorization": headers.get("authorization"),
            "x-session-id": headers.get("x-session-id"),
            "x-session-affinity": headers.get("x-session-affinity"),
            "session_id": headers.get("session_id"),
        },
        "body": String::from_utf8(body).unwrap(),
    })
}

#[tokio::test]
async fn streams_recorded_chat_requests_through_the_completions_adapter() {
    let fixture = fixture();
    let context = decode(&fixture["context"]);
    let sse = fixture["sse"].as_str().unwrap();
    let client = felan_tls::http_client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for row in fixture["chatCases"].as_array().unwrap() {
        let input = &row["input"];
        let name = input["name"].as_str().unwrap();
        let provider = provider(input);
        let model = provider
            .models()
            .iter()
            .find(|m| m.id == input["model"])
            .unwrap();
        let mut opts = options(input);
        opts.env.insert("PI_CACHE_RETENTION".into(), "short".into());
        if input["replayAuth"] == true {
            let auth = provider.resolve_auth(model, &opts).await.unwrap();
            opts.api_key = auth.api_key;
            opts.env.extend(auth.env);
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Arc::new(Mutex::new(None));
        let mut stream = provider.stream_using(
            model,
            &context,
            opts,
            Loopback {
                address: listener.local_addr().unwrap(),
                origin: origin.clone(),
                client: client.clone(),
            },
        );
        let requests = row["requests"].as_array().unwrap();
        let deadline = Duration::from_secs(30);
        if requests.is_empty() {
            let event = tokio::time::timeout(deadline, stream.next())
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(event, AssistantMessageEvent::Error { .. }),
                "{name}"
            );
            assert!(
                origin.lock().unwrap().is_none(),
                "{name} tried to contact the model"
            );
        } else {
            assert_eq!(requests.len(), 1);
            let request = tokio::time::timeout(deadline, capture(listener, sse, origin))
                .await
                .unwrap_or_else(|_| panic!("no request for {name}"));
            bytes(&request, &requests[0], name);
        }
        let result = tokio::time::timeout(deadline, stream.result())
            .await
            .unwrap()
            .unwrap();
        let mut actual = json!({"stopReason": result.stop_reason, "content": result.content});
        if let Some(error) = result.error_message {
            actual["errorMessage"] = error.into();
        }
        bytes(&actual, &row["result"], name);
    }
}

#[tokio::test]
async fn cancellation_interrupts_a_pending_credential_read() {
    struct Pending(Arc<tokio::sync::Notify>);
    #[async_trait]
    impl CredentialLookup for Pending {
        async fn read(&self) -> Result<Option<Credential>> {
            self.0.notify_one();
            std::future::pending().await
        }
    }
    let runtime = Arc::new(FakeRuntime::new(&Value::Null));
    let started = Arc::new(tokio::sync::Notify::new());
    let provider =
        create_discrete_stack_provider(runtime, Some(Arc::new(Pending(started.clone()))));
    let opts = StreamOptions::default();
    let signal = opts.signal.clone();
    let mut stream = provider
        .stream(&provider.models()[0], &Context::default(), opts)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), started.notified())
        .await
        .unwrap();
    signal.cancel();
    let event = tokio::time::timeout(Duration::from_secs(30), stream.next())
        .await
        .unwrap()
        .unwrap();
    let AssistantMessageEvent::Error { reason, error } = event else {
        panic!("expected a setup error")
    };
    assert_eq!(reason, StopReason::Aborted);
    assert_eq!(
        error.error_message.as_deref(),
        Some("This operation was aborted")
    );
    assert!(stream.next().await.is_none());
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_node_oracle() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    let output = Command::new("node")
        .arg(script)
        .env_remove("NODE_OPTIONS")
        .output();
    match output {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            eprintln!("Skipping live DiscreteStack oracle: Node is missing.")
        }
        result => {
            let output = result.unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            print!("{}", String::from_utf8_lossy(&output.stdout));
        }
    }
}

#[test]
fn native_model_overlays_match_pi_registry() {
    let cases = felan_json::parse(include_str!("../tests/overlays.json")).unwrap();
    let runtime = Arc::new(FakeRuntime::new(&Value::Null));
    let mut provider = create_discrete_stack_provider(runtime, None);
    let temp = tempfile::tempdir().unwrap();
    for (index, case) in cases.as_array().unwrap().iter().enumerate() {
        let path = temp.path().join(format!("models-{index}.json"));
        if let Some(overlay) = case.get("overlay") {
            let json = json!({"providers": { DISCRETESTACK_PROVIDER_ID: overlay }});
            std::fs::write(&path, felan_json::to_string(&json)).unwrap();
        }
        let catalog = felan_catalog::registry::ModelRegistry::load(&path);
        assert_eq!(
            json!(provider.apply_model_overlays(&catalog).err()),
            case["error"],
            "{}",
            case["name"]
        );
        bytes(
            &provider.models(),
            &case["models"],
            case["name"].as_str().unwrap(),
        );
    }
}
