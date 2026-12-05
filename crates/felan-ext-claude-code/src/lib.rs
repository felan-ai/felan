//! The Claude Code model provider and its managed SDK command.
mod command;
mod events;
mod history;
mod managed;
mod models;
mod pipe;
mod prompts;
mod provider;
mod transcript;
use async_trait::async_trait;
use felan_extension::{
    ExecutionContribution, Extension, Init, Result,
    config::{Config, ConfigDefinition},
    providers::ProviderConfig,
    services::{RUNTIME_DEPENDENCIES_SERVICE, Requirements, ServiceAccess},
};
use felan_models::Model;
use felan_runtime::{AgentRuntime, CancellationToken, RuntimeKind, StorageScope};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
#[derive(Clone, Default)]
pub struct ClaudeCodeExtension {
    active: Arc<Mutex<Vec<Weak<provider::Provider>>>>,
}

pub use managed::InspectionError;

struct Worker(Option<Arc<provider::Provider>>);
#[async_trait]
impl Extension for Worker {
    fn name(&self) -> &str {
        "@felan-ai/ext-claude-code/worker-session"
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        if let Some(provider) = &self.0 {
            provider.hooks(init)?;
        }
        Ok(())
    }
}
impl ClaudeCodeExtension {
    pub const SDK_VERSION: &str = managed::VERSION;

    pub fn worker_for(&self, runtime: &Arc<dyn AgentRuntime>) -> impl Extension + use<> {
        Worker(
            self.active
                .lock()
                .unwrap()
                .iter()
                .rev()
                .filter_map(Weak::upgrade)
                .find(|p| p.owns_runtime(runtime)),
        )
    }
    pub fn host_models(config: &Config) -> Vec<Model> {
        models::selected(config, None)
    }
    pub async fn install(runtime: &dyn AgentRuntime, on_status: impl Fn(&str)) -> Result<PathBuf> {
        Self::install_with_signal(runtime, &CancellationToken::new(), on_status).await
    }
    pub async fn install_with_signal(
        runtime: &dyn AgentRuntime,
        signal: &CancellationToken,
        on_status: impl Fn(&str),
    ) -> Result<PathBuf> {
        managed::install(runtime, signal, on_status).await
    }
    pub async fn inspect(runtime: &dyn AgentRuntime) -> Result<PathBuf> {
        managed::inspect(runtime).await
    }
    pub async fn inspect_installation(
        runtime: &dyn AgentRuntime,
    ) -> std::result::Result<PathBuf, InspectionError> {
        managed::inspect_installation(runtime).await
    }
}
impl ExecutionContribution for ClaudeCodeExtension {
    fn supports_native_thinking_updates(&self, m: &Model) -> bool {
        models::native(m)
    }
}
#[async_trait]
impl Extension for ClaudeCodeExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-claude-code"
    }
    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![RUNTIME_DEPENDENCIES_SERVICE.key()],
            ..Default::default()
        }
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(command::definition())
    }
    fn execution(&self, _: &Config, _: &ServiceAccess) -> Option<Arc<dyn ExecutionContribution>> {
        Some(Arc::new(Self::default()))
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let registered = Arc::new(AtomicBool::new(false));
        command::register(init, registered.clone())?;
        let rt = init.api.runtime.clone();
        let config = init.api.config.clone();
        let entry = match managed::inspect(rt.as_ref()).await {
            Ok(entry) => entry,
            Err(e) => {
                rt.logger().warn(
                    [("reason".into(), Value::String(e))].into_iter().collect(),
                    Some("Claude Code provider not registered: SDK unavailable"),
                );
                return Ok(());
            }
        };
        let offered = match pipe::probe(rt.as_ref(), &entry, &config).await {
            Ok(rows) => rows,
            Err(e) => {
                let fields = [("error".into(), Value::String(e.clone()))]
                    .into_iter()
                    .collect();
                if e.starts_with("Invalid Claude Agent SDK")
                    || e.starts_with("Could not load Claude Agent SDK")
                {
                    rt.logger().error(fields,Some("Claude Code provider not registered: could not activate the bridge; run /claude-code install"));
                } else {
                    rt.logger().warn(fields,Some("Claude Code provider not registered: Claude Code did not list its models; check that Claude Code is signed in"));
                }
                return Ok(());
            }
        };
        let cwd = if rt.kind() != RuntimeKind::Host {
            let s = rt.storage(StorageScope::Agent);
            let p = Path::new("claude-code/workspace");
            if let Err(e) = s.mkdir(p, true).await {
                rt.logger().error([("error".into(),Value::String(e.to_string()))].into_iter().collect(),Some("Claude Code provider not registered: could not activate the bridge; run /claude-code install"));
                return Ok(());
            }
            Some(s.root().join(p))
        } else {
            None
        };
        let models = models::selected(&config, Some(&offered));
        let provider = Arc::new(provider::Provider::new(rt, entry, config, cwd));
        provider.hooks(init)?;
        init.api.registration.register_provider_config(
            "claude-code",
            ProviderConfig {
                models,
                api_key: Some("not-used".into()),
                stream_simple: provider.clone(),
            },
        )?;
        let mut active = self.active.lock().unwrap();
        active.retain(|p| p.strong_count() > 0);
        active.push(Arc::downgrade(&provider));
        registered.store(true, Ordering::Release);
        Ok(())
    }
}
