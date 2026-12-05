//! Built-in provider and model catalog and model reference resolution.

mod catalog;
pub mod discovery;

mod environment;
pub mod host;
pub mod registry;
pub mod resolver;
mod restored;

pub use catalog::{
    BuiltinCatalog, account_allows_model, builtin_catalog, default_model, default_models,
    supported_thinking_levels,
};
pub use environment::{env_api_key, find_env_keys};
pub use felan_models::{Model, ModelReference, clamp_thinking_level};
pub use restored::restored_models;
