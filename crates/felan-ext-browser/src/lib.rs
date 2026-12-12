#![recursion_limit = "256"]
//! Version-matched browser skills and CLI tools with session-scoped authorization.
pub mod attachment;
mod boundary;
mod cli;
mod image;
pub mod installer;
mod live_view;
mod policy;
pub mod presentation;
#[cfg(test)]
mod probes;
mod tool;

use async_trait::async_trait;
pub use attachment::{BROWSER_AUTHORIZATION_SERVICE, BrowserAuthorizationService};
use felan_agent::ToolExecutionMode;
use felan_extension::{
    Extension, ExtensionTool, Init, Result, ToolMetadata,
    config::{ConfigDefinition, ConfigField, FieldType},
    hooks::SessionShutdown,
    services::{
        InstallResult, RUNTIME_DEPENDENCIES_SERVICE, Requirements, RuntimeDependenciesService,
    },
};
use felan_models::Tool;
use felan_runtime::{AgentRuntime, CancellationToken};
use installer::Invocation;
pub use live_view::{BROWSER_LIVE_VIEW_SERVICE, BrowserLiveViewService};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};
use tokio::sync::OnceCell;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Declaration {
    declaration: Tool,
    label: String,
    prompt_snippet: String,
    prompt_guidelines: Vec<String>,
}
#[derive(Deserialize)]
struct Capability {
    id: String,
    instructions: String,
}
#[derive(Deserialize)]
struct Definitions {
    capabilities: Vec<Capability>,
    tools: Vec<Declaration>,
}
static DEFINITIONS: LazyLock<Definitions> = LazyLock::new(|| {
    serde_json::from_value(
        felan_json::parse(include_str!("definition.json")).expect("static browser JSON"),
    )
    .expect("static browser definitions")
});

struct InvocationCache {
    runtime: Arc<dyn AgentRuntime>,
    host: Option<Arc<dyn BrowserAuthorizationService>>,
    invocation: OnceCell<Invocation>,
    dependencies: Option<Arc<dyn RuntimeDependenciesService>>,
}
impl InvocationCache {
    async fn guard(&self) -> Result<()> {
        if let Some(host) = &self.host {
            host.check_execution().await?;
        }
        Ok(())
    }
    async fn get(
        &self,
        signal: &CancellationToken,
        on_install: impl AsyncFnOnce() -> Result<()>,
    ) -> std::result::Result<Invocation, InvocationError> {
        self.guard().await?;
        let check = || {
            if signal.is_cancelled() {
                Err("This operation was aborted".to_owned())
            } else {
                Ok(())
            }
        };
        check()?;
        self.invocation
            .get_or_try_init(|| async {
                let mut detected = installer::inspect(&self.runtime, Some(signal.clone())).await;
                if detected.is_err() && let Some(dependencies) = &self.dependencies {
                    check()?;
                    on_install().await?;
                    let outcome = dependencies.install("agent-browser", Some(signal)).await;
                    check()?;
                    match outcome? {
                        InstallResult::Installed => {
                            installer::invalidate_agent_browser_runtime_cache(&self.runtime);
                            detected = installer::inspect(&self.runtime, Some(signal.clone())).await;
                        }
                        InstallResult::Unavailable(message) | InstallResult::Cancelled(message) => {
                            let message = attachment::strip_controls(&message);
                            let message = boundary::prefix(message.trim_matches(js_whitespace), 320);
                            return Err(InvocationError::Setup(format!(
                                "agent-browser was not installed: {message} Browser control is unavailable until it is. Retry with /dependencies."
                            )));
                        }
                    }
                }
                Ok(detected?)
            })
            .await
            .cloned()
    }
}

enum InvocationError {
    Tool(String),
    Setup(String),
}
impl From<String> for InvocationError {
    fn from(message: String) -> Self {
        Self::Tool(message)
    }
}
impl From<InvocationError> for String {
    fn from(error: InvocationError) -> Self {
        match error {
            InvocationError::Tool(message) | InvocationError::Setup(message) => message,
        }
    }
}
#[derive(Default)]
pub struct BrowserExtension;
#[async_trait]
impl Extension for BrowserExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-browser"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        let mut policy = ConfigField::new(
            FieldType::String,
            json!("ask"),
            "Whether Felan asks before reusing an existing Chrome session",
        );
        policy.label = Some("Existing-browser authorization".into());
        policy.values = Some(vec!["ask".into(), "always-allow".into()]);
        Some(ConfigDefinition {
            id: "browser".into(),
            title: "Browser".into(),
            fields: [("authorizationPolicy".into(), policy)].into(),
        })
    }
    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![
                BROWSER_AUTHORIZATION_SERVICE.key(),
                BROWSER_LIVE_VIEW_SERVICE.key(),
                RUNTIME_DEPENDENCIES_SERVICE.key(),
            ],
            ..Default::default()
        }
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let runtime = init.api.runtime.clone();
        let host = init.api.services.get(&BROWSER_AUTHORIZATION_SERVICE)?;
        let live = init.api.services.get(&BROWSER_LIVE_VIEW_SERVICE)?;
        let policy = init
            .api
            .config
            .get("authorizationPolicy")
            .and_then(Value::as_str)
            .unwrap_or("ask");
        if host.is_some() && !matches!(policy, "ask" | "always-allow") {
            return Err("Invalid browser authorization policy.".into());
        }
        let cache = Arc::new(InvocationCache {
            runtime: runtime.clone(),
            host: host.clone(),
            invocation: OnceCell::new(),
            dependencies: init.api.services.get(&RUNTIME_DEPENDENCIES_SERVICE)?,
        });
        let state = Arc::new(tool::State::new(cache, policy, live));
        for cap in &DEFINITIONS.capabilities {
            init.register_capability(&cap.id, &cap.instructions)?;
        }
        for d in &DEFINITIONS.tools {
            let authorization = d.declaration.name == "browser_authorize";
            if authorization && host.is_none() {
                continue;
            }
            let state = state.clone();
            init.api.registration.register_tool(
                Arc::new(ExtensionTool {
                    declaration: d.declaration.clone(),
                    label: d.label.clone(),
                    mode: Some(ToolExecutionMode::Sequential),
                    replay: None,
                    output_schema: None,
                    host: init.api.actions.clone(),
                    prepare: if authorization {
                        Some(Arc::new(|mut v| {
                            if let Some(reason) = v.get("reason").and_then(Value::as_str) {
                                v["reason"] = json!(boundary::prefix(
                                    reason.trim_matches(js_whitespace),
                                    500
                                ));
                            }
                            Ok(v)
                        }))
                    } else {
                        None
                    },
                    execute: Arc::new(move |_, args, signal, update, ctx| {
                        let state = state.clone();
                        Box::pin(async move {
                            if authorization {
                                state.authorize(args, &ctx, signal, update).await
                            } else {
                                state.browser(args, &ctx, signal, update).await
                            }
                        })
                    }),
                }),
                ToolMetadata {
                    prompt_snippet: Some(d.prompt_snippet.clone()),
                    prompt_guidelines: d.prompt_guidelines.clone(),
                    ..Default::default()
                },
            )?;
        }
        init.api.registration.on::<SessionShutdown>(move |_, _| {
            let state = state.clone();
            Box::pin(async move {
                state.shutdown().await?;
                Ok(None)
            })
        })?;
        Ok(())
    }
}
fn js_whitespace(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}
