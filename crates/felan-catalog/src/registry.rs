//! Offline model registry. The host supplies credentials and environment snapshots.

use std::{borrow::Cow, fs, io, path::Path};

use felan_models::{Model, ModelReference};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{
    BuiltinCatalog, builtin_catalog, discovery::radius, host::ModelsCache, restored_models,
};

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

struct LegacyRadius<'a> {
    configs: &'a Map<String, Value>,
    imports: &'a mut Map<String, Value>,
    checked_at: u64,
}

impl Default for ModelRegistry {
    fn default() -> Self {
        Self::build(Value::Null, None, None, None)
    }
}

impl ModelRegistry {
    /// Loads one explicit models.json path. A missing file uses the built-in catalog.
    pub fn load(path: impl AsRef<Path>) -> Self {
        Self::load_with_store(path, None)
    }

    pub fn load_with_store(path: impl AsRef<Path>, store: Option<&ModelsCache>) -> Self {
        Self::load_file(path.as_ref(), store, None)
    }

    /// Restores legacy Radius chat models and returns cache entries for the host to save.
    pub fn load_with_legacy_radius(
        path: impl AsRef<Path>,
        store: Option<&ModelsCache>,
        configs: &Map<String, Value>,
        checked_at: u64,
    ) -> (Self, Map<String, Value>) {
        let mut imports = Map::new();
        let registry = Self::load_file(
            path.as_ref(),
            store,
            Some(LegacyRadius {
                configs,
                imports: &mut imports,
                checked_at,
            }),
        );
        (registry, imports)
    }

    fn load_file(
        path: &Path,
        store: Option<&ModelsCache>,
        legacy: Option<LegacyRadius<'_>>,
    ) -> Self {
        let parsed = match fs::read(path) {
            Ok(bytes) => config::parse(&String::from_utf8_lossy(&bytes), path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Value::Null),
            Err(error) => Err(format!(
                "Failed to load models.json: {error}\n\nFile: {}",
                path.display()
            )),
        };
        match parsed {
            Ok(config) => Self::build(config, store, None, legacy),
            Err(error) => Self::build(Value::Null, store, Some(error), legacy),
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
            Ok(config) => Self::build(config, store, None, None),
            Err(error) => Self::build(Value::Null, store, Some(error), None),
        }
    }

    fn build(
        config: Value,
        store: Option<&ModelsCache>,
        error: Option<String>,
        mut legacy: Option<LegacyRadius<'_>>,
    ) -> Self {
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
            let stored = store.and_then(|s| s.get(id));
            let entry = if stored.is_none()
                && (id == "radius" || overlay.and_then(radius_gateway).is_some())
                && let Some(legacy) = &mut legacy
                && let Some(gateway) = legacy.configs.get(id)
                && let Some(models) = radius::models(id, gateway, false)
                && !models.is_empty()
            {
                legacy.imports.insert(
                    id.to_owned(),
                    json!({"models": models, "checkedAt": legacy.checked_at}),
                );
                legacy.imports.get(id)
            } else {
                stored
            };
            let base = base_provider(catalog, id, overlay, entry);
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

    /// Applies models.json to a native provider's supplied chat models without replacing its auth.
    /// A missing overlay returns None. On an error the caller can keep the supplied models.
    pub fn overlay_native_models(
        &self,
        id: &str,
        base: &[Model],
    ) -> Result<Option<Vec<Model>>, String> {
        let Some(config) = self.config.get(id) else {
            return Ok(None);
        };
        let compose = || -> Result<Vec<Model>, String> {
            let base = base
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<_, _>>()
                .map_err(|error| error.to_string())?;
            compose::models(id, base, config)?
                .iter()
                .map(|model| Model::deserialize(model).map_err(|error| error.to_string()))
                .collect()
        };
        compose()
            .map(Some)
            .map_err(|error| format!("Provider \"{id}\": {error}"))
    }

    pub fn insert_session_provider(
        &mut self,
        id: &str,
        definition: Value,
        models: Vec<Value>,
    ) -> Result<(), String> {
        if self.providers.shift_remove(id).is_some() {
            let start = self.models.iter().position(|model| model.provider == id);
            if let Some(start) = start {
                let size = self.models[start..]
                    .iter()
                    .take_while(|model| model.provider == id)
                    .count();
                self.models.drain(start..start + size);
                for provider in self.providers.values_mut() {
                    for index in provider.chat.values_mut().filter(|index| **index > start) {
                        *index -= size;
                    }
                }
            }
        }
        self.insert(
            id,
            Provider {
                definition: Cow::Owned(definition),
                models: Cow::Owned(models),
                ambient_auth_provider: None,
                composed: false,
                chat: IndexMap::new(),
            },
        )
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

    /// Returns the OAuth implementation ID and the optional configured Radius gateway.
    pub fn oauth_route(&self, id: &str) -> Option<(&str, Option<&str>)> {
        let (id, provider) = self.providers.get_key_value(id)?;
        provider.definition["auth"].get("oauth")?;
        if let Some(gateway) = self.config.get(id).and_then(radius_gateway) {
            Some(("radius", Some(gateway)))
        } else {
            Some((id, None))
        }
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
    if config["oauth"] != "radius" {
        return None;
    }
    let url = config["baseUrl"].as_str().filter(|url| !url.is_empty())?;
    Some(
        url.strip_suffix("/v1/")
            .or_else(|| url.strip_suffix("/v1"))
            .unwrap_or(url),
    )
}

fn base_provider(
    catalog: &'static BuiltinCatalog,
    id: &str,
    config: Option<&Value>,
    stored: Option<&Value>,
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
    if let Some(gateway) = radius_gateway {
        baseline = if radius::normalize_gateway(gateway) == radius::DEFAULT_GATEWAY {
            catalog.provider_models("radius")
        } else {
            &[]
        };
    }
    let models = if radius_gateway.is_some() {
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
                .map(Cow::into_owned)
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
