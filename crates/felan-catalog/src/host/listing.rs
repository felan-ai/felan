use std::fmt;

use felan_models::{Model, ModelCost, ModelReference};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ModelKind;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelAccessError {
    InvalidProviderId,
    InvalidReference,
    TextUnavailable,
    ImageUnavailable,
    ImageDiscoveryFailed,
}

impl fmt::Display for ModelAccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidProviderId => "Invalid provider ID.",
            Self::InvalidReference => "A provider and model ID are required.",
            Self::TextUnavailable => "Requested model is unavailable in this session.",
            Self::ImageUnavailable => "Requested image model is unavailable in this session.",
            Self::ImageDiscoveryFailed => "Image model discovery failed.",
        })
    }
}

impl std::error::Error for ModelAccessError {}

pub struct ModelsView<'a> {
    allowed: Option<&'a [ModelReference]>,
}

impl<'a> ModelsView<'a> {
    pub fn new(allowed: Option<&'a [ModelReference]>) -> Self {
        Self { allowed }
    }

    pub fn list_text<'m>(
        &self,
        available: impl IntoIterator<Item = &'m Model>,
        provider: Option<&str>,
    ) -> Result<Vec<TextModelInfo<'m>>, ModelAccessError> {
        validate_provider(provider)?;
        Ok(available
            .into_iter()
            .filter(|model| {
                provider.is_none_or(|id| id == model.provider)
                    && self.allows(&model.provider, &model.id)
            })
            .map(TextModelInfo::from)
            .collect())
    }

    pub fn list_images<'m>(
        &self,
        available: impl IntoIterator<Item = &'m Value>,
        provider: Option<&str>,
    ) -> Result<Vec<ImageModelInfo<'m>>, ModelAccessError> {
        validate_provider(provider)?;
        available
            .into_iter()
            .filter(|model| {
                ModelKind::from_definition(model) == Some(ModelKind::Image)
                    && provider.is_none_or(|id| model["provider"] == id)
                    && self.allowed.is_none_or(|allowed| {
                        allowed.iter().any(|reference| {
                            model["provider"] == reference.provider && model["id"] == reference.id
                        })
                    })
            })
            .map(ImageModelInfo::from_definition)
            .collect()
    }

    pub fn resolve_text<'m>(
        &self,
        available: impl IntoIterator<Item = &'m Model>,
        requested: &ModelReference,
    ) -> Result<&'m Model, ModelAccessError> {
        validate_reference(requested)?;
        if self.allows(&requested.provider, &requested.id)
            && let Some(model) = available
                .into_iter()
                .find(|model| model.provider == requested.provider && model.id == requested.id)
        {
            return Ok(model);
        }
        Err(ModelAccessError::TextUnavailable)
    }

    pub fn resolve_image<'m>(
        &self,
        available: impl IntoIterator<Item = &'m Value>,
        requested: &ModelReference,
    ) -> Result<&'m Value, ModelAccessError> {
        validate_reference(requested)?;
        if self.allows(&requested.provider, &requested.id)
            && let Some(model) = available.into_iter().find(|model| {
                ModelKind::from_definition(model) == Some(ModelKind::Image)
                    && model["provider"] == requested.provider
                    && model["id"] == requested.id
            })
        {
            return Ok(model);
        }
        Err(ModelAccessError::ImageUnavailable)
    }

    fn allows(&self, provider: &str, id: &str) -> bool {
        self.allowed.is_none_or(|allowed| {
            allowed
                .iter()
                .any(|reference| reference.provider == provider && reference.id == id)
        })
    }
}

fn validate_reference(reference: &ModelReference) -> Result<(), ModelAccessError> {
    if is_blank(&reference.provider) || is_blank(&reference.id) {
        return Err(ModelAccessError::InvalidReference);
    }
    Ok(())
}

fn validate_provider(provider: Option<&str>) -> Result<(), ModelAccessError> {
    if provider.is_some_and(is_blank) {
        return Err(ModelAccessError::InvalidProviderId);
    }
    Ok(())
}

fn is_blank(value: &str) -> bool {
    value
        .chars()
        .all(|ch| ch == '\u{feff}' || ch != '\u{85}' && ch.is_whitespace())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicCost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiers: Option<Vec<PublicCostTier>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicCostTier {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub input_tokens_above: f64,
}

impl From<&ModelCost> for PublicCost {
    fn from(cost: &ModelCost) -> Self {
        Self {
            input: cost.input,
            output: cost.output,
            cache_read: cost.cache_read,
            cache_write: cost.cache_write,
            tiers: cost.tiers.as_ref().map(|tiers| {
                tiers
                    .iter()
                    .map(|tier| PublicCostTier {
                        input: tier.input,
                        output: tier.output,
                        cache_read: tier.cache_read,
                        cache_write: tier.cache_write,
                        input_tokens_above: tier.input_tokens_above,
                    })
                    .collect()
            }),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextModelInfo<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub provider: &'a str,
    pub api: &'a str,
    pub input: &'a [String],
    pub cost: PublicCost,
    pub reasoning: bool,
    pub context_window: f64,
    pub max_tokens: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_level_map: Option<IndexMap<&'static str, Option<&'a str>>>,
}

impl<'a> From<&'a Model> for TextModelInfo<'a> {
    fn from(model: &'a Model) -> Self {
        let thinking_level_map = model.thinking_level_map.as_ref().map(|map| {
            ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
                .into_iter()
                .filter_map(|key| map.get(key).map(|value| (key, value.as_deref())))
                .collect()
        });
        Self {
            id: &model.id,
            name: &model.name,
            provider: &model.provider,
            api: &model.api,
            input: &model.input,
            cost: (&model.cost).into(),
            reasoning: model.reasoning,
            context_window: model.context_window,
            max_tokens: model.max_tokens,
            thinking_level_map,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ImageModelInfo<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub provider: &'a str,
    pub api: &'a str,
    pub input: Vec<&'a str>,
    pub cost: PublicCost,
    pub r#type: &'static str,
    pub output: Vec<&'a str>,
}

impl<'a> ImageModelInfo<'a> {
    fn from_definition(model: &'a Value) -> Result<Self, ModelAccessError> {
        #[derive(Deserialize)]
        struct ImageDefinition<'a> {
            id: &'a str,
            name: &'a str,
            provider: &'a str,
            api: &'a str,
            #[serde(borrow)]
            input: Vec<&'a str>,
            cost: ModelCost,
            #[serde(borrow)]
            output: Vec<&'a str>,
        }
        let image = ImageDefinition::deserialize(model)
            .map_err(|_| ModelAccessError::ImageDiscoveryFailed)?;
        Ok(Self {
            id: image.id,
            name: image.name,
            provider: image.provider,
            api: image.api,
            input: image.input,
            cost: (&image.cost).into(),
            r#type: "image",
            output: image.output,
        })
    }
}
