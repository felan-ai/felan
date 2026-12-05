mod management;

use crate::registry::Entry;
use async_trait::async_trait;
use felan_auth::storage::AuthStorage;
use felan_catalog::registry::RequestAuth as CatalogAuth;
use felan_extension::{
    Command, Extension, Init, Registration, Result,
    hooks::SessionShutdown,
    providers::{ModelProvider, ModelRuntime},
};
use felan_models::{
    AssistantMessageEventStream, CancellationToken, Context, Model, RequestAuth, StreamFn,
    StreamOptions,
};
use felan_models_llama::{Catalog, FetchError, Request, Response, Transport};
use felan_store::Ownership;
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak},
};

pub(crate) use felan_models_llama::LLAMA_PROVIDER_ID as ID;

pub(crate) fn command_source() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .map_or_else(|| PathBuf::from("."), Path::to_owned)
        .join("apps/felan/dist/providers/llama/extension.js")
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn order_models(models: &mut [Model]) {
    let builtin = felan_catalog::builtin_catalog();
    models.sort_by_key(|model| match model.provider.as_str() {
        id if builtin.provider(id).is_some() => 0,
        ID => 1,
        _ => 2,
    });
}

#[derive(Deserialize)]
pub(super) struct Auth {
    #[serde(rename = "auth")]
    pub request: CatalogAuth,
    env: IndexMap<String, String>,
}

pub(super) fn resolve_auth(
    credential: Option<&Value>,
    env: Option<&IndexMap<String, String>>,
) -> Result<Option<Auth>> {
    let env_var = |name| env?.get(name).map(String::as_str);
    felan_models_llama::resolve_auth(
        credential.filter(|c| c["type"] == "api_key"),
        env_var("LLAMA_BASE_URL"),
        env_var("LLAMA_API_KEY"),
    )
    .map_err(|error| error.to_string())?
    .map(serde_json::from_value)
    .transpose()
    .map_err(|error| error.to_string())
}

pub struct Router {
    agent_dir: PathBuf,
    home_dir: PathBuf,
    http: OnceLock<RouterTransport>,
    make_http: Option<fn() -> crate::Result<reqwest::Client>>,
    http_settings: Option<crate::network::HttpSettings>,
    storage: AuthStorage,
    models: Arc<dyn ModelRuntime>,
}

impl Router {
    pub(super) fn new(
        agent_dir: PathBuf,
        home_dir: PathBuf,
        make_http: Option<fn() -> crate::Result<reqwest::Client>>,
        models: super::models::LocalModels,
    ) -> Self {
        Self {
            storage: AuthStorage::new(agent_dir.join("auth.json")),
            agent_dir,
            home_dir,
            make_http,
            http_settings: models.http().cloned(),
            http: OnceLock::new(),
            models: Arc::new(models),
        }
    }

    fn http(&self) -> Result<&RouterTransport> {
        if let Some(http) = self.http.get() {
            return Ok(http);
        }
        let fixture = std::env::var_os("FELAN_DAEMON_FIXTURE_HOST_IO").is_some_and(|s| s == "1");
        let client = match self.make_http {
            Some(make_http) => make_http().map_err(|error| error.message),
            None => {
                let builder = reqwest::Client::builder();
                let builder = match &self.http_settings {
                    Some(settings) => settings.configure(builder),
                    None => builder,
                };
                let builder = if fixture {
                    builder
                        .no_proxy()
                        .redirect(reqwest::redirect::Policy::none())
                } else {
                    builder
                };
                builder.build().map_err(|error| error.to_string())
            }
        }?;
        Ok(self
            .http
            .get_or_init(|| RouterTransport { client, fixture }))
    }

    async fn credential(&self) -> Result<Option<Value>> {
        self.storage
            .read(ID)
            .await
            .map_err(|error| error.to_string())
    }

    async fn auth(&self) -> Result<Option<Auth>> {
        let credential = self.credential().await?;
        let env = super::models::environment();
        resolve_auth(credential.as_ref(), Some(&env))
    }
}

struct RouterTransport {
    client: reqwest::Client,
    fixture: bool,
}

#[async_trait]
impl Transport for RouterTransport {
    async fn fetch(&self, request: Request) -> std::result::Result<Response, FetchError> {
        if self.fixture {
            let loopback = url::Url::parse(&request.url)
                .is_ok_and(|url| url.scheme() == "http" && url.host_str() == Some("127.0.0.1"));
            if !loopback {
                return Err(FetchError {
                    error: felan_models_llama::Error::new(
                        "TypeError",
                        "Refusing a non-fixture router request",
                    ),
                    cause: None,
                });
            }
        }
        self.client.fetch(request).await
    }
}

pub(crate) struct LlamaExtension {
    router: Arc<Router>,
    entry: Arc<OnceLock<Weak<Entry>>>,
    owner: Arc<dyn Ownership>,
}

impl LlamaExtension {
    pub(crate) fn new(
        router: Router,
        entry: Arc<OnceLock<Weak<Entry>>>,
        owner: Arc<dyn Ownership>,
    ) -> Self {
        Self {
            router: Arc::new(router),
            entry,
            owner,
        }
    }
}

#[async_trait]
impl Extension for LlamaExtension {
    fn name(&self) -> &str {
        ID
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let lifetime = CancellationToken::new();
        let signal = lifetime.clone();
        let active = Arc::new(tokio::sync::RwLock::new(()));
        let drain = active.clone();
        init.api.registration.on::<SessionShutdown>(move |_, _| {
            let drain = drain.clone();
            signal.cancel();
            Box::pin(async move {
                let _work = drain.write().await;
                Ok(None)
            })
        })?;
        let router = self.router.clone();
        let entry = self.entry.clone();
        let owner = self.owner.clone();
        let registration = init.api.registration.clone();
        init.api.registration.register_command(
            "llama",
            Command {
                description: Some("Manage llama.cpp router models".into()),
                handler: Arc::new(move |_, ctx| {
                    let (router, owner, registration, lifetime, active) = (
                        router.clone(),
                        owner.clone(),
                        registration.clone(),
                        lifetime.clone(),
                        active.clone(),
                    );
                    let entry = entry.clone();
                    Box::pin(async move {
                        let _work = active.read().await;
                        if lifetime.is_cancelled() {
                            return Ok(());
                        }
                        let entry = entry.get().and_then(Weak::upgrade);
                        management::run(
                            ctx,
                            &router,
                            owner,
                            &registration,
                            &lifetime,
                            entry.as_deref(),
                        )
                        .await
                    })
                }),
            },
        )
    }
}

fn install(registration: &Registration, router: &Router, catalog: Catalog) -> Result<()> {
    let models = catalog
        .chat
        .iter()
        .map(Model::deserialize)
        .collect::<serde_json::Result<_>>()
        .map_err(|error| error.to_string())?;
    registration.register_provider(Arc::new(LiveProvider {
        models,
        backing: router.models.clone(),
    }))
}

struct LiveProvider {
    models: Vec<Model>,
    backing: Arc<dyn ModelRuntime>,
}

impl StreamFn for LiveProvider {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        self.backing.stream(model, context, options)
    }
}

#[async_trait]
impl ModelProvider for LiveProvider {
    fn id(&self) -> &str {
        ID
    }
    fn models(&self) -> &[Model] {
        &self.models
    }
    async fn configured(&self) -> Result<bool> {
        let Some(model) = self.models.first() else {
            return Ok(false);
        };
        Ok(self
            .backing
            .resolve_auth(model, &Default::default())
            .await
            .is_ok())
    }
    async fn resolve_auth(&self, model: &Model, options: &StreamOptions) -> Result<RequestAuth> {
        self.backing.resolve_auth(model, options).await
    }
}
