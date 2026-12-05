//! Verified session compaction and active-lineage recall.
mod cache_state;
mod compact;
mod config;
mod diagnostic;
mod expiry;
#[cfg(test)]
mod parity;
pub mod presentation;
mod prompt;
mod prune;
mod recall;
mod selection;
mod summary;

use async_trait::async_trait;
use felan_extension::{Extension, Init, Result, config::ConfigDefinition};

#[derive(Default)]
pub struct SessionCompactionExtension;

#[async_trait]
impl Extension for SessionCompactionExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-session-compaction"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(config::definition())
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let expiry = expiry::register(init)?;
        compact::register(init, expiry)?;
        recall::register(init)
    }
}
