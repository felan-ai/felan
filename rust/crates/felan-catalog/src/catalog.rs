use std::sync::LazyLock;

use felan_models::{Model, ModelReference};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeneratedCatalog {
    default_models: IndexMap<String, String>,
    model_schema: Value,
    models_config_schema: Value,
    generated_at: u64,
    providers: Vec<Provider>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    definition: Value,
    models: Vec<Value>,
    env_keys: Vec<String>,
    #[serde(skip)]
    chat_by_id: IndexMap<String, usize>,
}

pub struct BuiltinCatalog {
    defaults: IndexMap<String, String>,
    providers: IndexMap<String, Provider>,
    models: Vec<Model>,
    model_schema: Value,
    models_config_schema: Value,
    generated_at: u64,
}

impl BuiltinCatalog {
    fn load() -> Self {
        let data = felan_json::parse(include_str!("../data/catalog.json"))
            .expect("generated catalog is JSON");
        let data =
            GeneratedCatalog::deserialize(data).expect("generated catalog matches its schema");
        let mut providers = IndexMap::new();
        let mut models = Vec::new();
        for mut provider in data.providers {
            let id = provider.definition["id"]
                .as_str()
                .expect("built-in provider has an id")
                .to_owned();
            for value in &provider.models {
                if value["type"] == "chat" {
                    let model = Model::deserialize(value)
                        .expect("built-in chat model matches the adapter contract");
                    provider.chat_by_id.insert(model.id.clone(), models.len());
                    models.push(model);
                }
            }
            providers.insert(id, provider);
        }
        Self {
            defaults: data.default_models,
            models,
            providers,
            generated_at: data.generated_at,
            model_schema: data.model_schema,
            models_config_schema: data.models_config_schema,
        }
    }

    pub fn generated_at(&self) -> u64 {
        self.generated_at
    }

    pub fn providers(&self) -> impl ExactSizeIterator<Item = &str> {
        self.providers.keys().map(String::as_str)
    }

    pub fn provider(&self, id: &str) -> Option<&Value> {
        Some(&self.providers.get(id)?.definition)
    }

    /// Full definitions, including non-chat models and provider-specific metadata.
    pub fn provider_models(&self, id: &str) -> &[Value] {
        self.providers
            .get(id)
            .map(|p| p.models.as_slice())
            .unwrap_or_default()
    }

    pub fn model_schema(&self) -> &Value {
        &self.model_schema
    }

    pub fn models_config_schema(&self) -> &Value {
        &self.models_config_schema
    }

    pub fn models(&self) -> &[Model] {
        &self.models
    }

    pub fn get(&self, reference: &ModelReference) -> Option<&Model> {
        self.find(&reference.provider, &reference.id)
    }

    pub fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        let position = self.providers.get(provider)?.chat_by_id.get(id)?;
        self.models.get(*position)
    }

    pub fn env_keys(&self, provider: &str) -> &[String] {
        self.providers
            .get(provider)
            .map(|p| p.env_keys.as_slice())
            .unwrap_or_default()
    }
}

pub fn builtin_catalog() -> &'static BuiltinCatalog {
    static CATALOG: LazyLock<BuiltinCatalog> = LazyLock::new(BuiltinCatalog::load);
    &CATALOG
}

pub fn default_models() -> &'static IndexMap<String, String> {
    &builtin_catalog().defaults
}

pub fn default_model(provider: &str) -> Option<&'static str> {
    default_models().get(provider).map(String::as_str)
}

pub fn supported_thinking_levels(model: &Model) -> impl Iterator<Item = &'static str> + '_ {
    ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .filter(|level| {
            if !model.reasoning {
                return *level == "off";
            }
            match model
                .thinking_level_map
                .as_ref()
                .and_then(|map| map.get(*level))
            {
                Some(mapped) => mapped.is_some(),
                None => !matches!(*level, "xhigh" | "max"),
            }
        })
}

pub fn account_allows_model(provider: &str, id: &str, kind: &str, credential: &Value) -> bool {
    if credential["type"] != "oauth" {
        return true;
    }
    match provider {
        "openai" => kind != "classifier",
        "github-copilot" => {
            let key = if kind == "classifier" {
                "availableClassifierModelIds"
            } else {
                "availableModelIds"
            };
            credential[key].as_array().is_none_or(|ids| {
                !ids.iter().all(Value::is_string) || ids.iter().any(|value| value == id)
            })
        }
        _ => true,
    }
}
