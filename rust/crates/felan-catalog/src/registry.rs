//! Offline model registry. The host supplies credentials and environment snapshots.

use std::{borrow::Cow, fs, io, path::Path};

use felan_models::{Model, ModelReference};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;

use crate::{BuiltinCatalog, builtin_catalog, host::ModelsCache, restored_models};

mod auth;
mod compose;
mod config;

pub use auth::{RequestAuth, RequestAuthInput};

struct Provider {
    definition: Cow<'static, Value>,
    models: Cow<'static, [Value]>,
    ambient_auth_provider: Option<&'static str>,
    composed: bool,
    chat: IndexMap<String, usize>,
}

pub struct ModelRegistry {
    providers: IndexMap<String, Provider>,
    config: Value,
    models: Vec<Cow<'static, Model>>,
    diagnostics: Vec<String>,
}

impl Default for ModelRegistry {
    fn default() -> Self {
        Self::build(Value::Null, None, None)
    }
}

impl ModelRegistry {
    /// Loads one explicit models.json path. A missing file uses the built-in catalog.
    pub fn load(path: impl AsRef<Path>) -> Self {
        Self::load_with_store(path, None)
    }

    pub fn load_with_store(path: impl AsRef<Path>, store: Option<&ModelsCache>) -> Self {
        let path = path.as_ref();
        match fs::read(path) {
            Ok(bytes) => Self::from_json_with_store(&String::from_utf8_lossy(&bytes), path, store),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Self::build(Value::Null, store, None)
            }
            Err(error) => Self::build(
                Value::Null,
                store,
                Some(format!(
                    "Failed to load models.json: {error}\n\nFile: {}",
                    path.display()
                )),
            ),
        }
    }

    pub fn from_json(text: &str, path: impl AsRef<Path>) -> Self {
        Self::from_json_with_store(text, path, None)
    }

    /// Applies user overlays after restoring the decoded per-provider cache entries.
    pub fn from_json_with_store(
        text: &str,
        path: impl AsRef<Path>,
        store: Option<&ModelsCache>,
    ) -> Self {
        match config::parse(text, path.as_ref()) {
            Ok(config) => Self::build(config, store, None),
            Err(error) => Self::build(Value::Null, store, Some(error)),
        }
    }

    fn build(config: Value, store: Option<&ModelsCache>, error: Option<String>) -> Self {
        let catalog = builtin_catalog();
        let mut registry = Self {
            providers: IndexMap::new(),
            config: Value::Null,
            models: Vec::new(),
            diagnostics: error.into_iter().collect(),
        };
        let custom = || compose::entries(&config).filter(|(id, _)| catalog.provider(id).is_none());
        let ids = catalog
            .providers()
            .chain(
                custom()
                    .filter(|(_, c)| radius_gateway(c).is_some())
                    .map(|(id, _)| id.as_str()),
            )
            .chain(
                custom()
                    .filter(|(_, c)| radius_gateway(c).is_none())
                    .map(|(id, _)| id.as_str()),
            );
        for id in ids {
            let overlay = config.get(id);
            let base = base_provider(catalog, id, overlay, store);
            if let Some(overlay) = overlay {
                match compose::provider(id, base.as_ref(), overlay)
                    .and_then(|p| registry.insert(id, p))
                {
                    Ok(()) => continue,
                    Err(error) => registry
                        .diagnostics
                        .push(format!("Provider \"{id}\": {error}")),
                }
            }
            if let Some(base) = base
                && let Err(error) = registry.insert(id, base)
            {
                registry
                    .diagnostics
                    .push(format!("Provider \"{id}\": {error}"));
            }
        }
        registry.config = config;
        registry
    }

    fn insert(&mut self, id: &str, mut provider: Provider) -> Result<(), String> {
        let mut models = Vec::new();
        for raw in provider
            .models
            .iter()
            .filter(|v| compose::kind(v) == "chat")
        {
            let model = match (&provider.models, raw["id"].as_str()) {
                (Cow::Borrowed(_), Some(model_id)) if !provider.composed => {
                    builtin_catalog().find(id, model_id).map(Cow::Borrowed)
                }
                _ => None,
            };
            let model = match model {
                Some(model) => model,
                None => Cow::Owned(Model::deserialize(raw).map_err(|error| error.to_string())?),
            };
            let index = self.models.len() + models.len();
            provider.chat.entry(model.id.clone()).or_insert(index);
            models.push(model);
        }
        self.models.extend(models);
        self.providers.insert(id.into(), provider);
        Ok(())
    }

    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    pub fn error(&self) -> Option<String> {
        (!self.diagnostics.is_empty()).then(|| self.diagnostics.join("\n\n"))
    }

    pub fn providers(&self) -> impl ExactSizeIterator<Item = &str> {
        self.providers.keys().map(String::as_str)
    }

    pub fn provider(&self, id: &str) -> Option<&Value> {
        Some(&self.providers.get(id)?.definition)
    }

    pub fn provider_models(&self, id: &str) -> &[Value] {
        self.providers
            .get(id)
            .map(|p| p.models.as_ref())
            .unwrap_or_default()
    }

    pub fn get_all(&self) -> impl ExactSizeIterator<Item = &Model> {
        self.models.iter().map(Cow::as_ref)
    }

    pub fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        let index = *self.providers.get(provider)?.chat.get(id)?;
        self.models.get(index).map(Cow::as_ref)
    }

    pub fn get(&self, reference: &ModelReference) -> Option<&Model> {
        self.find(&reference.provider, &reference.id)
    }

    pub fn find_of_type(&self, kind: &str, provider: &str, id: &str) -> Option<&Value> {
        self.provider_models(provider)
            .iter()
            .find(|raw| compose::kind(raw) == kind && raw["id"] == id)
    }
}

fn radius_gateway(config: &Value) -> Option<&str> {
    (config["oauth"] == "radius")
        .then(|| config["baseUrl"].as_str())
        .flatten()
}

fn base_provider(
    catalog: &'static BuiltinCatalog,
    id: &str,
    config: Option<&Value>,
    store: Option<&ModelsCache>,
) -> Option<Provider> {
    let radius_gateway = config.and_then(radius_gateway);
    let builtin = catalog.provider(if radius_gateway.is_some() {
        "radius"
    } else {
        id
    })?;
    let ambient_auth_provider = builtin["auth"]
        .get("apiKey")
        .and_then(|_| builtin["id"].as_str());
    let definition = if radius_gateway.is_some() {
        let mut radius = builtin.clone();
        let name = config.and_then(|c| c["name"].as_str()).unwrap_or(id);
        radius["id"] = Value::String(id.into());
        radius["name"] = Value::String(name.into());
        radius["auth"]["oauth"]["name"] = Value::String(name.into());
        Cow::Owned(radius)
    } else {
        Cow::Borrowed(builtin)
    };
    let mut baseline = catalog.provider_models(id);
    if let Some(url) = radius_gateway {
        let gateway = url
            .strip_suffix("/v1/")
            .or_else(|| url.strip_suffix("/v1"))
            .unwrap_or(url);
        baseline = if matches!(
            gateway.trim_end_matches('/'),
            "https://radius.pi.dev" | "radius.pi.dev"
        ) {
            catalog.provider_models("radius")
        } else {
            &[]
        };
    }
    let stored = store.and_then(|s| s.get(id));
    let models = if radius_gateway.is_some() && id != "radius" {
        let models = if let Some(entry) = stored {
            entry["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|model| model["provider"] == id && compose::known_kind(model))
                .cloned()
                .collect()
        } else {
            baseline
                .iter()
                .cloned()
                .map(|mut model| {
                    model["provider"] = Value::String(id.into());
                    model
                })
                .collect()
        };
        Cow::Owned(models)
    } else if stored.is_some() {
        Cow::Owned(
            restored_models(id, baseline, stored, Some(catalog.generated_at()))
                .into_iter()
                .filter(|model| compose::known_kind(model))
                .cloned()
                .collect(),
        )
    } else {
        Cow::Borrowed(baseline)
    };
    Some(Provider {
        definition,
        models,
        ambient_auth_provider,
        composed: false,
        chat: IndexMap::new(),
    })
}
