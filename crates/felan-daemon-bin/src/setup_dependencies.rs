use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    provider::{SetupDependencies, SetupDependency},
};
use felan_ext_antigravity::{AntigravityExtension, PROVIDER_ID};
use felan_ext_background_bash::inspect_background_bash_runtime;
use felan_ext_browser::installer::{inspect as inspect_browser, install_managed_agent_browser};
use felan_ext_claude_code::ClaudeCodeExtension;
use felan_ext_codebase_memory::{inspect_codebase_memory_runtime, install_managed_codebase_memory};
use felan_ext_markitdown::MarkitdownExtension;
use felan_ext_rtk_optimizer::RtkOptimizerExtension;
use felan_extension::Extension;
use felan_runtime::{AgentRuntime, CancellationToken};
use serde_json::{Value, json};
use std::sync::Arc;

const DEFINITIONS: &[SetupDependency] = &[
    SetupDependency {
        id: "background-bash",
        extension: "backgroundBash",
        revision: 1,
        label: "Background processes",
        provides_models: false,
        installable: false,
        required_version: None,
        description: "Detached processes require standard POSIX shell and process utilities. No OS utilities will be installed.",
    },
    SetupDependency {
        id: "agent-browser",
        extension: "browser",
        revision: 2,
        label: "agent-browser",
        provides_models: false,
        installable: true,
        required_version: None,
        description: "Download and verify reviewed agent-browser 0.37.1 in Felan agent storage.",
    },
    SetupDependency {
        id: "claude-code",
        extension: "claudeCode",
        revision: 1,
        label: "Claude Code",
        provides_models: true,
        installable: true,
        required_version: Some(ClaudeCodeExtension::SDK_VERSION),
        description: "Download the pinned Claude Agent SDK 0.3.322 (~330 MB) and its MCP peers into Felan agent storage under Anthropic's terms. Requires a Claude Code login.",
    },
    SetupDependency {
        id: "codebase-memory",
        extension: "codebaseMemory",
        revision: 2,
        label: "Codebase Memory",
        provides_models: false,
        installable: true,
        required_version: None,
        description: "Verify the pinned official installer and install Codebase Memory 0.11.0 in agent storage.",
    },
    SetupDependency {
        id: "markitdown",
        extension: "markitdown",
        revision: 1,
        label: "MarkItDown",
        provides_models: false,
        installable: true,
        required_version: None,
        description: "Create a private Python environment and install the pinned MarkItDown 0.1.7 document extras.",
    },
    SetupDependency {
        id: "rtk",
        extension: "rtkOptimizer",
        revision: 1,
        label: "RTK",
        provides_models: false,
        installable: true,
        required_version: None,
        description: "Verify the pinned official installer and install RTK 0.45.0 in agent storage.",
    },
];

pub(crate) struct HostDependencies(pub AntigravityExtension);

#[async_trait]
impl SetupDependencies for HostDependencies {
    fn list(&self) -> &[SetupDependency] {
        DEFINITIONS
    }

    async fn additional_model_provider_ready(
        &self,
        runtime: &dyn AgentRuntime,
        settings: &Value,
    ) -> bool {
        if settings["builtinExtensions"][PROVIDER_ID] == false {
            return false;
        }
        let Some(definition) = self.0.config_definition() else {
            return false;
        };
        let config = settings["extensionConfig"][PROVIDER_ID]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, value)| {
                definition
                    .validate_value(name, value, "Antigravity settings")
                    .ok()
                    .map(|value| (name.clone(), value))
            })
            .collect();
        self.0.is_ready(runtime, &config).await
    }

    async fn check(&self, id: &str, runtime: &Arc<dyn AgentRuntime>) -> Result<Value> {
        let rt = runtime.as_ref();
        Ok(match id {
            "background-bash" => match inspect_background_bash_runtime(rt).await {
                Ok(()) => json!({"available": true}),
                Err(reason) => json!({"available": false, "reason": reason}),
            },
            "agent-browser" => status(
                inspect_browser(runtime, None)
                    .await
                    .map(|invocation| invocation.version),
            ),
            "codebase-memory" => status(
                inspect_codebase_memory_runtime(rt)
                    .await
                    .map(|invocation| invocation.version),
            ),
            "rtk" => {
                let result = RtkOptimizerExtension::inspect_runtime(rt).await;
                with_diagnostics(result.available, result.version, result.error)
            }
            "claude-code" => match ClaudeCodeExtension::inspect_installation(rt).await {
                Ok(_) => json!({"available": true, "version": ClaudeCodeExtension::SDK_VERSION}),
                Err(error) => {
                    let mut status = json!({"available": false, "reason": error.reason});
                    if let Some(version) = error.installed_version {
                        status["version"] = version.into();
                    }
                    status
                }
            },
            "markitdown" => status(MarkitdownExtension::detect_version(rt).await),
            _ => return Err(Error::new("unavailable", "Unknown dependency.")),
        })
    }

    async fn install(
        &self,
        id: &str,
        runtime: &Arc<dyn AgentRuntime>,
        signal: CancellationToken,
        report: &(dyn for<'a> Fn(&'a str) + Send + Sync),
    ) -> Result<()> {
        let cancelled = || Error::new("unavailable", "This operation was aborted");
        if signal.is_cancelled() {
            return Err(cancelled());
        }
        let rt = runtime.as_ref();
        let result = match id {
            "agent-browser" => install_managed_agent_browser(runtime, &Default::default(), report)
                .await
                .map(|_| ()),
            "codebase-memory" => install_managed_codebase_memory(rt, report)
                .await
                .map(|_| ()),
            "rtk" => RtkOptimizerExtension::install_managed_rtk(rt, report, Some(&signal))
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| {
                    if result.available {
                        Ok(())
                    } else {
                        Err(result
                            .error
                            .unwrap_or_else(|| "the installed dependency is unavailable.".into()))
                    }
                }),
            "claude-code" => ClaudeCodeExtension::install_with_signal(rt, &signal, report)
                .await
                .map(|_| ()),
            "markitdown" => MarkitdownExtension::install_managed(rt, report)
                .await
                .map(|_| ()),
            _ => {
                return Err(Error::new(
                    "unavailable",
                    "Dependency installation is unavailable.",
                ));
            }
        };
        if signal.is_cancelled() {
            return Err(cancelled());
        }
        result.map_err(|message| Error::new("unavailable", message))
    }
}

fn status(result: std::result::Result<String, String>) -> Value {
    match result {
        Ok(version) => with_diagnostics(true, Some(version), None),
        Err(reason) => with_diagnostics(false, None, Some(reason)),
    }
}

fn with_diagnostics(available: bool, version: Option<String>, reason: Option<String>) -> Value {
    let mut status = json!({"available": available});
    if let Some(version) = version {
        status["version"] = version.into();
    }
    if let Some(reason) = reason {
        status["reason"] = reason.into();
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};

    #[tokio::test]
    async fn claude_sdk_probe_does_not_activate_or_install_the_sdk() {
        let fixture = tempfile::tempdir_in("/tmp").unwrap();
        let root = fixture.path();
        let storage = root.join("storage/agent");
        let runtime: Arc<dyn AgentRuntime> = Arc::new(
            HostAgentRuntime::new(
                root,
                HostAgentRuntimeOptions::new(root.join("storage/session"), storage.clone()),
            )
            .unwrap(),
        );
        let dependencies = HostDependencies(AntigravityExtension::default());
        let status = dependencies.check("claude-code", &runtime).await.unwrap();
        assert_eq!(status["available"], false);
        assert!(
            status["reason"]
                .as_str()
                .unwrap()
                .contains("/claude-code install")
        );
        assert!(!storage.join("claude-code").exists());

        let signal = CancellationToken::new();
        signal.cancel();
        let err = dependencies
            .install("claude-code", &runtime, signal, &|_| {})
            .await
            .unwrap_err();
        assert_eq!(err.message, "This operation was aborted");
        assert!(!storage.join("claude-code").exists());
    }
}
