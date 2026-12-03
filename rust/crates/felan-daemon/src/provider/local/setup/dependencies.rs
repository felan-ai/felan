use super::{Job, Manager, access_settings, clean, fail, text};
use crate::{Error, Result};
use async_trait::async_trait;
use felan_models::CancellationToken;
use felan_runtime::{AgentRuntime, ExecOptions, ShellFlavor, ShellOptions};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::Mutex;

#[async_trait]
pub trait SetupDependencies: Send + Sync {
    async fn check(&self, id: &str, runtime: &dyn AgentRuntime) -> Result<Option<Value>>;
    async fn install(
        &self,
        id: &str,
        runtime: &dyn AgentRuntime,
        signal: CancellationToken,
    ) -> Result<()>;
}

pub(super) struct Definition {
    id: &'static str,
    extension: &'static str,
    revision: u32,
    label: &'static str,
    description: &'static str,
    pub installable: bool,
    required_version: Option<&'static str>,
}

pub(super) const DEFINITIONS: &[Definition] = &[
    Definition {
        id: "background-bash",
        extension: "backgroundBash",
        revision: 1,
        label: "Background processes",
        installable: false,
        required_version: None,
        description: "Detached processes require standard POSIX shell and process utilities. No OS utilities will be installed.",
    },
    Definition {
        id: "agent-browser",
        extension: "browser",
        revision: 2,
        label: "agent-browser",
        installable: true,
        required_version: None,
        description: "Download and verify reviewed agent-browser 0.37.1 in Felan agent storage.",
    },
    Definition {
        id: "claude-code",
        extension: "claudeCode",
        revision: 1,
        label: "Claude Code",
        installable: true,
        required_version: Some("0.3.322"),
        description: "Download the pinned Claude Agent SDK 0.3.322 (~330 MB) and its MCP peers into Felan agent storage under Anthropic's terms. Requires a Claude Code login.",
    },
    Definition {
        id: "codebase-memory",
        extension: "codebaseMemory",
        revision: 2,
        label: "Codebase Memory",
        installable: true,
        required_version: None,
        description: "Verify the pinned official installer and install Codebase Memory 0.11.0 in agent storage.",
    },
    Definition {
        id: "markitdown",
        extension: "markitdown",
        revision: 1,
        label: "MarkItDown",
        installable: true,
        required_version: None,
        description: "Create a private Python environment and install the pinned MarkItDown 0.1.7 document extras.",
    },
    Definition {
        id: "rtk",
        extension: "rtkOptimizer",
        revision: 1,
        label: "RTK",
        installable: true,
        required_version: None,
        description: "Verify the pinned official installer and install RTK 0.45.0 in agent storage.",
    },
];
pub(super) fn find(id: &str) -> Option<&'static Definition> {
    DEFINITIONS.iter().find(|dep| dep.id == id)
}
pub(super) fn cancelled() -> Value {
    json!({"status":"cancelled","message":"Dependency installation was cancelled."})
}
pub(super) fn unavailable() -> Value {
    json!({"status":"unavailable","message":"Dependency installation is unavailable."})
}

const UPDATED: &str = "New sessions or an explicit reload pick up changes.";

impl Manager {
    async fn inspect(&self, dep: &Definition) -> Result<Value> {
        if let Some(dependencies) = &self.dependencies
            && let Some(status) = dependencies.check(dep.id, &*self.input.runtime).await?
        {
            return Ok(status);
        }
        let runtime = &*self.input.runtime;
        let storage = self.input.agent_dir.join("storage/agent");
        let status = match dep.id {
            "background-bash" if runtime.processes().is_none() => json!({"available":false,"reason":"Runtime does not support in-process shell processes"}),
            "background-bash" => {
                let result = runtime.shell("missing=\nfor name in sh nohup ps tr kill date cat mv sleep tail; do\n  command -v \"$name\" >/dev/null 2>&1 || missing=\"$missing $name\"\ndone\nif [ -n \"$missing\" ]; then\n  printf 'missing required commands:%s\\n' \"$missing\" >&2\n  exit 1\nfi", &ShellOptions {
                    shell_flavor: ShellFlavor::Posix,
                    exec: ExecOptions { timeout: Some(5000), ..Default::default() }, ..Default::default()
                }).await.map_err(|e| fail(e.to_string()))?;
                if result.code == 0 && !result.killed { json!({"available":true}) } else {
                    let reason = if result.killed { "POSIX runtime probe timed out or was terminated" } else { result.stderr.trim() };
                    json!({"available":false,"reason":reason})
                }
            }
            "agent-browser" => probe(runtime, "agent-browser", "0.37.1").await.unwrap_or_else(|| json!({"available":false,"reason":"agent-browser is unavailable (managed: no verified managed installation was found; path: spawn agent-browser ENOENT). Use Felan dependency onboarding or install agent-browser on PATH."})),
            "claude-code" => {
                let file = storage.join("claude-code/agent-sdk-0.3.322/felan-claude-agent-sdk.mjs");
                json!({"available":false,"reason":format!("Claude Agent SDK is not installed or is incomplete; run /claude-code install. ENOENT: no such file or directory, open '{}'", file.display())})
            }
            "codebase-memory" => probe(runtime, "codebase-memory-mcp", "0.11.0").await.unwrap_or_else(|| json!({"available":false,"reason":"Compatible codebase-memory-mcp 0.11.0 is not installed."})),
            "markitdown" => probe(runtime, "markitdown", "0.1.7").await.unwrap_or_else(|| json!({"available":false,"reason":"Reviewed MarkItDown 0.1.7 is unavailable. Run /markitdown install or install that exact version on PATH."})),
            _ => {
                let managed = storage.join("rtk-optimizer/bin/rtk");
                match probe(runtime, &managed.to_string_lossy(), "0.45.0").await {
                    Some(status) => status,
                    None => probe(runtime, "rtk", "0.45.0").await.unwrap_or_else(|| json!({"available":false,"reason":format!("managed: spawn {} ENOENT; path: spawn rtk ENOENT", managed.display())})),
                }
            }
        };
        Ok(status)
    }
    pub(super) async fn dependency(&self, dep: &Definition, settings: &Value) -> Value {
        let status = self.inspect(dep).await.unwrap_or_else(|_| json!({"available":false,"reason":"Dependency detection failed; inspect the local installation before retrying."}));
        let available = status["available"] == true;
        let enabled = settings["builtinExtensions"][dep.extension] != false;
        let onboarding = &settings["felanTui"]["onboarding"];
        let decided = onboarding["schemaVersion"] == 1
            && onboarding["extensions"][dep.extension] == dep.revision;
        let needs_setup = !decided
            || (enabled
                && !available
                && dep.required_version.is_some_and(|version| {
                    onboarding["runtimeVersions"][dep.extension] != version
                }));
        let mut view = json!({"id":dep.id,"label":dep.label,"description":dep.description,"enabled":enabled,"available":available,"installable":dep.installable,"needsSetup":needs_setup});
        for (key, limit) in [("version", 128), ("reason", 4096)] {
            if let Some(value) = status[key].as_str() {
                view[key] = clean(value, limit).into();
            }
        }
        view
    }
    pub(super) async fn install(&self, job: &Job, choices: &Value) -> Result<String> {
        let choices = choices
            .as_array()
            .ok_or_else(|| fail("Invalid dependency choices."))?;
        let lines = Mutex::new(IndexMap::<&str, String>::new());
        let results = futures::future::join_all(choices.iter().map(|choice| async {
            job.check()?;
            let dep = find(text(choice, "id")?).ok_or_else(|| fail("Unknown dependency."))?;
            let action = text(choice, "action")?;
            let report = |status: &str| {
                let mut lines = lines.lock().unwrap();
                lines.insert(dep.label, format!("{}: {}", dep.label, clean(status, 8192)));
                job.info(render(&lines));
            };
            if action == "install" {
                report("Installing…");
                let result = match &self.dependencies {
                    Some(dependencies) => {
                        dependencies
                            .install(dep.id, &*self.input.runtime, job.signal.clone())
                            .await
                    }
                    None => Err(fail("Dependency installation is unavailable.")),
                };
                if let Err(error) = result {
                    report(&format!("failed: {}", error.message));
                    return Err(error);
                }
                if self.inspect(dep).await?["available"] != true {
                    report("failed: the installed dependency is unavailable.");
                    return Err(fail("Installed dependency is unavailable."));
                }
            }
            access_settings(
                &self.input,
                Some(|settings: &mut Value| {
                    job.check()?;
                    for key in ["felanTui", "builtinExtensions"] {
                        if settings.get(key).is_some_and(|value| !value.is_object()) {
                            return Err(fail(format!("{key} must be an object")));
                        }
                    }
                    let enabled = match action {
                        "skip" => settings["builtinExtensions"][dep.extension] != false,
                        "disable" => false,
                        _ => true,
                    };
                    let onboarding = &mut settings["felanTui"]["onboarding"];
                    if onboarding["schemaVersion"] != 1 || !onboarding["extensions"].is_object() {
                        *onboarding = json!({"schemaVersion":1,"extensions":{}});
                    }
                    onboarding["extensions"][dep.extension] = dep.revision.into();
                    if let Some(version) = dep.required_version {
                        if !onboarding["runtimeVersions"].is_object() {
                            onboarding["runtimeVersions"] = json!({});
                        }
                        onboarding["runtimeVersions"][dep.extension] = version.into();
                    }
                    super::remove(&mut settings["felanTui"], "dependencyOnboarding");
                    settings["builtinExtensions"][dep.extension] = enabled.into();
                    Ok(())
                }),
            )
            .await?;
            match action {
                "install" => report("installed"),
                "enable" => report("enabled"),
                "disable" => report("disabled"),
                _ => (),
            }
            Ok(())
        }))
        .await;
        job.check()?;
        let lines = lines.into_inner().unwrap();
        if results.iter().any(Result::is_err) {
            return Err(Error::new(
                "dependency_failed",
                format!(
                    "{}\nFailed items remain pending. Retry them with /dependencies.",
                    render(&lines)
                ),
            ));
        }
        Ok(if lines.is_empty() {
            format!("Dependencies updated. {UPDATED}")
        } else {
            format!("{}\n{UPDATED}", render(&lines))
        })
    }
}

fn render(lines: &IndexMap<&str, String>) -> String {
    if lines.is_empty() {
        "Saving extension choices…".into()
    } else {
        lines
            .values()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}
async fn probe(runtime: &dyn AgentRuntime, path: &str, version: &str) -> Option<Value> {
    let result = runtime
        .exec(
            path,
            &["--version".into()],
            &ExecOptions {
                timeout: Some(5000),
                max_output_bytes: Some(4096),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    (result.code == 0
        && !result.killed
        && result.truncated != Some(true)
        && result
            .stdout
            .split_whitespace()
            .any(|token| token.trim_start_matches('v') == version))
    .then(|| json!({"available":true,"version":version}))
}
