pub(super) mod discovery;

use super::{ImageModels, LocalNativeModelProvider, Result, fail};
use async_trait::async_trait;
use felan_auth::{
    HttpRuntime, OAuthRuntime,
    resolve::{Resolver, oauth_auth, remember_command, remembered_command},
    storage::AuthStorage,
};
use felan_catalog::{
    account_allows_model,
    host::{FileModelsStore, ModelsCache},
    registry::{ModelRegistry, RequestAuth as CatalogAuth, RequestAuthInput},
};
use felan_extension::{
    providers::{ModelProvider, ModelRuntime},
    services::{AssistantImages, ImageModelInfo, ImagesContext},
};
use felan_models::{
    AssistantMessageEventStream, CancellationToken, Context, EventSender, Model, ModelReference,
    OpenAiCompletions, ProviderHeaders, RequestAuth, StreamFn, StreamOptions,
};
use felan_models_anthropic::AnthropicMessages;
use felan_models_bedrock::Bedrock;
use felan_models_classifiers::{
    ClassifierRequestResolver, ModelsClient, ProviderModel, RequestOptions, RuntimeClassifier,
    available_classifiers, available_image_models, select_classifier,
};
use felan_models_google::{GENERATIVE_AI, GoogleModels, VERTEX};
use felan_models_mistral::MistralConversations;
use felan_models_pi_messages::PiMessages;
use felan_models_responses::{OpenAiResponses, ResponsesOptions};
use felan_runtime::{AgentRuntime, Classifier, ExecOptions};
use futures::StreamExt;
use indexmap::{IndexMap, IndexSet};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

#[derive(Clone)]
pub(super) struct LocalModels(Arc<Models>);

struct Models {
    catalog: Arc<ModelRegistry>,
    native: Option<NativeProvider>,
    llama: bool,
    storage: Arc<AuthStorage>,
    oauth: Arc<Resolver>,
    runtime: Arc<dyn AgentRuntime>,
    responses: OpenAiResponses,
    websocket_connect_timeout_ms: Option<u64>,
    anthropic: AnthropicMessages,
    adapters: Adapters,
    bedrock_sessions: Mutex<IndexSet<String>>,
}

#[derive(Clone, Default)]
pub(super) struct Adapters {
    google: GoogleModels,
    bedrock: Bedrock,
    pub(super) http: Option<Arc<crate::network::HttpSettings>>,
    stream_client: Arc<felan_tls::PerRuntime<std::result::Result<reqwest::Client, String>>>,
    typed: Arc<OnceLock<std::result::Result<ModelsClient, String>>>,
    catalogs: Option<Arc<Mutex<Option<CachedCatalog>>>>,
}

struct CachedCatalog {
    path: PathBuf,
    config: Option<[u8; 32]>,
    store: Option<[u8; 32]>,
    catalog: Weak<ModelRegistry>,
}

impl Adapters {
    pub(super) fn new(http: Option<Arc<crate::network::HttpSettings>>) -> Self {
        Self {
            http,
            catalogs: Some(Arc::default()),
            ..Self::default()
        }
    }

    pub(super) fn with_private_catalog(mut self) -> Self {
        self.catalogs = None;
        self
    }

    fn catalog(&self, path: &Path, store: Option<&ModelsCache>) -> Arc<ModelRegistry> {
        let Some(catalogs) = &self.catalogs else {
            return Arc::new(ModelRegistry::load_with_store(path, store));
        };
        let bytes = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound && store.is_none() => None,
            Err(_) => return Arc::new(ModelRegistry::load_with_store(path, store)),
        };
        let config = bytes.as_ref().map(|bytes| Sha256::digest(bytes).into());
        let store_digest = store
            .cloned()
            .map(|store| Sha256::digest(store.into_json()).into());
        let mut cached = catalogs.lock().unwrap();
        if let Some(previous) = &*cached
            && previous.path == path
            && previous.config == config
            && previous.store == store_digest
            && let Some(catalog) = previous.catalog.upgrade()
        {
            return catalog;
        }
        let catalog = Arc::new(match bytes {
            Some(bytes) => {
                ModelRegistry::from_json_with_store(&String::from_utf8_lossy(&bytes), path, store)
            }
            None => ModelRegistry::default(),
        });
        *cached = Some(CachedCatalog {
            path: path.into(),
            config,
            store: store_digest,
            catalog: Arc::downgrade(&catalog),
        });
        catalog
    }
}

fn same_origin_redirects(limit: usize) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() < limit
            && attempt
                .previous()
                .first()
                .is_some_and(|url| url.origin() == attempt.url().origin())
        {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

impl Drop for Models {
    fn drop(&mut self) {
        let sessions = self
            .bedrock_sessions
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for id in sessions.iter() {
            self.adapters.bedrock.clear_session(Some(id));
        }
    }
}

#[derive(Clone)]
struct NativeProvider {
    provider: Arc<dyn ModelProvider>,
    definition: Value,
    api_key_env: &'static str,
    overlay: Option<Arc<[Model]>>,
}

impl NativeProvider {
    fn apply_overlays(&mut self, catalog: &ModelRegistry) {
        self.overlay = catalog
            .overlay_native_models(self.provider.id(), self.provider.models())
            .ok()
            .flatten()
            .map(Arc::from);
    }

    fn models(&self) -> &[Model] {
        self.overlay
            .as_deref()
            .unwrap_or_else(|| self.provider.models())
    }
}

impl LocalModels {
    pub(super) fn load(
        agent_dir: &Path,
        runtime: Arc<dyn AgentRuntime>,
        native: Option<&LocalNativeModelProvider>,
        adapters: Adapters,
    ) -> Result<Self> {
        let http = Arc::new(HttpRuntime::new().map_err(|e| fail(e.to_string()))?);
        Ok(Self::with_oauth(agent_dir, runtime, http, native, adapters))
    }

    pub(super) fn http(&self) -> Option<&crate::network::HttpSettings> {
        self.0.adapters.http.as_deref()
    }

    pub(super) fn set_websocket_timeout(&mut self, settings: &Value) -> Result<()> {
        if let Some(value) = settings.get("websocketConnectTimeoutMs") {
            let ms = crate::network::parse_timeout(value)
                .ok_or_else(|| fail("Invalid websocketConnectTimeoutMs setting"))?;
            let models = Arc::get_mut(&mut self.0)
                .ok_or_else(|| fail("Model runtime is already in use."))?;
            models.websocket_connect_timeout_ms = Some(ms);
        }
        Ok(())
    }

    pub(super) fn enable_llama(&mut self, agent_dir: &Path) -> Result<()> {
        let models =
            Arc::get_mut(&mut self.0).ok_or_else(|| fail("Model runtime is already in use."))?;
        let stored = discovery::read_llama_store(agent_dir, &agent_dir.join("models-store.json"))
            .ok()
            .flatten();
        let restored = discovery::restore_llama(stored.as_ref());
        let catalog = Arc::get_mut(&mut models.catalog)
            .ok_or_else(|| fail("Model catalog is already in use."))?;
        catalog.insert_session_provider(
            super::llama::ID,
            serde_json::json!({"id":super::llama::ID,"name":"llama.cpp", "auth":{"apiKey":{"name":"llama.cpp server"}}}),
            restored.chat.into_iter().chain(restored.classifiers).collect(),
        ).map_err(fail)?;
        models.llama = true;
        Ok(())
    }

    pub(super) async fn classifier(
        &self,
        configured: &str,
    ) -> (Option<Arc<dyn Classifier>>, Vec<&'static str>) {
        let discovered = async {
            let authenticated = self
                .0
                .authenticated_providers("classifier", None, &CancellationToken::new())
                .await?;
            let models = available_classifiers(&self.0.catalog, &authenticated);
            let selection = select_classifier(&models, configured);
            let classifier: Option<Arc<dyn Classifier>> = if let Some(model) = selection.model {
                Some(Arc::new(RuntimeClassifier::new(
                    self.0.typed_client()?.clone(),
                    model.clone(),
                    Arc::new(self.clone()),
                )))
            } else {
                None
            };
            Ok::<_, String>((classifier, selection.warnings))
        }
        .await;
        discovered.unwrap_or_else(|_| (None, vec!["Classifier model discovery failed; classifier features will use their normal fallbacks."]))
    }

    fn with_oauth(
        agent_dir: &Path,
        runtime: Arc<dyn AgentRuntime>,
        http: Arc<dyn OAuthRuntime>,
        native: Option<&LocalNativeModelProvider>,
        adapters: Adapters,
    ) -> Self {
        let store_path = agent_dir.join("models-store.json");
        let store = FileModelsStore::new(&store_path);
        let cache = store_path.exists().then(|| store.load().ok()).flatten();
        let storage = Arc::new(AuthStorage::new(agent_dir.join("auth.json")));
        let models_path = agent_dir.join("models.json");
        let legacy = storage.legacy_radius_configs().unwrap_or_default();
        let catalog = if legacy.is_empty() {
            adapters.catalog(&models_path, cache.as_ref())
        } else {
            let (catalog, imports) = ModelRegistry::load_with_legacy_radius(
                models_path,
                cache.as_ref(),
                &legacy,
                http.now().try_into().unwrap_or_default(),
            );
            if !imports.is_empty() && local_models_store_path(agent_dir, &store_path) {
                let _ = store.write_missing(imports);
            }
            Arc::new(catalog)
        };
        let native = native.map(|native| {
            let provider = (native.create)(runtime.clone());
            let definition = serde_json::json!({"id": provider.id(), "name": native.name,
                    "auth": {"apiKey": {"name": native.api_key_name}}});
            let mut native = NativeProvider {
                provider,
                definition,
                api_key_env: native.api_key_env,
                overlay: None,
            };
            native.apply_overlays(&catalog);
            native
        });
        Self(Arc::new(Models {
            catalog,
            llama: false,
            native,
            oauth: Arc::new(Resolver::new(storage.clone(), http)),
            storage,
            runtime,
            responses: OpenAiResponses::default(),
            websocket_connect_timeout_ms: None,
            anthropic: AnthropicMessages::default(),
            adapters,
            bedrock_sessions: Mutex::default(),
        }))
    }
}

fn local_models_store_path(agent_dir: &Path, path: &Path) -> bool {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => {
            let Ok(root) = agent_dir.canonicalize() else {
                return false;
            };
            path.canonicalize()
                .is_ok_and(|path| path.parent() == Some(&root))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => agent_dir.is_dir(),
        _ => false,
    }
}

impl Models {
    fn native_provider(&self, id: &str) -> Option<&NativeProvider> {
        self.native.as_ref().filter(|p| p.provider.id() == id)
    }

    async fn catalog_auth(
        &self,
        model: &Model,
        input: RequestAuthInput<'_>,
        signal: &felan_models::CancellationToken,
    ) -> std::result::Result<Option<CatalogAuth>, String> {
        self.catalog_auth_for(&self.catalog, model, input, signal)
            .await
    }

    async fn catalog_auth_for(
        &self,
        catalog: &ModelRegistry,
        model: &Model,
        input: RequestAuthInput<'_>,
        signal: &CancellationToken,
    ) -> std::result::Result<Option<CatalogAuth>, String> {
        if self.llama && model.provider == super::llama::ID {
            return super::llama::resolve_auth(input.credential, input.env)
                .map(|auth| auth.map(|auth| auth.request));
        }
        let input = RequestAuthInput {
            adc_exists: model.provider == "google-vertex" && vertex_adc_exists(input),
            ..input
        };
        let mut results = IndexMap::<String, Option<String>>::new();
        loop {
            let (resolved, next) = {
                let needed = Mutex::new(None);
                let lookup = |command: &str| match results.get(command) {
                    Some(output) => output.clone(),
                    None => {
                        needed
                            .lock()
                            .unwrap()
                            .get_or_insert_with(|| command.to_owned());
                        None
                    }
                };
                let resolved = catalog.resolve_auth(
                    model,
                    RequestAuthInput {
                        command: Some(&lookup),
                        ..input
                    },
                );
                (resolved, needed.into_inner().unwrap())
            };
            let Some(command) = next else {
                return resolved.map(|auth| {
                    cloudflare_chat_auth(
                        model,
                        cloudflare_classifier_auth(model, auth, input),
                        input,
                    )
                });
            };
            if let Some(remembered) = remembered_command(&command) {
                results.insert(command, remembered);
                continue;
            }
            let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
            let flag = if cfg!(windows) { "/c" } else { "-c" };
            let output = self
                .runtime
                .exec(
                    shell,
                    &[flag.into(), command.clone()],
                    &ExecOptions {
                        timeout: Some(10_000),
                        max_buffer: Some(1024 * 1024),
                        signal: Some(signal.clone()),
                        ..Default::default()
                    },
                )
                .await
                .ok()
                .filter(|o| o.code == 0 && !o.killed && o.truncated != Some(true))
                .map(|o| o.stdout);
            // An interrupted request says nothing about the command, so it is not remembered.
            let value = if signal.is_cancelled() {
                None
            } else {
                remember_command(&command, output.as_deref())
            };
            results.insert(command, value);
        }
    }

    fn stored_oauth_auth(&self, id: &str, credential: &Value) -> Option<CatalogAuth> {
        let (implementation, _) = self.catalog.oauth_route(id)?;
        serde_json::from_value(oauth_auth(implementation, credential).ok()?).ok()
    }

    async fn current_oauth(
        &self,
        id: &str,
        credential: Value,
    ) -> felan_auth::Result<Option<Value>> {
        let Some((implementation, gateway)) = self.catalog.oauth_route(id) else {
            return Ok(None);
        };
        let options = gateway.map_or(
            Value::Null,
            |gateway| serde_json::json!({"gateway": gateway}),
        );
        self.oauth
            .current_oauth(id, implementation, credential, None, &options)
            .await
    }

    async fn request_auth(
        &self,
        model: &Model,
        options: &StreamOptions,
    ) -> std::result::Result<CatalogAuth, String> {
        let provider = &model.provider;
        let env = environment();
        let credential = self
            .storage
            .read(provider)
            .await
            .map_err(|e| e.to_string())?;
        let methods = self.catalog.provider(provider).and_then(|p| p.get("auth"));
        let explicit = options
            .api_key
            .as_deref()
            .filter(|_| methods.is_some_and(|auth| auth.get("apiKey").is_some()));
        let oauth = match &credential {
            Some(c)
                if c["type"] == "oauth"
                    && explicit.is_none()
                    && methods.is_some_and(|auth| auth.get("oauth").is_some()) =>
            {
                self.current_oauth(provider, c.clone())
                    .await
                    .map_err(|e| e.to_string())?
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| e.to_string())?
            }
            _ => None,
        };
        let input = RequestAuthInput {
            env: Some(&env),
            credential: credential.as_ref(),
            oauth_auth: oauth.as_ref(),
            api_key: explicit,
            request_env: (!options.env.is_empty()).then_some(&options.env),
            ..Default::default()
        };
        let mut auth = self
            .catalog_auth(model, input, &options.signal)
            .await
            .map_err(|_| format!("API key auth failed for provider {provider}"))?
            .ok_or_else(|| format!("Provider is not configured: {provider}"))?;
        if model.api == "bedrock-converse-stream"
            && auth.api_key.as_deref() == Some("<authenticated>")
        {
            auth.api_key = None;
        }
        if matches!(model.api.as_str(), VERTEX | "bedrock-converse-stream")
            && let Some(env) = &mut auth.env
        {
            env.extend(
                options
                    .env
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone())),
            );
        }
        Ok(auth)
    }

    async fn forward(
        &self,
        model: &mut Model,
        ctx: &Context,
        mut options: StreamOptions,
        sender: &EventSender,
    ) -> std::result::Result<(), String> {
        let auth = tokio::select! {
            biased;
            _ = options.signal.cancelled() => return Err("This operation was aborted".into()),
            auth = self.request_auth(model, &options) => auth?,
        };
        if let Some(base_url) = auth.base_url {
            model.base_url = base_url;
        }
        options.api_key = auth.api_key;
        if let Some(mut env) = auth.env {
            if is_cloudflare_chat(model) {
                env.extend(std::mem::take(&mut options.env));
            }
            options.env = env;
        }
        let mut headers: IndexMap<_, _> = auth
            .headers
            .into_iter()
            .map(|(k, v)| (k, Some(v)))
            .collect();
        if model.provider == "cloudflare-ai-gateway" && is_cloudflare_chat(model) {
            for name in ["Authorization", "x-api-key"] {
                if !headers.keys().any(|key| key.eq_ignore_ascii_case(name)) {
                    headers.insert(name.into(), None);
                }
            }
        }
        if (matches!(model.provider.as_str(), "opencode" | "opencode-go")
            || model.base_url.starts_with("https://opencode.ai/"))
            && let Some(sid) = options.session_id.as_ref().filter(|id| !id.is_empty())
            && !headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("x-opencode-session"))
        {
            headers.insert("x-opencode-session".into(), Some(sid.clone()));
        }
        options.headers = apply_headers(model, headers, &mut options).await?;
        if is_cloudflare_chat(model) {
            for name in ["CLOUDFLARE_ACCOUNT_ID", "CLOUDFLARE_GATEWAY_ID"] {
                let placeholder = format!("{{{name}}}");
                if let Some(value) = options.env.get(name)
                    && model.base_url.contains(&placeholder)
                {
                    model.base_url = model.base_url.replace(&placeholder, value);
                }
            }
        }
        if let Some(http) = &self.adapters.http {
            options.http_client = Some(self.adapters.stream_client.get_or_init(|| {
                http.configure(felan_tls::http_client_builder().redirect(same_origin_redirects(10)))
                    .build()
                    .map_err(|error| error.to_string())
            })?);
        }
        let mut stream = if model.api == "openai-codex-responses" {
            let mut options = ResponsesOptions::from(options);
            options.websocket_connect_timeout_ms = self.websocket_connect_timeout_ms;
            self.responses.stream_with_options(model, ctx, options)?
        } else {
            self.adapter(model, &options)?.stream(model, ctx, options)?
        };
        while let Some(event) = stream.next().await {
            sender.push(event);
        }
        Ok(())
    }

    fn adapter(
        &self,
        model: &Model,
        options: &StreamOptions,
    ) -> std::result::Result<&dyn StreamFn, String> {
        Ok(match model.api.as_str() {
            "openai-completions" => &OpenAiCompletions,
            "openai-responses" | "azure-openai-responses" => &self.responses,
            "anthropic-messages" => &self.anthropic,
            GENERATIVE_AI | VERTEX => &self.adapters.google,
            "bedrock-converse-stream" => {
                if let Some(id) = &options.session_id {
                    self.bedrock_sessions.lock().unwrap().insert(id.clone());
                }
                &self.adapters.bedrock
            }
            "mistral-conversations" => &MistralConversations,
            "pi-messages" => &PiMessages,
            api => return Err(format!("No API provider registered for api: {api}")),
        })
    }
}

async fn apply_headers(
    model: &Model,
    mut headers: ProviderHeaders,
    options: &mut StreamOptions,
) -> std::result::Result<ProviderHeaders, String> {
    for (key, value) in std::mem::take(&mut options.headers) {
        headers.retain(|name, _| !name.eq_ignore_ascii_case(&key));
        headers.insert(key, value);
    }
    // The extension hook sees credential and caller headers before the adapter adds its own.
    if let Some(hook) = options.on_headers.take() {
        headers = hook(headers, model.clone()).await?;
    }
    Ok(headers)
}

fn cloudflare_classifier_auth(
    model: &Model,
    auth: Option<CatalogAuth>,
    input: RequestAuthInput<'_>,
) -> Option<CatalogAuth> {
    let mut auth = auth?;
    if model.api != "cloudflare-workers-ai-system-one" {
        return Some(auth);
    }
    let env = auth.env.get_or_insert_with(Default::default);
    for name in ["CLOUDFLARE_ACCOUNT_ID", "CLOUDFLARE_GATEWAY_ID"] {
        let value = input
            .request_env
            .and_then(|env| env.get(name).map(String::as_str))
            .or_else(|| input.credential.and_then(|c| c["env"][name].as_str()))
            .or_else(|| env_setting(input.env, name));
        match value.filter(|v| !v.is_empty()) {
            Some(value) => {
                env.insert(name.into(), value.into());
            }
            None if name == "CLOUDFLARE_ACCOUNT_ID" => return None,
            None => {
                env.shift_remove(name);
            }
        }
    }
    Some(auth)
}

fn is_cloudflare_chat(model: &Model) -> bool {
    matches!(
        (model.provider.as_str(), model.api.as_str()),
        ("cloudflare-workers-ai", "openai-completions")
            | (
                "cloudflare-ai-gateway",
                "anthropic-messages" | "openai-completions" | "openai-responses"
            )
    )
}

fn cloudflare_chat_auth(
    model: &Model,
    auth: Option<CatalogAuth>,
    input: RequestAuthInput<'_>,
) -> Option<CatalogAuth> {
    let mut auth = auth?;
    if !is_cloudflare_chat(model) {
        return Some(auth);
    }
    let gateway = model.provider == "cloudflare-ai-gateway";
    let request = input.api_key.and(input.request_env);
    let stored = input.credential.filter(|_| input.api_key.is_none());
    let resolve = |name| {
        request
            .and_then(|env| env.get(name).map(String::as_str))
            .or_else(|| stored.and_then(|credential| credential["env"][name].as_str()))
            .or_else(|| input.env.and_then(|env| env.get(name).map(String::as_str)))
            .filter(|value| !value.is_empty())
    };
    let mut env = IndexMap::new();
    let account = "CLOUDFLARE_ACCOUNT_ID";
    env.insert(account.into(), resolve(account)?.into());
    if gateway {
        let name = "CLOUDFLARE_GATEWAY_ID";
        env.insert(name.into(), resolve(name)?.into());
        let key = auth.api_key.take()?;
        if !auth
            .headers
            .keys()
            .any(|name| name.eq_ignore_ascii_case("cf-aig-authorization"))
        {
            auth.headers
                .insert("cf-aig-authorization".into(), format!("Bearer {key}"));
        }
    }
    auth.env = Some(env);
    Some(auth)
}

pub(super) fn classifier_setting(settings: &Value) -> Result<String> {
    let Some(group) = settings.get("felanClassifier") else {
        return Ok("auto".into());
    };
    if !group.is_object() {
        return Err(fail("felanClassifier must be an object"));
    }
    let Some(value) = group.get("model") else {
        return Ok("auto".into());
    };
    let value = value
        .as_str()
        .filter(|value| {
            value.len() <= felan_protocol::limits::ID_BYTES
                && !value.bytes().any(|b| b.is_ascii_control())
        })
        .map(felan_engine::prompt::trim);
    if value == Some("auto") {
        return Ok("auto".into());
    }
    value
        .and_then(felan_engine::tiers::parse_reference)
        .map(|r| format!("{}/{}", r.provider, r.id))
        .ok_or_else(|| fail("felanClassifier.model must be \"auto\" or an exact provider/model-id"))
}

fn auth_model(model: &ProviderModel) -> Model {
    Model {
        rank: model.rank,
        label: model.label.clone(),
        provider: model.provider.clone(),
        id: model.id.clone(),
        name: model.name.clone(),
        api: model.api.clone(),
        base_url: model.base_url.clone(),
        headers: (!model.headers.is_empty()).then(|| model.headers.clone()),
        r#type: Some(model.kind.clone()),
        context_window: model.context_window.unwrap_or_default(),
        input: model.input.clone(),
        cost: model.cost.clone(),
        reasoning: false,
        thinking_level_map: None,
        max_tokens: 0.,
        input_limits: None,
        prompt_cache: None,
        sampling_params: None,
        sampling_params_by_thinking_level: None,
        compat: None,
    }
}

impl Models {
    fn typed_client(&self) -> std::result::Result<&ModelsClient, String> {
        self.adapters
            .typed
            .get_or_init(|| {
                match &self.adapters.http {
                    Some(http) => http
                        .configure(
                            felan_tls::http_client_builder()
                                .referer(false)
                                .redirect(same_origin_redirects(20)),
                        )
                        .build()
                        .map(ModelsClient::with_client),
                    None => ModelsClient::new(),
                }
                .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(ToString::to_string)
    }

    async fn authenticated_providers(
        &self,
        kind: &str,
        provider: Option<&str>,
        signal: &CancellationToken,
    ) -> std::result::Result<IndexMap<String, Value>, String> {
        let mut credentials = self.storage.snapshot().await.map_err(|e| e.to_string())?;
        let env = environment();
        let mut authenticated = IndexMap::new();
        for id in self
            .catalog
            .providers()
            .filter(|id| provider.is_none_or(|p| p == *id))
        {
            let Some(model) = self
                .catalog
                .provider_models(id)
                .iter()
                .filter(|model| model["type"] == kind)
                .find_map(|model| ProviderModel::deserialize(model).ok())
            else {
                continue;
            };
            let credential = credentials.shift_remove(id);
            let oauth = credential
                .as_ref()
                .filter(|c| c["type"] == "oauth")
                .and_then(|c| self.stored_oauth_auth(id, c));
            let input = RequestAuthInput {
                env: Some(&env),
                credential: credential.as_ref(),
                oauth_auth: oauth.as_ref(),
                ..Default::default()
            };
            if self
                .catalog_auth(&auth_model(&model), input, signal)
                .await
                .is_ok_and(|auth| auth.is_some())
            {
                authenticated.insert(id.into(), credential.unwrap_or_default());
            }
        }
        Ok(authenticated)
    }

    async fn image_models(
        &self,
        provider: Option<&str>,
        signal: &CancellationToken,
    ) -> std::result::Result<Vec<ProviderModel>, String> {
        let authenticated = self
            .authenticated_providers("image", provider, signal)
            .await?;
        Ok(available_image_models(&self.catalog, &authenticated))
    }

    async fn typed_request(
        &self,
        model: &ProviderModel,
        mut options: StreamOptions,
    ) -> std::result::Result<RequestOptions, String> {
        let mut subject = auth_model(model);
        let mut request = RequestOptions::from(self.request_auth(&subject, &options).await?);
        if let Some(base_url) = &request.base_url {
            subject.base_url.clone_from(base_url);
        }
        request.headers = apply_headers(&subject, request.headers, &mut options).await?;
        request.env.extend(options.env);
        request.identity = options.identity;
        Ok(request)
    }
}

#[async_trait]
impl ClassifierRequestResolver for LocalModels {
    async fn resolve(
        &self,
        model: &ProviderModel,
        signal: Option<&CancellationToken>,
    ) -> std::result::Result<RequestOptions, String> {
        self.0
            .typed_request(
                model,
                StreamOptions {
                    signal: signal.cloned().unwrap_or_default(),
                    ..Default::default()
                },
            )
            .await
    }
}

#[async_trait]
impl ImageModels for LocalModels {
    async fn available_images(
        &self,
        provider: Option<&str>,
        signal: &CancellationToken,
    ) -> felan_extension::Result<Vec<ImageModelInfo>> {
        Ok(self
            .0
            .image_models(provider, signal)
            .await?
            .iter()
            .map(ProviderModel::image_info)
            .collect())
    }

    async fn generate_images(
        &self,
        reference: &ModelReference,
        context: ImagesContext,
        signal: &CancellationToken,
    ) -> felan_extension::Result<AssistantImages> {
        let model = self
            .0
            .image_models(Some(&reference.provider), signal)
            .await?
            .into_iter()
            .find(|model| model.id == reference.id)
            .ok_or("Requested image model is unavailable in this session.")?;
        let options = self
            .0
            .typed_request(
                &model,
                StreamOptions {
                    signal: signal.clone(),
                    ..Default::default()
                },
            )
            .await?;
        Ok(self
            .0
            .typed_client()?
            .generate_images(&model, &context, &options, Some(signal))
            .await)
    }
}

fn vertex_adc_exists(input: RequestAuthInput<'_>) -> bool {
    let name = "GOOGLE_APPLICATION_CREDENTIALS";
    let selected = input
        .credential
        .filter(|c| c["type"] == "api_key")
        .and_then(|c| c["env"][name].as_str())
        .or_else(|| env_setting(input.request_env, name))
        .or_else(|| env_setting(input.env, name))
        .unwrap_or("~/.config/gcloud/application_default_credentials.json");
    if let Some(suffix) = selected.strip_prefix("~/") {
        let home = env_setting(
            input.env,
            if cfg!(windows) { "USERPROFILE" } else { "HOME" },
        );
        return home.is_some_and(|dir| Path::new(dir).join(suffix).is_file());
    }
    Path::new(selected).is_file()
}

fn env_setting<'a>(env: Option<&'a IndexMap<String, String>>, key: &str) -> Option<&'a str> {
    env?.get(key)
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
}

pub(super) fn environment() -> IndexMap<String, String> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

#[async_trait]
impl ModelRuntime for LocalModels {
    fn builtin_provider_order(&self, provider: &str) -> Option<usize> {
        let mut builtins = felan_catalog::builtin_catalog().providers();
        let count = builtins.len();
        if let Some(position) = builtins.position(|id| id == provider) {
            return Some(position);
        }
        if self
            .0
            .catalog
            .oauth_route(provider)
            .is_some_and(|(_, gateway)| gateway.is_some())
        {
            return self
                .configured_provider_order(provider)
                .map(|position| count + position);
        }
        None
    }

    fn configured_provider_order(&self, provider: &str) -> Option<usize> {
        self.0.catalog.providers().position(|id| id == provider)
    }

    fn models(&self) -> Box<dyn Iterator<Item = &Model> + '_> {
        Box::new(
            self.0
                .catalog
                .get_all()
                .filter(|m| self.0.native_provider(&m.provider).is_none())
                .chain(self.0.native.iter().flat_map(NativeProvider::models)),
        )
    }

    fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        if let Some(native) = self.0.native_provider(provider) {
            native.models().iter().find(|m| m.id == id)
        } else {
            self.0.catalog.find(provider, id)
        }
    }

    async fn available_models(
        &self,
        provider: Option<&str>,
    ) -> std::result::Result<Vec<&Model>, String> {
        let credentials = self.0.storage.snapshot().await.map_err(|e| e.to_string())?;
        let env = environment();
        let signal = felan_models::CancellationToken::new();
        let mut configured = IndexMap::new();
        let mut models = Vec::new();
        for model in self
            .0
            .catalog
            .get_all()
            .filter(|m| provider.is_none_or(|id| id == m.provider))
            .filter(|m| self.0.native_provider(&m.provider).is_none())
        {
            let id = model.provider.as_str();
            let credential = credentials.get(id);
            let available = if let Some(available) = configured.get(id) {
                *available
            } else {
                let oauth = credential
                    .filter(|c| c["type"] == "oauth")
                    .and_then(|c| self.0.stored_oauth_auth(id, c));
                let available = self
                    .0
                    .catalog_auth(
                        model,
                        RequestAuthInput {
                            env: Some(&env),
                            credential,
                            oauth_auth: oauth.as_ref(),
                            ..Default::default()
                        },
                        &signal,
                    )
                    .await
                    .is_ok_and(|auth| auth.is_some());
                configured.insert(id, available);
                available
            };
            if available
                && credential.is_none_or(|c| account_allows_model(id, &model.id, "chat", c))
            {
                models.push(model);
            }
        }
        if let Some(native) = &self.0.native
            && provider.is_none_or(|id| native.provider.id() == id)
            && native.provider.configured().await?
        {
            models.extend(native.models());
        }
        Ok(models)
    }

    async fn resolve_auth(
        &self,
        model: &Model,
        options: &StreamOptions,
    ) -> std::result::Result<RequestAuth, String> {
        if let Some(native) = self.0.native_provider(&model.provider) {
            return native.provider.resolve_auth(model, options).await;
        }
        let auth = self.0.request_auth(model, options).await?;
        Ok(RequestAuth {
            api_key: auth.api_key,
            headers: auth.headers,
            env: auth.env.unwrap_or_default(),
        })
    }
}

impl StreamFn for LocalModels {
    fn stream(
        &self,
        model: &Model,
        ctx: &Context,
        options: StreamOptions,
    ) -> std::result::Result<AssistantMessageEventStream, String> {
        if let Some(native) = self.0.native_provider(&model.provider) {
            return native.provider.stream(model, ctx, options);
        }
        let (sender, stream) = AssistantMessageEventStream::channel();
        let local = self.0.clone();
        let mut model = model.clone();
        let ctx = ctx.clone();
        let signal = options.signal.clone();
        tokio::spawn(async move {
            if let Err(error) = local.forward(&mut model, &ctx, options, &sender).await {
                sender.fail(&model, error, signal.is_cancelled());
            }
        });
        Ok(stream)
    }
}

#[cfg(all(test, unix))]
mod radius_alias;

#[cfg(all(test, unix))]
mod typed_tests;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use felan_auth::{Request, Response};
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use serde_json::json;
    use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

    #[tokio::test]
    async fn current_subscription_preserves_storage_errors() {
        use felan_auth::host::subscription::ModelRuntime as _;
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = dir.path();
        let runtime = Arc::new(
            HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap(),
        );
        let models = LocalModels::load(path, runtime, None, Default::default()).unwrap();
        assert!(!models.current_subscription("openai-codex").await.unwrap());
        fs::write(path.join("auth.json"), "{").unwrap();
        assert!(models.current_subscription("openai-codex").await.is_err());
        assert!(
            !models
                .current_subscription("unknown-provider")
                .await
                .unwrap()
        );
        fs::write(
            path.join("auth.json"),
            r#"{"openai-codex":{"type":"oauth"}}"#,
        )
        .unwrap();
        assert!(models.current_subscription("openai-codex").await.unwrap());
    }

    #[test]
    fn shared_catalog_tracks_config_and_store_versions() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("models.json");
        let adapters = Adapters::new(None);
        let boot = adapters.catalog(&path, None);
        assert_eq!(boot.diagnostics(), ModelRegistry::load(&path).diagnostics());
        assert!(Arc::ptr_eq(&boot, &adapters.catalog(&path, None)));
        assert!(!Arc::ptr_eq(
            &boot,
            &adapters.clone().with_private_catalog().catalog(&path, None)
        ));

        fs::write(&path, b"{").unwrap();
        let changed = adapters.catalog(&path, None);
        assert_ne!(changed.diagnostics(), boot.diagnostics());
        assert_eq!(
            changed.diagnostics(),
            ModelRegistry::load(&path).diagnostics()
        );
        assert!(Arc::ptr_eq(&changed, &adapters.catalog(&path, None)));
        let store = ModelsCache::default();
        let discovered = adapters.catalog(&path, Some(&store));
        assert!(!Arc::ptr_eq(&changed, &discovered));
        assert!(Arc::ptr_eq(
            &discovered,
            &adapters.catalog(&path, Some(&store))
        ));
        let weak = Arc::downgrade(&discovered);
        drop(discovered);
        assert!(weak.upgrade().is_none());
    }

    struct NativeFixture {
        models: Vec<Model>,
        configured: std::sync::atomic::AtomicBool,
    }

    impl StreamFn for NativeFixture {
        fn stream(
            &self,
            _: &Model,
            _: &Context,
            _: StreamOptions,
        ) -> felan_extension::Result<AssistantMessageEventStream> {
            Err("No network in this test".into())
        }
    }

    #[async_trait]
    impl ModelProvider for NativeFixture {
        fn id(&self) -> &str {
            "native-fixture"
        }
        fn models(&self) -> &[Model] {
            &self.models
        }
        async fn configured(&self) -> felan_extension::Result<bool> {
            Ok(self.configured.load(Ordering::Relaxed))
        }
        async fn resolve_auth(
            &self,
            _: &Model,
            _: &StreamOptions,
        ) -> felan_extension::Result<RequestAuth> {
            Ok(RequestAuth {
                api_key: Some("fixture-key".into()),
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn native_model_discovery_and_setup_use_the_registered_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let runtime = Arc::new(
            HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap(),
        );
        let mut model = Model {
            provider: "native-fixture".into(),
            id: "max".into(),
            ..felan_catalog::builtin_catalog()
                .find("anthropic", "claude-opus-5")
                .unwrap()
                .clone()
        };
        let max = model.clone();
        model.id = "compact".into();
        let provider = Arc::new(NativeFixture {
            models: vec![max, model],
            configured: false.into(),
        });
        let registered = LocalNativeModelProvider {
            setting: "native-fixture",
            name: "Fixture models",
            api_key_name: "Fixture API key",
            api_key_env: "FELAN_TEST_FIXTURE_KEY",
            create: Arc::new({
                let p = provider.clone();
                move |_| p.clone()
            }),
        };
        let host = LocalModels::load(path, runtime.clone(), Some(&registered), Default::default())
            .unwrap();
        let session = LocalModels::load(path, runtime, None, Default::default()).unwrap();
        let model = host.find("native-fixture", "max").unwrap();
        assert_eq!(
            host.models()
                .filter(|m| m.provider == "native-fixture")
                .count(),
            2
        );
        assert!(session.find("native-fixture", "max").is_none());
        assert!(
            host.available_models(Some("native-fixture"))
                .await
                .unwrap()
                .is_empty()
        );
        let (providers, _) = host.setup_catalog(path).await.unwrap();
        assert_eq!(
            providers
                .iter()
                .find(|p| p["id"] == "native-fixture")
                .unwrap()["configured"],
            false
        );
        provider.configured.store(true, Ordering::Relaxed);
        let available = host.available_models(Some("native-fixture")).await.unwrap();
        assert_eq!(available, provider.models.iter().collect::<Vec<_>>());
        assert_eq!(
            host.resolve_auth(model, &Default::default())
                .await
                .unwrap()
                .api_key
                .as_deref(),
            Some("fixture-key")
        );
        let (providers, _) = host.setup_catalog(path).await.unwrap();
        let entry = providers
            .iter()
            .find(|p| p["id"] == "native-fixture")
            .unwrap();
        assert_eq!(entry["status"]["source"], "FELAN_TEST_FIXTURE_KEY");
        assert!(host.can_login("native-fixture", "api_key"));
        assert!(!session.can_login("native-fixture", "api_key"));

        let models_path = path.join("models.json");
        std::fs::write(&models_path, br#"{"providers":{"native-fixture":{"baseUrl":"http://127.0.0.1/v1","modelOverrides":{"max":{"name":"Overlay"}},"models":[{"id":"added","name":"Added"}]}}}"#).unwrap();
        let reloaded = host.with_catalog(ModelRegistry::load_with_store(models_path.clone(), None));
        let initial = LocalModels::load(
            path,
            host.0.runtime.clone(),
            Some(&registered),
            Default::default(),
        )
        .unwrap();
        for models in [initial, reloaded.clone()] {
            let selected = models.find("native-fixture", "max").unwrap();
            assert_eq!(selected.name, "Overlay");
            assert_eq!(selected.base_url, "http://127.0.0.1/v1");
            assert_eq!(
                models.find("native-fixture", "added").unwrap().name,
                "Added"
            );
            assert_eq!(
                models
                    .models()
                    .filter(|model| model.provider == "native-fixture")
                    .count(),
                3
            );
            assert_eq!(
                models
                    .available_models(Some("native-fixture"))
                    .await
                    .unwrap()
                    .len(),
                3
            );
            assert_eq!(
                models
                    .resolve_auth(selected, &Default::default())
                    .await
                    .unwrap()
                    .api_key
                    .as_deref(),
                Some("fixture-key")
            );
        }

        std::fs::write(&models_path, br#"{"providers":{"native-fixture":{"models":[{"id":"invalid","name":"Invalid","baseUrl":""}]}}}"#).unwrap();
        let fallback = reloaded.with_catalog(ModelRegistry::load_with_store(models_path, None));
        assert_eq!(
            fallback
                .available_models(Some("native-fixture"))
                .await
                .unwrap(),
            provider.models.iter().collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn vertex_adc_discovery_requires_a_file_project_and_location() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let adc = path.join("adc.json");
        let runtime = Arc::new(
            HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap(),
        );
        let models = LocalModels::load(path, runtime, None, Default::default()).unwrap();
        let provider = "google-vertex";
        let mut credential = json!({"type":"api_key", "env":{
            "GOOGLE_APPLICATION_CREDENTIALS": adc,
            "GOOGLE_CLOUD_PROJECT":"fixture-project"
        }});
        let env = IndexMap::new();
        assert!(
            !models
                .cloud_has_auth(provider, Some(&credential), &env)
                .await
        );
        std::fs::write(&adc, "{}").unwrap();
        assert!(
            !models
                .cloud_has_auth(provider, Some(&credential), &env)
                .await
        );
        credential["env"]["GOOGLE_CLOUD_LOCATION"] = json!("global");
        assert!(
            models
                .cloud_has_auth(provider, Some(&credential), &env)
                .await
        );
        std::fs::write(
            path.join("auth.json"),
            felan_json::to_string(&json!({provider:credential})),
        )
        .unwrap();
        let available = models.available_models(Some(provider)).await.unwrap();
        let options = StreamOptions {
            env: IndexMap::from([("GOOGLE_CLOUD_LOCATION".into(), "us-central1".into())]),
            ..Default::default()
        };
        let auth = models.resolve_auth(available[0], &options).await.unwrap();
        assert!(auth.api_key.is_none());
        assert_eq!(auth.env["GOOGLE_CLOUD_PROJECT"], "fixture-project");
        assert_eq!(auth.env["GOOGLE_CLOUD_LOCATION"], "us-central1");
        assert_eq!(Path::new(&auth.env["GOOGLE_APPLICATION_CREDENTIALS"]), adc);
        let (providers, _) = models.setup_catalog(path).await.unwrap();
        let status = &providers.iter().find(|row| row["id"] == provider).unwrap()["status"];
        assert_eq!(status, &json!({"type":"api_key", "source":"stored"}));
    }

    #[tokio::test]
    async fn bedrock_preserves_the_scoped_profile_without_sending_the_auth_sentinel() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let runtime = Arc::new(
            HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap(),
        );
        let models = LocalModels::load(path, runtime, None, Default::default()).unwrap();
        let provider = "amazon-bedrock";
        let credential = json!({"type":"api_key", "env":{
            "AWS_PROFILE":"fixture-profile", "AWS_REGION":"us-east-1"
        }});
        std::fs::write(
            path.join("auth.json"),
            felan_json::to_string(&json!({provider:credential})),
        )
        .unwrap();
        let available = models.available_models(Some(provider)).await.unwrap();
        let model = available[0];
        let mut options = StreamOptions {
            env: IndexMap::from([("AWS_REGION".into(), "us-west-2".into())]),
            ..Default::default()
        };
        let auth = models.resolve_auth(model, &options).await.unwrap();
        assert!(auth.api_key.is_none());
        assert_eq!(auth.env["AWS_PROFILE"], "fixture-profile");
        assert_eq!(auth.env["AWS_REGION"], "us-west-2");
        options.api_key = Some("<authenticated>".into());
        assert!(
            models
                .resolve_auth(model, &options)
                .await
                .unwrap()
                .api_key
                .is_none()
        );
        let (providers, _) = models.setup_catalog(path).await.unwrap();
        let status = &providers.iter().find(|row| row["id"] == provider).unwrap()["status"];
        assert_eq!(status, &json!({"type":"api_key", "source":"stored"}));
    }

    struct TokenService {
        now: AtomicI64,
        refreshes: AtomicU32,
    }

    #[async_trait]
    impl OAuthRuntime for TokenService {
        fn now(&self) -> i64 {
            self.now.load(Ordering::Relaxed)
        }

        async fn request(&self, request: Request) -> felan_auth::Result<Response> {
            assert_eq!(request.method, "POST");
            let body = felan_json::parse(request.body.as_deref().unwrap()).unwrap();
            assert_eq!(body["grant_type"], "refresh_token");
            let n = self.refreshes.fetch_add(1, Ordering::Relaxed) + 1;
            assert_eq!(body["refresh_token"], format!("fixture-refresh-{}", n - 1));
            Ok(Response {
                status: 200,
                headers: Default::default(),
                body: felan_json::to_string(&json!({
                    "access_token": format!("fixture-access-{n}"),
                    "refresh_token": format!("fixture-refresh-{n}"),
                    "expires_in": 610
                })),
            })
        }
    }

    /// The agent loop asks for credentials before every model request. A token that expires
    /// between two requests of one prompt is refreshed once, and the second request carries it.
    #[tokio::test]
    async fn a_token_that_expires_between_two_model_requests_is_refreshed_for_the_second() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = json!({"providers": {"anthropic": {
            "baseUrl": format!("http://{}", listener.local_addr().unwrap())
        }}});
        std::fs::write(path.join("models.json"), config.to_string()).unwrap();
        let server = tokio::spawn(async move {
            let mut heads = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut chunk = [0; 8192];
                let (end, length) = loop {
                    let size = stream.read(&mut chunk).await.unwrap();
                    assert_ne!(size, 0, "the request head is complete");
                    request.extend_from_slice(&chunk[..size]);
                    if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .map_or(0, |value| value.trim().parse::<usize>().unwrap());
                        heads.push(head);
                        break (end + 4, length);
                    }
                };
                while request.len() < end + length {
                    let size = stream.read(&mut chunk).await.unwrap();
                    assert_ne!(size, 0, "the request body is complete");
                    request.extend_from_slice(&chunk[..size]);
                }
                stream
                    .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .await
                    .unwrap();
            }
            heads
        });
        let runtime =
            HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap();
        let tokens = Arc::new(TokenService {
            now: AtomicI64::new(1_000),
            refreshes: AtomicU32::new(0),
        });
        let models = LocalModels::with_oauth(
            path,
            Arc::new(runtime),
            tokens.clone(),
            None,
            Default::default(),
        );
        models.0.storage.modify("anthropic", |_| async {
            Ok(Some(json!({"type":"oauth","expires":900,"access":"expired","refresh":"fixture-refresh-0"})))
        }).await.unwrap();
        let model = models.find("anthropic", "claude-opus-5").unwrap();
        let request = || async {
            let options = StreamOptions {
                max_retries: Some(0),
                ..Default::default()
            };
            let _ = models
                .stream(model, &Context::default(), options)
                .unwrap()
                .result()
                .await;
        };
        request().await;
        tokens.now.store(312_000, Ordering::Relaxed);
        request().await;
        let heads = server.await.unwrap();
        // The fixture token lacks the prefix of an Anthropic OAuth token, so the adapter sends it
        // as an API key.
        assert!(
            heads[0].contains("x-api-key: fixture-access-1"),
            "{}",
            heads[0]
        );
        assert!(
            heads[1].contains("x-api-key: fixture-access-2"),
            "{}",
            heads[1]
        );
        assert_eq!(tokens.refreshes.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn a_command_api_key_runs_once_for_the_process() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path();
        let runs = path.join("runs");
        let command = format!("printf x >> '{}'; printf fixture-key", runs.display());
        let config = json!({"providers": {"fixture": {
            "baseUrl": "http://127.0.0.1:9/v1",
            "api": "openai-completions",
            "apiKey": format!("!{command}"),
            "models": [{
                "id": "script", "name": "Script", "reasoning": false, "input": ["text"],
                "contextWindow": 128000, "maxTokens": 4096,
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}
            }]
        }}});
        std::fs::write(path.join("models.json"), config.to_string()).unwrap();
        let runtime =
            HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap();
        let models = LocalModels::load(path, Arc::new(runtime), None, Default::default()).unwrap();
        let model = models.find("fixture", "script").unwrap();
        let options = StreamOptions::default();
        for _ in 0..2 {
            let auth = models.resolve_auth(model, &options).await.unwrap();
            assert_eq!(auth.api_key.as_deref(), Some("fixture-key"));
        }
        assert_eq!(std::fs::read_to_string(&runs).unwrap(), "x");
        felan_auth::resolve::forget_command(&format!("!{command}"));
        models.resolve_auth(model, &options).await.unwrap();
        assert_eq!(std::fs::read_to_string(&runs).unwrap(), "xx");
    }

    /// Pi applies `transformHeaders` in `Models.applyAuth`, before the adapter runs.
    #[tokio::test]
    async fn the_header_hook_runs_before_the_adapter_adds_its_own_headers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = json!({"providers": {"fixture": {
            "baseUrl": format!("http://{}/v1", listener.local_addr().unwrap()),
            "api": "openai-completions",
            "apiKey": "fixture-key",
            "models": [{
                "id": "script", "name": "Script", "reasoning": false, "input": ["text"],
                "contextWindow": 128000, "maxTokens": 4096,
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}
            }]
        }}});
        std::fs::write(path.join("models.json"), config.to_string()).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            let mut chunk = [0; 4096];
            while !head.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let size = stream.read(&mut chunk).await.unwrap();
                assert_ne!(size, 0, "the request head is complete");
                head.extend_from_slice(&chunk[..size]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            String::from_utf8_lossy(&head).to_lowercase()
        });
        let runtime =
            HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap();
        let models = LocalModels::load(path, Arc::new(runtime), None, Default::default()).unwrap();
        let model = models.find("fixture", "script").unwrap();
        let seen = Arc::new(Mutex::new(None));
        let captured = seen.clone();
        let mut options = StreamOptions {
            max_retries: Some(0),
            ..Default::default()
        };
        for (name, value) in [("x-caller", "kept"), ("x-dropped", "value")] {
            options.headers.insert(name.into(), Some(value.into()));
        }
        options.on_headers = Some(Arc::new(move |mut headers, _| {
            *captured.lock().unwrap() = Some(headers.clone());
            headers.insert("x-dropped".into(), None);
            headers.insert("x-request-hook".into(), Some("applied".into()));
            Box::pin(async move { Ok(headers) })
        }));
        let _ = models
            .stream(model, &Context::default(), options)
            .unwrap()
            .result()
            .await;
        let request = server.await.unwrap();
        let seen = seen.lock().unwrap().take().expect("the hook ran");
        assert_eq!(seen["x-caller"].as_deref(), Some("kept"));
        assert!(
            seen.keys()
                .all(|name| !name.eq_ignore_ascii_case("authorization")),
            "the hook must not see the credential header: {seen:?}"
        );
        assert!(
            request.contains("authorization: bearer fixture-key"),
            "{request}"
        );
        assert!(request.contains("x-request-hook: applied"), "{request}");
        assert!(request.contains("x-caller: kept"), "{request}");
        assert!(!request.contains("x-dropped"), "{request}");
    }

    #[tokio::test]
    async fn oauth_refreshes_before_the_first_turn_and_again_after_expiry() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path();
        let runtime =
            HostAgentRuntime::new(path, HostAgentRuntimeOptions::new(path, path)).unwrap();
        let tokens = Arc::new(TokenService {
            now: AtomicI64::new(1_000),
            refreshes: AtomicU32::new(0),
        });
        let models = LocalModels::with_oauth(
            path,
            Arc::new(runtime),
            tokens.clone(),
            None,
            Default::default(),
        );
        models.0.storage.modify("anthropic", |_| async {
            Ok(Some(json!({"type":"oauth","expires":900,"access":"expired","refresh":"fixture-refresh-0"})))
        }).await.unwrap();
        let model = models.find("anthropic", "claude-opus-5").unwrap();
        let options = StreamOptions::default();
        let resolve = || models.resolve_auth(model, &options);
        assert_eq!(
            resolve().await.unwrap().api_key.as_deref(),
            Some("fixture-access-1")
        );
        assert_eq!(
            resolve().await.unwrap().api_key.as_deref(),
            Some("fixture-access-1")
        );
        tokens.now.store(312_000, Ordering::Relaxed);
        assert_eq!(
            resolve().await.unwrap().api_key.as_deref(),
            Some("fixture-access-2")
        );
        let stored = models.0.storage.read("anthropic").await.unwrap().unwrap();
        assert_eq!(stored["refresh"], "fixture-refresh-2");
        assert_eq!(tokens.refreshes.load(Ordering::Relaxed), 2);
    }
}

impl LocalModels {
    fn provider_definition(&self, id: &str) -> Option<&Value> {
        self.0
            .native_provider(id)
            .map(|p| &p.definition)
            .or_else(|| self.0.catalog.provider(id))
    }

    pub(super) fn login_key_name(&self, id: &str) -> &str {
        self.provider_definition(id)
            .and_then(|p| p["auth"]["apiKey"]["name"].as_str())
            .unwrap_or("API key")
    }

    pub(super) fn provider_label(&self, id: &str) -> String {
        super::setup::clean(
            self.provider_definition(id)
                .and_then(|p| p["name"].as_str())
                .unwrap_or(id),
            8192,
        )
    }

    pub(super) fn can_login(&self, id: &str, method: &str) -> bool {
        self.provider_definition(id).is_some_and(|provider| {
            provider["auth"]
                .get(if method == "oauth" { "oauth" } else { "apiKey" })
                .is_some()
        })
    }

    async fn cloud_has_auth(
        &self,
        id: &str,
        credential: Option<&Value>,
        env: &IndexMap<String, String>,
    ) -> bool {
        let Some(model) = self.0.catalog.get_all().find(|m| m.provider == id) else {
            return false;
        };
        self.0
            .catalog_auth(
                model,
                RequestAuthInput {
                    credential,
                    env: Some(env),
                    ..Default::default()
                },
                &felan_models::CancellationToken::new(),
            )
            .await
            .is_ok_and(|auth| auth.is_some())
    }

    pub(super) async fn setup_catalog(&self, agent_dir: &Path) -> Result<(Vec<Value>, Vec<Value>)> {
        use serde_json::json;
        let stored = self
            .0
            .storage
            .snapshot()
            .await
            .map_err(|e| fail(e.to_string()))?;
        let config = std::fs::read_to_string(agent_dir.join("models.json"))
            .ok()
            .and_then(|raw| felan_json::parse(&raw).ok())
            .unwrap_or_default();
        let env = environment();
        let mut providers = Vec::new();
        for id in self
            .0
            .catalog
            .providers()
            .chain(self.0.native.iter().map(|p| p.provider.id()))
            .collect::<indexmap::IndexSet<_>>()
        {
            let Some(provider) = self.provider_definition(id) else {
                continue;
            };
            let auth = &provider["auth"];
            let mut methods = Vec::new();
            if auth.get("oauth").is_some() {
                methods.push("oauth");
            }
            if auth.get("apiKey").is_some() {
                methods.push("api_key");
            }
            if methods.is_empty() {
                continue;
            }
            let source = if let Some(native) = self.0.native_provider(id) {
                native.provider.configured().await.map_err(fail)?.then(|| {
                    if stored.contains_key(id) {
                        "stored"
                    } else {
                        native.api_key_env
                    }
                    .to_owned()
                })
            } else if let Some(credential) = stored.get(id) {
                let usable = if matches!(id, "google-vertex" | "amazon-bedrock") {
                    self.cloud_has_auth(id, Some(credential), &env).await
                } else {
                    match credential["type"].as_str() {
                        Some("oauth") => self.0.stored_oauth_auth(id, credential).is_some(),
                        Some("api_key") => {
                            auth.get("apiKey").is_some()
                                && credential["key"]
                                    .as_str()
                                    .is_some_and(|key| !key.is_empty())
                        }
                        _ => false,
                    }
                };
                usable.then_some("stored".into())
            } else if let Some(key) = config["providers"][id]["apiKey"].as_str() {
                let names: Vec<_> = config_env_names(key);
                if key.starts_with('!') {
                    Some("models_json_command".into())
                } else if names.is_empty() {
                    Some("models_json_key".into())
                } else {
                    names
                        .iter()
                        .all(|n| env.contains_key(*n))
                        .then(|| names.join(", "))
                }
            } else if matches!(id, "google-vertex" | "amazon-bedrock") {
                if self.cloud_has_auth(id, None, &env).await {
                    cloud_env_source(id, &env).map(str::to_owned)
                } else {
                    None
                }
            } else {
                felan_catalog::find_env_keys(id, &env)
                    .next()
                    .map(str::to_owned)
            };
            let mut entry = json!({"id":id,"label":self.provider_label(id),"configured":source.is_some(),"methods":methods,
                "subscription":auth["oauth"]["isSubscription"] == true,"apiKeyLogin":auth.get("apiKey").is_some()});
            if let Some(name) = auth["apiKey"]["name"].as_str() {
                entry["apiKeyName"] = super::setup::clean(name, 8192).into();
            }
            if let Some(source) = source {
                let kind = if stored.get(id).is_some_and(|c| c["type"] == "oauth") {
                    "oauth"
                } else {
                    "api_key"
                };
                entry["status"] = json!({"type":kind,"source":source});
            }
            if let Some(label) = auth["oauth"]["loginLabel"].as_str() {
                entry["oauthLabel"] = super::setup::clean(label, 8192).into();
            }
            providers.push(entry);
        }
        let mut credentials: Vec<_> = stored.into_iter().filter_map(|(id, credential)| {
            let kind = credential["type"].as_str()?;
            let subscription = self.provider_definition(&id).is_some_and(|p| p["auth"]["oauth"]["isSubscription"] == true);
            Some(json!({"id":id,"label":self.provider_label(&id),"type":kind,"subscription":subscription}))
        }).collect();
        let collator = icu_collator::Collator::try_new(Default::default(), Default::default())
            .map_err(|e| fail(e.to_string()))?;
        for rows in [&mut providers, &mut credentials] {
            rows.sort_by(|a, b| {
                collator.compare(
                    a["label"].as_str().unwrap_or_default(),
                    b["label"].as_str().unwrap_or_default(),
                )
            });
        }
        Ok((providers, credentials))
    }
}

fn cloud_env_source(id: &str, env: &IndexMap<String, String>) -> Option<&'static str> {
    let has = |name| env_setting(Some(env), name).is_some();
    match id {
        "google-vertex" if has("GOOGLE_CLOUD_API_KEY") => Some("GOOGLE_CLOUD_API_KEY"),
        "google-vertex" => Some("gcloud application default credentials"),
        "amazon-bedrock" if has("AWS_BEARER_TOKEN_BEDROCK") => Some("AWS_BEARER_TOKEN_BEDROCK"),
        "amazon-bedrock" if has("AWS_PROFILE") => Some("AWS_PROFILE"),
        "amazon-bedrock" if has("AWS_ACCESS_KEY_ID") && has("AWS_SECRET_ACCESS_KEY") => {
            Some("AWS access keys")
        }
        "amazon-bedrock"
            if has("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI")
                || has("AWS_CONTAINER_CREDENTIALS_FULL_URI") =>
        {
            Some("ECS task role")
        }
        "amazon-bedrock" if has("AWS_WEB_IDENTITY_TOKEN_FILE") => Some("web identity token"),
        _ => None,
    }
}

fn config_env_names(value: &str) -> Vec<&str> {
    static PATTERN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)").unwrap()
    });
    PATTERN
        .captures_iter(value)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)))
        .map(|m| m.as_str())
        .collect()
}

#[async_trait]
impl felan_auth::host::subscription::ModelRuntime for LocalModels {
    fn is_using_subscription(&self, _provider: &str) -> bool {
        false
    }
    async fn current_subscription(&self, provider: &str) -> felan_auth::Result<bool> {
        if !self
            .provider_definition(provider)
            .is_some_and(|p| p["auth"]["oauth"]["isSubscription"] == true)
        {
            return Ok(false);
        }
        Ok(self
            .0
            .storage
            .read(provider)
            .await?
            .is_some_and(|c| c["type"] == "oauth"))
    }
    fn model_base_url(&self, provider: &str, model: &str) -> Option<String> {
        Some(self.0.catalog.find(provider, model)?.base_url.clone())
    }
    async fn auth(
        &self,
        provider: &str,
        model: Option<&str>,
    ) -> felan_auth::Result<Option<felan_auth::host::subscription::Auth>> {
        let Some(credential) = self
            .0
            .storage
            .read(provider)
            .await?
            .filter(|c| c["type"] == "oauth")
        else {
            return Ok(None);
        };
        let Some(auth) = self.0.current_oauth(provider, credential).await? else {
            return Ok(None);
        };
        let headers = if let Some(model) = model.and_then(|id| self.0.catalog.find(provider, id)) {
            self.0
                .request_auth(model, &StreamOptions::default())
                .await
                .map_err(felan_auth::Error::msg)?
                .headers
        } else {
            serde_json::from_value(
                auth.get("headers")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({})),
            )?
        };
        Ok(Some(felan_auth::host::subscription::Auth {
            source: "OAuth".into(),
            api_key: auth["apiKey"].as_str().map(str::to_owned),
            base_url: auth["baseUrl"].as_str().map(str::to_owned),
            headers: headers.into_iter().collect(),
        }))
    }
}
