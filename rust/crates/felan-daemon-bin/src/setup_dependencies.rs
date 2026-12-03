use async_trait::async_trait;
use felan_daemon::{Error, Result, provider::SetupDependencies};
use felan_ext_claude_code::ClaudeCodeExtension;
use felan_ext_markitdown::MarkitdownExtension;
use felan_runtime::{AgentRuntime, CancellationToken};
use serde_json::{Value, json};

pub(crate) struct HostDependencies;

#[async_trait]
impl SetupDependencies for HostDependencies {
    async fn check(&self, id: &str, runtime: &dyn AgentRuntime) -> Result<Option<Value>> {
        Ok(Some(match id {
            "claude-code" => match ClaudeCodeExtension::inspect_installation(runtime).await {
                Ok(_) => json!({"available": true, "version": ClaudeCodeExtension::SDK_VERSION}),
                Err(error) => {
                    let mut status = json!({"available": false, "reason": error.reason});
                    if let Some(version) = error.installed_version {
                        status["version"] = version.into();
                    }
                    status
                }
            },
            "markitdown" => match MarkitdownExtension::detect_version(runtime).await {
                Ok(version) => json!({"available": true, "version": version}),
                Err(reason) => json!({"available": false, "reason": reason}),
            },
            _ => return Ok(None),
        }))
    }

    async fn install(
        &self,
        id: &str,
        runtime: &dyn AgentRuntime,
        signal: CancellationToken,
    ) -> Result<()> {
        let cancelled = || Error::new("unavailable", "This operation was aborted");
        if signal.is_cancelled() {
            return Err(cancelled());
        }
        let status = |message: &str| runtime.logger().info(Default::default(), Some(message));
        let result = match id {
            "claude-code" => ClaudeCodeExtension::install_with_signal(runtime, &signal, status)
                .await
                .map(|_| ()),
            "markitdown" => MarkitdownExtension::install_managed(runtime, status)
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

#[cfg(test)]
mod tests {
    use super::*;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};

    #[tokio::test]
    async fn claude_sdk_probe_does_not_activate_or_install_the_sdk() {
        let fixture = tempfile::tempdir_in("/tmp").unwrap();
        let root = fixture.path();
        let storage = root.join("storage/agent");
        let runtime = HostAgentRuntime::new(
            root,
            HostAgentRuntimeOptions::new(root.join("storage/session"), storage.clone()),
        )
        .unwrap();
        let status = HostDependencies
            .check("claude-code", &runtime)
            .await
            .unwrap()
            .unwrap();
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
        let err = HostDependencies
            .install("claude-code", &runtime, signal)
            .await
            .unwrap_err();
        assert_eq!(err.message, "This operation was aborted");
        assert!(!storage.join("claude-code").exists());
    }
}
