use async_trait::async_trait;
use felan_daemon::{
    Error, Result,
    provider::{DependencyTiming, SetupDependencies, SetupDependency},
};
use felan_ext_antigravity::{AntigravityExtension, PROVIDER_ID};
use felan_ext_background_bash::inspect_background_bash_runtime;
use felan_ext_browser::installer::{
    inspect_with_env as inspect_browser, install_managed_agent_browser,
};
use felan_ext_claude_code::{ClaudeCodeExtension, inspect_host_claude_code_cli};
use felan_ext_markitdown::MarkitdownExtension;
use felan_ext_rtk_optimizer::RtkOptimizerExtension;
use felan_extension::Extension;
use felan_runtime::{AgentRuntime, CancellationToken};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

const DEFINITIONS: &[SetupDependency] = &[
    SetupDependency {
        id: "background-bash",
        extension: "backgroundBash",
        label: "Background processes",
        provides_models: false,
        installable: false,
        purpose: "Background processes",
        timing: None,
        description: "Detached processes require standard POSIX shell and process utilities. No OS utilities will be installed.",
    },
    SetupDependency {
        id: "agent-browser",
        extension: "browser",
        label: "agent-browser",
        provides_models: false,
        installable: true,
        purpose: "Browser control",
        timing: Some(DependencyTiming::FirstUse),
        description: "Download and verify reviewed agent-browser 0.45.1 in Felan agent storage.",
    },
    SetupDependency {
        id: "claude-code",
        extension: "claudeCode",
        label: "Claude Code",
        provides_models: true,
        installable: false,
        purpose: "Claude models",
        timing: None,
        description: "Felan uses the Claude Code CLI already installed on this machine and installs nothing.",
    },
    SetupDependency {
        id: "markitdown",
        extension: "markitdown",
        label: "MarkItDown",
        provides_models: false,
        installable: true,
        purpose: "Read PDF and Office files",
        timing: Some(DependencyTiming::FirstUse),
        description: "Create a private Python environment and install the pinned MarkItDown 0.1.7 document extras.",
    },
    SetupDependency {
        id: "rtk",
        extension: "rtkOptimizer",
        label: "RTK",
        provides_models: false,
        installable: true,
        purpose: "Shorter command output",
        timing: Some(DependencyTiming::Start),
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

    async fn check(
        &self,
        id: &str,
        runtime: &Arc<dyn AgentRuntime>,
        settings: &Value,
    ) -> Result<Value> {
        let rt = runtime.as_ref();
        Ok(match id {
            "background-bash" => match inspect_background_bash_runtime(rt).await {
                Ok(()) => json!({"available": true}),
                Err(reason) => json!({"available": false, "reason": reason}),
            },
            "agent-browser" => match inspect_browser(rt, &Default::default(), None).await {
                Ok(invocation) => {
                    json!({"available":true,"version":invocation.version,"source":invocation.source})
                }
                Err(reason) => {
                    json!({"available":false,"reason":reason.replace("Felan dependency onboarding", "/dependencies")})
                }
            },
            "rtk" => {
                let result = RtkOptimizerExtension::inspect_runtime(rt).await;
                with_diagnostics(
                    result.available,
                    result.version,
                    result.error,
                    result.source,
                )
            }
            "claude-code" => {
                let configured = ClaudeCodeExtension::default().config_definition().and_then(|definition| {
                    let value = &settings["extensionConfig"][&definition.id]["pathToClaudeCodeExecutable"];
                    let path = value.as_str()?;
                    definition.validate_value("pathToClaudeCodeExecutable", value, "Claude Code settings").ok()?;
                    Some(Path::new(path))
                });
                match inspect_host_claude_code_cli(configured).await {
                    Ok(cli) => json!({"available":true,"version":cli.version,"source":"path"}),
                    Err(reason) => json!({"available":false,"reason":reason}),
                }
            }
            "markitdown" => match MarkitdownExtension::detect_version_and_source(rt).await {
                Ok((version, source)) => with_diagnostics(true, Some(version), None, Some(source)),
                Err(reason) => with_diagnostics(false, None, Some(reason), None),
            },
            _ => return Err(Error::new("unavailable", "Unknown dependency.")),
        })
    }

    async fn install(
        &self,
        id: &str,
        runtime: &Arc<dyn AgentRuntime>,
        signal: CancellationToken,
        report: &(dyn for<'a> Fn(&'a str) + Send + Sync),
    ) -> Result<Option<String>> {
        let cancelled = || Error::new("unavailable", "This operation was aborted");
        if signal.is_cancelled() {
            return Err(cancelled());
        }
        let rt = runtime.as_ref();
        let result = match id {
            "agent-browser" => install_managed_agent_browser(runtime, &Default::default(), report)
                .await
                .map(|_| None),
            "rtk" => RtkOptimizerExtension::install_managed_rtk(rt, report, Some(&signal))
                .await
                .map_err(|error| error.to_string())
                .map(|result| if result.available { None } else { result.error }),
            "markitdown" => MarkitdownExtension::install_managed(rt, report)
                .await
                .map(|_| None),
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

fn with_diagnostics(
    available: bool,
    version: Option<String>,
    reason: Option<String>,
    source: Option<&str>,
) -> Value {
    let mut status = json!({"available": available});
    if let Some(version) = version {
        status["version"] = version.into();
    }
    if let Some(reason) = reason {
        status["reason"] = reason.into();
    }
    if let Some(source) = source {
        status["source"] = source.into();
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn dependency_sources_match_original_probes() {
        use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};
        fn script(path: &Path, body: &str) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            // macOS scans a new executable on its first run, and on a busy machine that alone took longer than the
            // probe's 5 s limit. The probe under test then runs a stub that has run once.
            let _ = Command::new(path).arg("--version").output();
        }
        let Some(root) = env::var_os("FELAN_TEST_SETUP_SOURCES") else {
            let fixture = tempfile::tempdir_in("/tmp").unwrap();
            let root = fixture.path().canonicalize().unwrap();
            for name in ["home", "tmp", "bin", "storage/agent", "storage/session"] {
                fs::create_dir_all(root.join(name)).unwrap();
            }
            for name in ["claude", "agy"] {
                script(&root.join("bin").join(name), "exit 127");
            }
            let child = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "setup_dependencies::tests::dependency_sources_match_original_probes",
                ])
                .env_clear()
                .env("HOME", root.join("home"))
                .env("TMPDIR", root.join("tmp"))
                .env(
                    "PATH",
                    env::join_paths([root.join("bin"), "/usr/bin".into(), "/bin".into()]).unwrap(),
                )
                .env("FELAN_AGENT_DIR", root.join("storage/agent"))
                .env("FELAN_DEPENDENCY_INSTALLS", "deny")
                .env("FELAN_TEST_SETUP_SOURCES", root)
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&child.stdout);
            assert!(
                child.status.success() && out.contains("1 passed"),
                "{out}\n{}",
                String::from_utf8_lossy(&child.stderr)
            );
            return;
        };
        let root = Path::new(&root);
        let storage = root.join("storage/agent");
        let runtime: Arc<dyn AgentRuntime> = Arc::new(
            HostAgentRuntime::new(
                root,
                HostAgentRuntimeOptions::new(root.join("storage/session"), storage.clone()),
            )
            .unwrap(),
        );
        let cli = root.join("claude");
        let dependencies = HostDependencies(AntigravityExtension::default());
        let settings =
            json!({"extensionConfig":{"claude-code":{"pathToClaudeCodeExecutable":cli}}});
        let cases =
            felan_json::parse(include_str!("../tests/setup-dependency-sources.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let source = case["source"].as_str().unwrap();
            let path = match (id, source) {
                ("claude-code", _) => cli.clone(),
                ("markitdown", "managed") => storage.join("markitdown/venv/bin/python"),
                ("rtk", "managed") => storage.join("rtk-optimizer/bin/rtk"),
                _ => root.join("bin").join(id),
            };
            let body = match id {
                "claude-code" => "printf '%s\\n' '2.1.322 (Claude Code)'",
                "agent-browser" => "printf '%s\\n' 'agent-browser 0.45.1'",
                "rtk" => "printf '%s\\n' 'rtk 0.45.0'",
                "markitdown" => concat!(
                    "if [ \"$1\" = -m ]; then shift 2; fi\n",
                    "case \"$1\" in\n--version) printf '%s\\n' 'markitdown 0.1.7';;\n",
                    "-o) printf '%s\\n' 'Felan MarkItDown PDF probe' > \"$2\";;\n*) exit 1;;\nesac"
                ),
                _ => unreachable!(),
            };
            script(&path, body);
            let status = dependencies.check(id, &runtime, &settings).await.unwrap();
            assert_eq!(status, case["status"], "{id} {source}");
            fs::remove_file(path).unwrap();
        }
        let status = dependencies
            .check("claude-code", &runtime, &settings)
            .await
            .unwrap();
        assert_eq!(
            status,
            json!({"available":false,"reason":"pathToClaudeCodeExecutable does not point to an executable file."})
        );
        assert!(
            !dependencies
                .list()
                .iter()
                .find(|dep| dep.id == "claude-code")
                .unwrap()
                .installable
        );
        assert!(
            dependencies
                .install("claude-code", &runtime, CancellationToken::new(), &|_| {})
                .await
                .is_err()
        );
        assert!(!storage.join("claude-code").exists());
    }
}
