//! The Claude Code model provider.
mod command;
mod detect;
mod events;
mod history;
mod lines;
mod logging;
mod mcp;
mod mcp_stdio;
mod models;
mod pipe;
mod prompts;
mod provider;
mod query;
mod rate_limit;
mod rebuild;
mod transcript;
use async_trait::async_trait;
use felan_extension::{
    ExecutionContribution, Extension, Init, Result,
    config::{Config, ConfigDefinition},
    providers::ProviderConfig,
    services::ServiceAccess,
};
use felan_models::Model;
use felan_runtime::{AgentRuntime, CancellationToken, RuntimeKind, StorageScope};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};
#[derive(Clone, Default)]
pub struct ClaudeCodeExtension {
    active: Arc<Mutex<Vec<Weak<provider::Provider>>>>,
    discovery: Arc<detect::CliDiscovery>,
}

pub use detect::{
    DetectedClaudeCodeCli, MINIMUM_CLAUDE_CODE_VERSION, inspect_host_claude_code_cli,
};
#[derive(Debug)]
pub struct InspectionError {
    pub reason: String,
    pub installed_version: Option<String>,
}
pub use mcp_stdio::{
    ENTRY_ARG as CLAUDE_CODE_MCP_ENTRY_ARG, claude_code_mcp_entry, run_claude_code_mcp_stdio,
};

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
    pub const SDK_VERSION: &str = MINIMUM_CLAUDE_CODE_VERSION;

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
        _runtime: &dyn AgentRuntime,
        _signal: &CancellationToken,
        _on_status: impl Fn(&str),
    ) -> Result<PathBuf> {
        Err(
            "Felan does not install Claude Code. Install Claude Code and run `/reload` in Felan."
                .into(),
        )
    }
    pub async fn inspect(runtime: &dyn AgentRuntime) -> Result<PathBuf> {
        Self::inspect_installation(runtime)
            .await
            .map_err(|error| error.reason)
    }
    pub async fn inspect_installation(
        _runtime: &dyn AgentRuntime,
    ) -> std::result::Result<PathBuf, InspectionError> {
        inspect_host_claude_code_cli(None)
            .await
            .map(|cli| cli.path)
            .map_err(|reason| InspectionError {
                reason,
                installed_version: None,
            })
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
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(command::definition())
    }
    fn execution(&self, _: &Config, _: &ServiceAccess) -> Option<Arc<dyn ExecutionContribution>> {
        Some(Arc::new(Self::default()))
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        use command::Activation;
        let activation = Arc::new(Mutex::new(Activation::Unavailable(
            "Checking Claude Code.".into(),
        )));
        command::register(init, activation.clone())?;
        let rt = init.api.runtime.clone();
        let config = init.api.config.clone();
        let cli = match self
            .discovery
            .inspect(
                config
                    .get("pathToClaudeCodeExecutable")
                    .and_then(Value::as_str)
                    .map(Path::new),
            )
            .await
        {
            Ok(cli) => cli,
            Err(reason) => {
                *activation.lock().unwrap() = Activation::Unavailable(reason.clone());
                let missing = reason.starts_with("Claude Code was not found");
                let fields = [("reason".into(), Value::String(reason))]
                    .into_iter()
                    .collect();
                let msg = Some("Claude Code provider not registered: CLI unavailable");
                let logger = rt.logger();
                if missing {
                    logger.debug(fields, msg);
                } else {
                    logger.warn(fields, msg);
                }
                return Ok(());
            }
        };
        let detected_cli = cli.clone();
        let detected = |models_listed, registered, diagnostic| Activation::Detected {
            cli: detected_cli.clone(),
            models_listed,
            registered,
            diagnostic,
        };
        *activation.lock().unwrap() = detected(false, false, None);
        let offered = match pipe::probe(&cli, &config, rt.storage(StorageScope::Agent).root()).await
        {
            Ok(rows) => rows,
            Err(error) => {
                let diagnostic = error
                    .starts_with("Claude Code ")
                    .then(|| error.clone())
                    .filter(|e| e.contains("did not accept Felan's options:"));
                *activation.lock().unwrap() = detected(false, false, diagnostic);
                rt.logger().warn(
                    [("error".into(), Value::String(error))]
                        .into_iter()
                        .collect(),
                    Some(
                        "Claude Code provider not registered: Claude Code did not list its models",
                    ),
                );
                return Ok(());
            }
        };
        *activation.lock().unwrap() = detected(true, false, None);
        let cwd = if rt.kind() != RuntimeKind::Host {
            let s = rt.storage(StorageScope::Agent);
            let p = Path::new("claude-code/workspace");
            if let Err(e) = s.mkdir(p, true).await {
                rt.logger().error(
                    [("error".into(), Value::String(e.to_string()))]
                        .into_iter()
                        .collect(),
                    Some("Claude Code provider not registered: could not activate the bridge"),
                );
                return Ok(());
            }
            Some(s.root().join(p))
        } else {
            None
        };
        let models = models::selected(&config, Some(&offered));
        let provider = Arc::new(provider::Provider::new(rt, cli, config, cwd));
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
        *activation.lock().unwrap() = detected(true, true, None);
        Ok(())
    }
}
