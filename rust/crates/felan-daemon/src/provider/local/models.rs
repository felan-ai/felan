use super::{Result, fail};
use async_trait::async_trait;
use felan_auth::{
    HttpRuntime, OAuthRuntime,
    resolve::{Resolver, oauth_auth},
    storage::AuthStorage,
};
use felan_catalog::{
    account_allows_model,
    host::FileModelsStore,
    registry::{ModelRegistry, RequestAuth as CatalogAuth, RequestAuthInput},
};
use felan_extension::providers::ModelRuntime;
use felan_models::{
    AssistantMessageEventStream, Context, EventSender, Model, OpenAiCompletions, RequestAuth,
    StreamFn, StreamOptions,
};
use felan_models_anthropic::AnthropicMessages;
use felan_models_responses::OpenAiResponses;
use felan_runtime::{AgentRuntime, ExecOptions};
use futures::StreamExt;
use indexmap::IndexMap;
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub(super) struct LocalModels(Arc<Models>);

struct Models {
    catalog: ModelRegistry,
    storage: Arc<AuthStorage>,
    oauth: Resolver,
    runtime: Arc<dyn AgentRuntime>,
    responses: OpenAiResponses,
    anthropic: AnthropicMessages,
}

impl LocalModels {
    pub(super) fn load(agent_dir: &Path, runtime: Arc<dyn AgentRuntime>) -> Result<Self> {
        let http = Arc::new(HttpRuntime::new().map_err(|e| fail(e.to_string()))?);
        Ok(Self::with_oauth(agent_dir, runtime, http))
    }

    fn with_oauth(
        agent_dir: &Path,
        runtime: Arc<dyn AgentRuntime>,
        http: Arc<dyn OAuthRuntime>,
    ) -> Self {
        let store = agent_dir.join("models-store.json");
        let cache = store
            .exists()
            .then(|| FileModelsStore::new(store).load().ok())
            .flatten();
        let storage = Arc::new(AuthStorage::new(agent_dir.join("auth.json")));
        Self(Arc::new(Models {
            catalog: ModelRegistry::load_with_store(agent_dir.join("models.json"), cache.as_ref()),
            oauth: Resolver::new(storage.clone(), http),
            storage,
            runtime,
            responses: OpenAiResponses::default(),
            anthropic: AnthropicMessages::default(),
        }))
    }
}

impl Models {
    async fn catalog_auth(
        &self,
        model: &Model,
        input: RequestAuthInput<'_>,
        signal: &felan_models::CancellationToken,
    ) -> std::result::Result<Option<CatalogAuth>, String> {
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
                let resolved = self.catalog.resolve_auth(
                    model,
                    RequestAuthInput {
                        command: Some(&lookup),
                        ..input
                    },
                );
                (resolved, needed.into_inner().unwrap())
            };
            let Some(command) = next else {
                return resolved;
            };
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
                .filter(|o| o.code == 0 && !o.killed && o.truncated != Some(true));
            results.insert(command, output.map(|o| o.stdout));
        }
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
        let explicit = options.api_key.as_deref().filter(|_| {
            self.catalog
                .provider(provider)
                .is_some_and(|p| p["auth"].get("apiKey").is_some())
        });
        let oauth = match &credential {
            Some(c) if c["type"] == "oauth" && explicit.is_none() => self
                .oauth
                .current_oauth(provider, c.clone(), None, &Value::Null)
                .await
                .map_err(|e| e.to_string())?
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| e.to_string())?,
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
        self.catalog_auth(model, input, &options.signal)
            .await
            .map_err(|_| format!("API key auth failed for provider {provider}"))?
            .ok_or_else(|| format!("Provider is not configured: {provider}"))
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
        if let Some(env) = auth.env {
            options.env = env;
        }
        let mut headers: IndexMap<_, _> = auth
            .headers
            .into_iter()
            .map(|(k, v)| (k, Some(v)))
            .collect();
        if (matches!(model.provider.as_str(), "opencode" | "opencode-go")
            || model.base_url.starts_with("https://opencode.ai/"))
            && let Some(sid) = options.session_id.as_ref().filter(|id| !id.is_empty())
            && !headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("x-opencode-session"))
        {
            headers.insert("x-opencode-session".into(), Some(sid.clone()));
        }
        for (key, value) in options.headers {
            headers.retain(|name, _| !name.eq_ignore_ascii_case(&key));
            headers.insert(key, value);
        }
        options.headers = headers;
        let adapter: &dyn StreamFn = match model.api.as_str() {
            "openai-completions" => &OpenAiCompletions,
            "openai-responses" | "azure-openai-responses" | "openai-codex-responses" => {
                &self.responses
            }
            "anthropic-messages" => &self.anthropic,
            api => return Err(format!("No API provider registered for api: {api}")),
        };
        let mut stream = adapter.stream(model, ctx, options)?;
        while let Some(event) = stream.next().await {
            sender.push(event);
        }
        Ok(())
    }
}

fn environment() -> IndexMap<String, String> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

#[async_trait]
impl ModelRuntime for LocalModels {
    fn models(&self) -> Box<dyn Iterator<Item = &Model> + '_> {
        Box::new(self.0.catalog.get_all())
    }

    fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        self.0.catalog.find(provider, id)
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
        {
            let id = model.provider.as_str();
            let credential = credentials.get(id);
            let available = if let Some(available) = configured.get(id) {
                *available
            } else {
                let oauth = credential
                    .filter(|c| c["type"] == "oauth")
                    .and_then(|c| oauth_auth(id, c).ok())
                    .and_then(|auth| serde_json::from_value(auth).ok());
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
        Ok(models)
    }

    async fn resolve_auth(
        &self,
        model: &Model,
        options: &StreamOptions,
    ) -> std::result::Result<RequestAuth, String> {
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
mod tests {
    use super::*;
    use felan_auth::{Request, Response};
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    use serde_json::json;
    use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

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
        let models = LocalModels::with_oauth(path, Arc::new(runtime), tokens.clone());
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
