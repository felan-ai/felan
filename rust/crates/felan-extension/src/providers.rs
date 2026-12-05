use crate::{
    Registration, Result, Runner,
    services::{AssistantImages, ImageModelInfo, ImagesContext},
};
use async_trait::async_trait;
use felan_models::{
    AssistantMessage, AssistantMessageEventStream, CancellationToken, Context, Model,
    ModelRegistry, RequestAuth, StreamFn, StreamOptions,
};
use indexmap::IndexMap;
use std::sync::{Arc, Weak};

#[async_trait]
pub trait ModelRuntime: StreamFn {
    fn models(&self) -> Box<dyn Iterator<Item = &Model> + '_>;
    fn find(&self, provider: &str, id: &str) -> Option<&Model>;
    fn builtin_provider_order(&self, _provider: &str) -> Option<usize> {
        None
    }
    fn configured_provider_order(&self, provider: &str) -> Option<usize> {
        self.models().position(|model| model.provider == provider)
    }
    async fn available_models(&self, provider: Option<&str>) -> Result<Vec<&Model>>;
    async fn resolve_auth(&self, model: &Model, options: &StreamOptions) -> Result<RequestAuth>;
}

#[async_trait]
impl ModelRuntime for ModelRegistry {
    fn models(&self) -> Box<dyn Iterator<Item = &Model> + '_> {
        Box::new(self.get_all().iter())
    }
    fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        self.find(provider, id)
    }
    async fn available_models(&self, provider: Option<&str>) -> Result<Vec<&Model>> {
        Ok(self
            .get_available()
            .filter(|m| provider.is_none_or(|id| m.provider == id))
            .collect())
    }
    async fn resolve_auth(&self, model: &Model, options: &StreamOptions) -> Result<RequestAuth> {
        self.get_api_key_and_headers(model, options)
    }
}

#[async_trait]
pub trait ModelProvider: StreamFn {
    fn id(&self) -> &str;
    fn models(&self) -> &[Model];
    fn image_models(&self) -> &[ImageModelInfo] {
        &[]
    }
    async fn configured(&self) -> Result<bool>;
    async fn resolve_auth(&self, model: &Model, options: &StreamOptions) -> Result<RequestAuth>;
    async fn generate_images(
        &self,
        _id: &str,
        _context: ImagesContext,
        _signal: CancellationToken,
    ) -> Result<AssistantImages> {
        Err("Image generation is not available for this provider".into())
    }
}

pub struct ProviderConfig {
    pub models: Vec<Model>,
    pub api_key: Option<String>,
    pub stream_simple: Arc<dyn StreamFn>,
}
struct ConfiguredProvider {
    id: String,
    config: ProviderConfig,
}
impl StreamFn for ConfiguredProvider {
    fn stream(
        &self,
        m: &Model,
        ctx: &Context,
        mut o: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        if o.api_key.is_none() {
            o.api_key.clone_from(&self.config.api_key);
        }
        self.config.stream_simple.stream(m, ctx, o)
    }
}
#[async_trait]
impl ModelProvider for ConfiguredProvider {
    fn id(&self) -> &str {
        &self.id
    }
    fn models(&self) -> &[Model] {
        &self.config.models
    }
    async fn configured(&self) -> Result<bool> {
        Ok(self.config.api_key.as_ref().is_some_and(|s| !s.is_empty()))
    }
    async fn resolve_auth(&self, _: &Model, options: &StreamOptions) -> Result<RequestAuth> {
        Ok(RequestAuth {
            api_key: options
                .api_key
                .clone()
                .or_else(|| self.config.api_key.clone()),
            ..Default::default()
        })
    }
}
impl Registration {
    pub fn register_provider(&self, p: Arc<dyn ModelProvider>) -> Result<()> {
        self.insert_provider(p, true)
    }
    pub fn register_provider_config(&self, id: &str, config: ProviderConfig) -> Result<()> {
        self.insert_provider(
            Arc::new(ConfiguredProvider {
                id: id.into(),
                config,
            }),
            false,
        )
    }
    fn insert_provider(&self, p: Arc<dyn ModelProvider>, native: bool) -> Result<()> {
        let group = self.group()?;
        if p.id().is_empty()
            || p.models().iter().any(|m| m.provider != p.id())
            || p.image_models().iter().any(|m| m.provider != p.id())
        {
            return Err("Provider id does not match registered models".into());
        }
        let id = p.id().to_owned();
        group.providers.lock().unwrap().insert(id, (native, p));
        Ok(())
    }
}
type Providers = IndexMap<String, Arc<dyn ModelProvider>>;
pub(crate) type ProviderList = IndexMap<String, (bool, Arc<dyn ModelProvider>)>;
pub struct SessionModels {
    host: Arc<dyn ModelRuntime>,
    groups: Vec<Weak<crate::registration::Group>>,
}
impl Runner {
    pub fn model_registry(&self, host: Arc<dyn ModelRuntime>) -> SessionModels {
        SessionModels {
            host,
            groups: self.groups.iter().map(Arc::downgrade).collect(),
        }
    }
}
impl SessionModels {
    fn provider_groups(&self) -> [Providers; 2] {
        let mut configured = IndexMap::new();
        let mut native = IndexMap::new();
        for group in self.groups.iter().filter_map(Weak::upgrade) {
            for (id, (is_native, p)) in group.providers.lock().unwrap().iter() {
                if *is_native {
                    native.insert(id.clone(), p.clone());
                } else {
                    configured.insert(id.clone(), p.clone());
                }
            }
        }
        configured.retain(|id, _| !native.contains_key(id));
        [native, configured]
    }

    fn providers(&self) -> Providers {
        let [native, mut configured] = self.provider_groups();
        configured.extend(native);
        configured
    }

    fn ordered_models(
        &self,
        host: impl Iterator<Item = Model>,
        native: Vec<Model>,
        configured: Vec<Model>,
    ) -> Vec<Model> {
        if native.is_empty() && configured.is_empty() {
            return host.collect();
        }
        const NATIVE: u8 = 1;
        const HOST: u8 = 2;
        const EXTENSION: u8 = 3;
        let mut models: Vec<_> = native
            .into_iter()
            .map(|model| (model, NATIVE))
            .chain(host.map(|model| (model, HOST)))
            .chain(configured.into_iter().map(|model| (model, EXTENSION)))
            .collect();
        models.sort_by_cached_key(|(model, group)| {
            if let Some(order) = self.host.builtin_provider_order(&model.provider) {
                (0, order)
            } else if *group != NATIVE
                && let Some(order) = self.host.configured_provider_order(&model.provider)
            {
                (HOST, order)
            } else {
                (*group, usize::MAX)
            }
        });
        models.into_iter().map(|(model, _)| model).collect()
    }

    pub fn get_all(&self) -> Vec<Model> {
        let [native, configured] = self.provider_groups();
        let host = self
            .host
            .models()
            .filter(|m| !native.contains_key(&m.provider) && !configured.contains_key(&m.provider))
            .cloned();
        let models = |group: &Providers| {
            group
                .values()
                .flat_map(|p| p.models().iter().cloned())
                .collect()
        };
        self.ordered_models(host, models(&native), models(&configured))
    }
    pub fn find(&self, provider: &str, id: &str) -> Option<Model> {
        if let Some(p) = self.providers().get(provider) {
            p.models().iter().find(|m| m.id == id).cloned()
        } else {
            self.host.find(provider, id).cloned()
        }
    }
    pub async fn get_available(&self) -> Result<Vec<Model>> {
        self.get_available_for(None).await
    }
    pub async fn get_available_for(&self, provider: Option<&str>) -> Result<Vec<Model>> {
        let [native, configured] = self.provider_groups();
        let host = self
            .host
            .available_models(provider)
            .await?
            .into_iter()
            .filter(|m| !native.contains_key(&m.provider) && !configured.contains_key(&m.provider))
            .cloned();
        let mut extension_models = [Vec::new(), Vec::new()];
        for (providers, models) in [&native, &configured]
            .into_iter()
            .zip(&mut extension_models)
        {
            for p in providers.values() {
                if provider.is_none_or(|id| p.id() == id)
                    && !p.models().is_empty()
                    && p.configured().await?
                {
                    models.extend_from_slice(p.models());
                }
            }
        }
        let [native, configured] = extension_models;
        Ok(self.ordered_models(host, native, configured))
    }

    pub async fn get_available_images(&self) -> Result<Vec<ImageModelInfo>> {
        Ok(self
            .extension_images(None)
            .await?
            .into_values()
            .flatten()
            .collect())
    }

    /// Includes every replaced provider, even if it is unconfigured or offers no images.
    pub async fn extension_images(
        &self,
        provider: Option<&str>,
    ) -> Result<IndexMap<String, Vec<ImageModelInfo>>> {
        let mut out = IndexMap::new();
        for (id, p) in self.providers() {
            if provider.is_none_or(|provider| provider == id) {
                let images = if !p.image_models().is_empty() && p.configured().await? {
                    p.image_models().to_vec()
                } else {
                    Vec::new()
                };
                out.insert(id, images);
            }
        }
        Ok(out)
    }
    pub async fn has_configured_auth(&self, id: &str) -> Result<bool> {
        if let Some(p) = self.providers().get(id) {
            p.configured().await
        } else {
            Ok(!self.host.available_models(Some(id)).await?.is_empty())
        }
    }
    pub async fn get_provider_auth(&self, id: &str) -> Result<Option<RequestAuth>> {
        let Some(m) = self.get_all().into_iter().find(|m| m.provider == id) else {
            return Ok(None);
        };
        self.get_api_key_and_headers(&m, &Default::default())
            .await
            .map(Some)
    }
    pub async fn get_api_key_and_headers(
        &self,
        m: &Model,
        o: &StreamOptions,
    ) -> Result<RequestAuth> {
        if let Some(p) = self.providers().get(&m.provider) {
            p.resolve_auth(m, o).await
        } else {
            self.host.resolve_auth(m, o).await
        }
    }
    pub async fn complete(
        &self,
        m: &Model,
        ctx: &Context,
        o: StreamOptions,
    ) -> Result<AssistantMessage> {
        self.stream(m, ctx, o)?.result().await
    }
    pub async fn generate_images(
        &self,
        provider: &str,
        id: &str,
        ctx: ImagesContext,
        signal: CancellationToken,
    ) -> Result<AssistantImages> {
        let p = self
            .providers()
            .shift_remove(provider)
            .ok_or("Image provider is unavailable")?;
        p.generate_images(id, ctx, signal).await
    }
}
impl StreamFn for SessionModels {
    fn stream(
        &self,
        m: &Model,
        ctx: &Context,
        o: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        if let Some(p) = self.providers().get(&m.provider) {
            p.stream(m, ctx, o)
        } else {
            self.host.stream(m, ctx, o)
        }
    }
}
