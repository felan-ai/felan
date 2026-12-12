use super::{LocalModels, Model, ModelRegistry, Models, RequestAuthInput, environment};
use crate::provider::{HostServicesRequest, fail};
use felan_catalog::{
    builtin_catalog,
    discovery::{DEFAULT_CATALOG_URL, RefreshInput, Source, refresh},
    host::{FileModelsStore, ModelsCache},
};
use felan_models::CancellationToken;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

pub(in crate::provider::local) fn read_llama_store(
    agent_dir: &Path,
    path: &Path,
) -> std::result::Result<Option<Value>, String> {
    if !super::local_models_store_path(agent_dir, path) {
        return Err("Invalid models store path.".into());
    }
    FileModelsStore::new(path)
        .read(felan_models_llama::LLAMA_PROVIDER_ID)
        .map_err(|error| error.to_string())
}

pub(in crate::provider::local) fn restore_llama(
    stored: Option<&Value>,
) -> felan_models_llama::Catalog {
    stored
        .and_then(|entry| entry["models"].as_array())
        .map_or_else(Default::default, |models| {
            felan_models_llama::Catalog::restore(models)
        })
}

const DEFAULT_RADIUS_GATEWAY: &str = "https://radius.pi.dev";

pub(in crate::provider::local) struct Discovery {
    current: Mutex<Arc<LocalModels>>,
    active: Mutex<IndexMap<String, Arc<CancellationToken>>>,
    publication: tokio::sync::Mutex<()>,
    live: Mutex<ModelsCache>,
    http: OnceLock<Result<reqwest::Client, reqwest::Error>>,
    network_enabled: bool,
    catalog_url: String,
    now_ms: fn() -> u64,
}

impl Discovery {
    pub(in crate::provider::local) fn new(models: LocalModels, agent_dir: &Path) -> Self {
        let path = agent_dir.join("models-store.json");
        let live = path
            .exists()
            .then(|| FileModelsStore::new(path).load().ok())
            .flatten()
            .unwrap_or_default();
        Self {
            current: Mutex::new(Arc::new(models)),
            active: Mutex::default(),
            publication: Default::default(),
            live: Mutex::new(live),
            http: OnceLock::default(),
            network_enabled: std::env::var_os("PI_OFFLINE").is_none(),
            catalog_url: DEFAULT_CATALOG_URL.into(),
            now_ms: || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64
            },
        }
    }

    pub(in crate::provider::local) fn current(&self) -> Arc<LocalModels> {
        self.current.lock().unwrap().clone()
    }

    pub(in crate::provider::local) async fn refresh(
        &self,
        host: &HostServicesRequest,
        provider: &str,
        caller: &CancellationToken,
    ) -> crate::Result<()> {
        if caller.is_cancelled() {
            return Err(fail("Model refresh cancelled."));
        }
        let token = Arc::new(caller.child_token());
        {
            let mut active = self.active.lock().unwrap();
            if let Some(previous) = active.insert(provider.into(), token.clone()) {
                previous.cancel();
            }
        }
        let _active = Active {
            discovery: self,
            provider,
            token: &token,
        };
        let path = host.agent_dir.join("models-store.json");
        let agent_dir = host.agent_dir.clone();
        let owner = host.owner.clone();
        let provider_id = provider.to_owned();
        let path_copy = path.clone();
        let stored = tokio::task::spawn_blocking(move || -> crate::Result<_> {
            owner.assert_owns_path(&path_copy)?;
            if path_copy.try_exists()? {
                if !super::local_models_store_path(&agent_dir, &path_copy) {
                    return Err(fail("Invalid models store path."));
                }
                Ok(FileModelsStore::new(path_copy).read(&provider_id)?)
            } else {
                Ok(None)
            }
        })
        .await
        .map_err(|error| fail(error.to_string()))??;
        let current = self.current();
        let models_path = host.agent_dir.join("models.json");
        let config = ModelRegistry::load(&models_path);
        let builtin = builtin_catalog();
        let radius = config.oauth_route(provider).and_then(|(id, gateway)| {
            (id == "radius").then_some(gateway.unwrap_or(DEFAULT_RADIUS_GATEWAY))
        });
        let replaced = current.0.native_provider(provider).is_some();
        let (persist, effective, error) = if self.network_enabled
            && !replaced
            && (radius.is_some() || builtin.provider(provider).is_some())
        {
            let configured = tokio::select! {
                biased;
                _ = token.cancelled() => return Err(fail("Model refresh cancelled.")),
                result = current.0.discovery_auth(&config, provider, self.now_ms, &token) => result?,
            };
            if let Some(auth) = configured {
                let agent = pi_user_agent();
                let source = if let Some(gateway) = radius {
                    Source::Radius {
                        gateway,
                        key: auth.api_key.as_deref(),
                    }
                } else if provider == "openrouter" {
                    Source::OpenRouter {
                        catalog_url: &self.catalog_url,
                        user_agent: &agent,
                        base_url: config
                            .provider(provider)
                            .and_then(|p| p["baseUrl"].as_str()),
                        key: auth.api_key.as_deref(),
                    }
                } else {
                    Source::Remote {
                        catalog_url: &self.catalog_url,
                        user_agent: &agent,
                    }
                };
                let client = self
                    .http
                    .get_or_init(|| {
                        let builder = felan_tls::http_client_builder();
                        match current.http() {
                            Some(http) => http.configure(builder),
                            None => builder,
                        }
                        .build()
                    })
                    .as_ref()
                    .map_err(|error| fail(error.to_string()))?;
                let baseline = (provider != "radius"
                    && radius
                        .is_some_and(|url| url.trim_end_matches('/') == DEFAULT_RADIUS_GATEWAY))
                .then(|| {
                    builtin
                        .provider_models("radius")
                        .iter()
                        .cloned()
                        .map(|mut model| {
                            model["provider"] = provider.into();
                            model
                        })
                        .collect::<Vec<_>>()
                });
                let result = tokio::select! {
                    biased;
                    _ = token.cancelled() => return Err(fail("Model refresh cancelled.")),
                    result = refresh(client, source, RefreshInput {
                        provider,
                        baseline: baseline.as_deref().unwrap_or_else(|| builtin.provider_models(provider)),
                        stored: stored.as_ref(),
                        local_generated_at: Some(builtin.generated_at()),
                        force: false,
                        now_ms: self.now_ms,
                    }) => result,
                };
                // Use the live list even when the persisted entry would hide it on restore.
                let effective = Some(json!({
                    "models": result.models,
                    "lastModified": builtin.generated_at().saturating_add(1),
                }));
                (result.persist, effective, result.error)
            } else {
                (None, stored, None)
            }
        } else {
            (None, stored, None)
        };

        let _publish = self.publication.lock().await;
        if token.is_cancelled() {
            return Err(fail("Model refresh cancelled."));
        }
        let token_copy = token.clone();
        let provider_id = provider.to_owned();
        if let Some(entry) = persist {
            let owner = host.owner.clone();
            let agent_dir = host.agent_dir.clone();
            tokio::task::spawn_blocking(move || {
                let check = felan_store::guard_owned_paths(owner.as_ref(), &[&path])?;
                check()?;
                if token_copy.is_cancelled() || !super::local_models_store_path(&agent_dir, &path) {
                    return Err(fail("Model refresh publication rejected."));
                }
                FileModelsStore::new(path).write(&provider_id, entry)?;
                check()?;
                Ok::<_, crate::Error>(())
            })
            .await
            .map_err(|error| fail(error.to_string()))??;
        }
        host.owner.assert_current()?;
        let active = self.active.lock().unwrap();
        if token.is_cancelled()
            || !active
                .get(provider)
                .is_some_and(|value| Arc::ptr_eq(value, &token))
        {
            return Err(fail("Model refresh cancelled."));
        }
        let mut live = self.live.lock().unwrap();
        if let Some(value) = effective {
            live.write(provider, value);
        } else {
            live.delete(provider);
        }
        *self.current.lock().unwrap() = Arc::new(
            current.with_catalog(ModelRegistry::load_with_store(models_path, Some(&live))),
        );
        error.map_or(Ok(()), |error| Err(fail(error)))
    }
}

struct Active<'a> {
    discovery: &'a Discovery,
    provider: &'a str,
    token: &'a Arc<CancellationToken>,
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.token.cancel();
        let mut active = self.discovery.active.lock().unwrap();
        if active
            .get(self.provider)
            .is_some_and(|value| Arc::ptr_eq(value, self.token))
        {
            active.shift_remove(self.provider);
        }
    }
}

impl LocalModels {
    pub(super) fn with_catalog(&self, catalog: ModelRegistry) -> Self {
        let models = &self.0;
        let mut native = models.native.clone();
        if let Some(native) = &mut native {
            native.apply_overlays(&catalog);
        }
        Self(Arc::new(Models {
            catalog: Arc::new(catalog),
            llama: models.llama,
            native,
            storage: models.storage.clone(),
            oauth: models.oauth.clone(),
            runtime: models.runtime.clone(),
            responses: models.responses.clone(),
            websocket_connect_timeout_ms: models.websocket_connect_timeout_ms,
            anthropic: models.anthropic.clone(),
            adapters: models.adapters.clone(),
            bedrock_sessions: Mutex::default(),
        }))
    }
}

impl Models {
    async fn discovery_auth(
        &self,
        config: &ModelRegistry,
        id: &str,
        now_ms: fn() -> u64,
        signal: &CancellationToken,
    ) -> crate::Result<Option<super::CatalogAuth>> {
        let credential = self
            .storage
            .read(id)
            .await
            .map_err(|error| fail(error.to_string()))?;
        let replacement = matches!(id, "openrouter" | "radius")
            || config
                .oauth_route(id)
                .is_some_and(|(flow, _)| flow == "radius");
        let mut oauth = None;
        if let Some(credential) = credential.as_ref().filter(|c| c["type"] == "oauth")
            && let Some((flow, gateway)) = config.oauth_route(id)
        {
            let derived = if replacement
                && credential["expires"]
                    .as_u64()
                    .is_some_and(|expires| expires <= now_ms())
            {
                let options = gateway.map_or(Value::Null, |gateway| json!({"gateway":gateway}));
                self.oauth
                    .current_oauth(id, flow, credential.clone(), None, &options)
                    .await
                    .map_err(|error| fail(error.to_string()))?
            } else {
                felan_auth::resolve::oauth_auth(flow, credential).ok()
            };
            oauth = derived.map(serde_json::from_value).transpose()?;
        }
        let subject = Model {
            rank: None,
            label: None,
            provider: id.into(),
            id: String::new(),
            name: String::new(),
            api: String::new(),
            base_url: String::new(),
            reasoning: false,
            input: vec![],
            cost: Default::default(),
            context_window: 0.,
            max_tokens: 0.,
            thinking_level_map: None,
            headers: None,
            r#type: None,
            input_limits: None,
            prompt_cache: None,
            sampling_params: None,
            sampling_params_by_thinking_level: None,
            compat: None,
        };
        self.catalog_auth_for(
            config,
            &subject,
            RequestAuthInput {
                env: Some(&environment()),
                credential: credential.as_ref(),
                oauth_auth: oauth.as_ref(),
                ..Default::default()
            },
            signal,
        )
        .await
        .map_err(|error| fail(error.to_string()))
    }
}

fn pi_user_agent() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        os => os,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "ia32",
        arch => arch,
    };
    format!("pi/{} ({os}; rust; {arch})", felan_models::PI_AI_VERSION)
}

#[cfg(all(test, unix))]
mod tests;

pub(in crate::provider::local) async fn refresh_llama(
    agent_dir: &Path,
    owner: &Arc<dyn felan_store::Ownership>,
    http: &dyn felan_models_llama::Transport,
    credential: Option<&Value>,
    token: &CancellationToken,
    mut publish: impl FnMut(felan_models_llama::Catalog) -> std::result::Result<(), String>,
) -> std::result::Result<(), String> {
    use felan_models_llama::{LLAMA_PROVIDER_ID, RefreshContext, refresh_models_with_env};
    let path = agent_dir.join("models-store.json");
    owner
        .assert_owns_path(&path)
        .map_err(|error| error.to_string())?;
    let stored = read_llama_store(agent_dir, &path)?;
    let env_url = std::env::var("LLAMA_BASE_URL").ok();
    let env_key = std::env::var("LLAMA_API_KEY").ok();
    let mut current = None;
    let mut publication_error = None;
    refresh_models_with_env(
        http,
        RefreshContext {
            stored_models: stored
                .as_ref()
                .and_then(|entry| entry["models"].as_array())
                .map(Vec::as_slice),
            allow_network: true,
            credential,
            signal: token,
            now_ms: || {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64
            },
        },
        env_url.as_deref(),
        env_key.as_deref(),
        |publication| {
            if token.is_cancelled() {
                return false;
            }
            if let Some(checked_at) = publication.checked_at {
                current = Some((checked_at, publication.catalog));
                true
            } else {
                publication_error = publish(publication.catalog).err();
                publication_error.is_none()
            }
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    if let Some(error) = publication_error {
        return Err(error);
    }
    if token.is_cancelled() {
        return Err("Model refresh cancelled.".into());
    }
    let Some((checked_at, catalog)) = current else {
        return Ok(());
    };
    let entry = json!({"models":catalog.all().collect::<Vec<_>>(),"checkedAt":checked_at});
    let write = {
        let owner = owner.clone();
        let agent_dir = agent_dir.to_owned();
        let token = token.clone();
        tokio::task::spawn_blocking(move || {
            let check = felan_store::guard_owned_paths(owner.as_ref(), &[&path])?;
            check()?;
            if token.is_cancelled() || !super::local_models_store_path(&agent_dir, &path) {
                return Err(fail("Model refresh publication rejected."));
            }
            FileModelsStore::new(path).write(LLAMA_PROVIDER_ID, entry)?;
            check()?;
            Ok::<_, crate::Error>(())
        })
    };
    write
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.message)?;
    if token.is_cancelled() {
        return Err("Model refresh cancelled.".into());
    }
    owner.assert_current().map_err(|error| error.to_string())?;
    publish(catalog)
}
