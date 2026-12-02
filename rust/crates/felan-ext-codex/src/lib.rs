//! Codex model policy, deferred compaction, image provider and patch tool.
mod compaction;
mod images;
mod patch;
mod policy;

use async_trait::async_trait;
use felan_extension::{
    ExecutionContribution, Extension, HostActions, Init, Result,
    config::{Config, ConfigDefinition},
    hooks::{BeforeProviderRequest, ModelSelect, SessionStart},
    services::{MODELS_SERVICE, Requirements, ServiceAccess},
};
use felan_models::Model;
use felan_models_responses::ResponsesOptions;
use serde_json::Value;
use std::sync::{Arc, Mutex};

pub struct CodexExtension;
impl CodexExtension {
    pub fn validate_config(value: &Value, source: &str) -> Result<Config> {
        policy::validate(value, source)
    }
    pub fn prepare_response_options(
        config: &Config,
        model: &Model,
        options: &mut ResponsesOptions,
    ) {
        policy::Policy::new(config).stream_options(model, options);
    }
}

#[derive(Default)]
struct ToolSelection(Mutex<Option<Vec<String>>>);
impl ToolSelection {
    fn synchronize(&self, host: &dyn HostActions, model: Option<&Model>) -> Result<()> {
        let mut current = host.get_active_tools()?;
        current.retain(|n| n != "apply_patch");
        {
            let mut baseline = self.0.lock().unwrap();
            let ordinary = baseline.get_or_insert_with(|| {
                current
                    .iter()
                    .filter(|n| matches!(n.as_str(), "edit" | "write"))
                    .cloned()
                    .collect()
            });
            if policy::eligible(model) {
                current.retain(|n| !matches!(n.as_str(), "edit" | "write"));
                current.push("apply_patch".into());
            } else {
                for name in ordinary.iter() {
                    if !current.contains(name) {
                        current.push(name.clone());
                    }
                }
            }
        }
        host.set_active_tools(current)
    }
}

#[async_trait]
impl Extension for CodexExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-codex"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(policy::definition())
    }
    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![MODELS_SERVICE.key()],
            ..Default::default()
        }
    }
    fn execution(
        &self,
        config: &Config,
        _: &ServiceAccess,
    ) -> Option<Arc<dyn ExecutionContribution>> {
        Some(Arc::new(policy::Policy::new(config)))
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        images::register(init).await?;
        compaction::register(init)?;
        patch::register(init)?;
        let reg = &init.api.registration;
        let policy = policy::Policy::new(&init.api.config);
        reg.on::<BeforeProviderRequest>(move |e, ctx| {
            let reply = policy.request(&mut e.payload, ctx.model.as_ref());
            Box::pin(async move { Ok(reply) })
        })?;
        let tools = Arc::new(ToolSelection::default());
        let selection = tools.clone();
        let host = init.api.actions.clone();
        reg.on::<SessionStart>(move |_, ctx| {
            let r = selection.synchronize(host.as_ref(), ctx.model.as_ref());
            Box::pin(async move { r.map(|_| None) })
        })?;
        let host = init.api.actions.clone();
        reg.on::<ModelSelect>(move |e, _| {
            let r = tools.synchronize(host.as_ref(), Some(&e.model));
            Box::pin(async move { r.map(|_| None) })
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod parity;
