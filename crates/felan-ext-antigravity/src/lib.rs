//! The Antigravity model provider.
mod activation;
mod cli;
mod config;
mod contracts;
#[cfg(unix)]
mod events;
mod models;
mod process;
mod prompt;
#[cfg(unix)]
mod provider;
#[cfg(unix)]
mod session_files;
#[cfg(unix)]
mod tool_bridge;

use activation::Discovery;
use async_trait::async_trait;
#[cfg(unix)]
use felan_extension::providers::ProviderConfig;
use felan_extension::{
    Extension, Init, Result,
    config::{Config, ConfigDefinition},
};
use felan_runtime::AgentRuntime;
use std::sync::Arc;
#[cfg(unix)]
use std::sync::{Mutex, Weak};

pub use contracts::PROVIDER_ID;

#[derive(Clone, Default)]
pub struct AntigravityExtension {
    discovery: Arc<Discovery>,
    #[cfg(unix)]
    active: Arc<Mutex<Vec<Weak<provider::Provider>>>>,
}

impl AntigravityExtension {
    pub async fn is_ready(&self, runtime: &dyn AgentRuntime, config: &Config) -> bool {
        self.discovery.ready(runtime, config).await
    }

    pub fn worker_for(&self, runtime: &Arc<dyn AgentRuntime>) -> impl Extension + use<> {
        #[cfg(not(unix))]
        let _ = runtime;
        Worker {
            #[cfg(unix)]
            provider: self
                .active
                .lock()
                .unwrap()
                .iter()
                .rev()
                .filter_map(Weak::upgrade)
                .find(|p| p.owns_runtime(runtime)),
        }
    }
}
struct Worker {
    #[cfg(unix)]
    provider: Option<Arc<provider::Provider>>,
}

#[async_trait]
impl Extension for Worker {
    fn name(&self) -> &str {
        "@felan-ai/ext-antigravity/worker-session"
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        #[cfg(unix)]
        if let Some(provider) = &self.provider {
            provider.hooks(init)?;
        }
        #[cfg(not(unix))]
        let _ = init;
        Ok(())
    }
}

#[async_trait]
impl Extension for AntigravityExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-antigravity"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(config::definition())
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let rt = &init.api.runtime;
        let (settings, path) = match self.discovery.locate(rt.as_ref(), &init.api.config).await {
            Ok(Some(located)) => located,
            Ok(None) => return Ok(()),
            Err(notice) => {
                notice.log(rt.as_ref());
                return Ok(());
            }
        };
        #[cfg(unix)]
        {
            let entries = match self.discovery.models(rt.as_ref(), &path).await {
                Ok(entries) => entries,
                Err(notice) => {
                    notice.log(rt.as_ref());
                    return Ok(());
                }
            };
            let models = models::to_models(&entries, settings.context_window);
            let provider = Arc::new(provider::Provider::new(
                rt.clone(),
                path,
                entries,
                (&init.api.agent_dir).into(),
            ));
            provider.hooks(init)?;
            init.api.registration.register_provider_config(
                PROVIDER_ID,
                ProviderConfig {
                    models,
                    api_key: Some("not-used".into()),
                    stream_simple: provider.clone(),
                },
            )?;
            let mut active = self.active.lock().unwrap();
            active.retain(|p| p.strong_count() > 0);
            active.push(Arc::downgrade(&provider));
        }
        #[cfg(not(unix))]
        let _ = (settings, path);
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod test_support;
