use crate::ProviderModel;
use felan_catalog::{account_allows_model, registry::ModelRegistry};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;

pub(crate) const SYSTEM_ONE: &str = "typesafe-system-one";
pub(crate) const WORKERS_AI: &str = "cloudflare-workers-ai-system-one";
pub(crate) const LLAMA: &str = "llama-cpp-classify";
pub(crate) const DECISIONS: &str = "openai-decisions";
pub(crate) const PI_DECISION: &str = "pi-decision";
pub(crate) const PI_IMAGE: &str = "pi-image";
pub(crate) const OPENROUTER_CHAT_IMAGES: &str = "openrouter-chat-images";
pub(crate) const OPENROUTER_IMAGES: &str = "openrouter-images";

/// The map contains only providers the host found authenticated. Use null for ambient auth with no stored credential.
pub fn available_classifiers(
    catalog: &ModelRegistry,
    authenticated: &IndexMap<String, Value>,
) -> Vec<ProviderModel> {
    available(catalog, authenticated, "classifier", |api| {
        matches!(
            api,
            SYSTEM_ONE | WORKERS_AI | DECISIONS | LLAMA | PI_DECISION
        )
    })
}

pub fn available_image_models(
    catalog: &ModelRegistry,
    authenticated: &IndexMap<String, Value>,
) -> Vec<ProviderModel> {
    available(catalog, authenticated, "image", |api| {
        matches!(api, OPENROUTER_CHAT_IMAGES | OPENROUTER_IMAGES | PI_IMAGE)
    })
}

fn available(
    catalog: &ModelRegistry,
    authenticated: &IndexMap<String, Value>,
    kind: &str,
    supports: impl Fn(&str) -> bool,
) -> Vec<ProviderModel> {
    catalog
        .providers()
        .filter_map(|provider| authenticated.get(provider).map(|auth| (provider, auth)))
        .flat_map(|(provider, auth)| {
            catalog.provider_models(provider).iter().filter(move |m| {
                m["type"] == kind
                    && m["id"]
                        .as_str()
                        .is_some_and(|id| account_allows_model(provider, id, kind, auth))
            })
        })
        .filter(|m| m["api"].as_str().is_some_and(&supports))
        .filter_map(|m| ProviderModel::deserialize(m).ok())
        .collect()
}

pub struct Selection<'a> {
    pub model: Option<&'a ProviderModel>,
    pub warnings: Vec<&'static str>,
}

pub fn select_classifier<'a>(models: &'a [ProviderModel], configured: &str) -> Selection<'a> {
    if configured != "auto"
        && let Some(model) = models.iter().find(|m| {
            configured
                .strip_prefix(&m.provider)
                .and_then(|tail| tail.strip_prefix('/'))
                == Some(&m.id)
        })
    {
        return Selection {
            model: Some(model),
            warnings: Vec::new(),
        };
    }
    Selection {
        model: models.iter().min_by_key(|m| preference(m)),
        warnings: if configured == "auto" {
            Vec::new()
        } else {
            vec!["Configured classifier model is unavailable; using Auto."]
        },
    }
}

fn preference(model: &ProviderModel) -> u8 {
    match (model.provider.as_str(), model.id.as_str()) {
        ("typesafe", "jev-latest") => 0,
        ("openrouter", "typesafe/jev-1.13") => 1,
        (_, id)
            if id.rsplit('/').enumerate().any(|(i, part)| {
                let (prefix, rest) = part.split_at_checked(3).unwrap_or_default();
                prefix.eq_ignore_ascii_case("jev")
                    && (rest.starts_with(['-', '.']) || rest.is_empty() && i == 0)
            }) =>
        {
            2
        }
        _ => 3,
    }
}
