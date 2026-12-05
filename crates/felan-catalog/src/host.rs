use serde_json::Value;

mod defaults;
mod listing;
mod store;

pub use defaults::{
    ClassifierSelection, FELAN_DEFAULT_MODEL_PER_PROVIDER, InitialModel, InitialModelOptions,
    ScopedModel, felan_default_model, select_initial_model, select_local_classifier_model,
};
pub use listing::{
    ImageModelInfo, ModelAccessError, ModelsView, PublicCost, PublicCostTier, TextModelInfo,
};
pub use store::{FileModelsStore, ModelsCache};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ModelKind {
    Chat,
    Image,
    Classifier,
}

impl ModelKind {
    pub fn from_definition(model: &Value) -> Option<Self> {
        if !model.is_object() {
            return None;
        }
        match model.get("type").filter(|value| !value.is_null()) {
            None => Some(Self::Chat),
            Some(value) => match value.as_str()? {
                "chat" => Some(Self::Chat),
                "image" => Some(Self::Image),
                "classifier" => Some(Self::Classifier),
                _ => None,
            },
        }
    }
}
