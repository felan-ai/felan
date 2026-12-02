//! Progressive loading of nested AGENTS.md and CLAUDE.md files.

mod discovery;
mod state;

use async_trait::async_trait;
use felan_extension::{
    Command, Extension, ExtensionContext, Init, Result,
    hooks::{Context, Input, SessionStart, ToolResult},
    ui::{PresentationChange, UiStatusSeverity},
};
use felan_runtime::AgentRuntime;
use serde_json::Value;
use state::State;
use std::sync::Arc;
use tokio::sync::Mutex;

const ID: &str = "progressive-context";
const GUIDANCE: &str = "Nested project instructions are discovered progressively when files under their directories are read or attached. Apply loaded instructions to their scoped paths, prefer the most specific applicable guidance, and retain them for subsequent work in those paths.";
const DESCRIPTION: &str = "Show progressively loaded nested AGENTS.md / CLAUDE.md files";

#[derive(Default)]
pub struct ContextExtension;

#[async_trait]
impl Extension for ContextExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-context"
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        init.register_capability(ID, GUIDANCE)?;
        let state = Arc::new(Mutex::new(State::default()));
        let runtime = &init.api.runtime;
        let reg = &init.api.registration;

        reg.on::<SessionStart>({
            let state = state.clone();
            move |_, ctx| {
                let state = state.clone();
                Box::pin(async move {
                    let mut state = state.lock().await;
                    *state = State::default();
                    ctx.set_status(ID, None)?;
                    Ok(None)
                })
            }
        })?;
        reg.on::<ToolResult>({
            let state = state.clone();
            let runtime = runtime.clone();
            move |event, ctx| {
                let state = state.clone();
                let runtime = runtime.clone();
                Box::pin(async move {
                    if event.tool.tool_name == "read"
                        && !event.is_error
                        && let Some(path) = event.input.get("path").and_then(Value::as_str)
                    {
                        discover(&state, &*runtime, ctx, path).await?;
                    }
                    Ok(None)
                })
            }
        })?;
        reg.on::<Input>({
            let state = state.clone();
            let runtime = runtime.clone();
            move |event, ctx| {
                let state = state.clone();
                let runtime = runtime.clone();
                Box::pin(async move {
                    for path in discovery::file_block_names(&event.text) {
                        discover(&state, &*runtime, ctx, &path).await?;
                    }
                    Ok(None)
                })
            }
        })?;
        reg.on::<Context>({
            let state = state.clone();
            move |event, _| {
                let state = state.clone();
                Box::pin(async move { Ok(state.lock().await.context(&event.messages, now_ms)) })
            }
        })?;
        let runtime = runtime.clone();
        reg.register_command(
            ID,
            Command {
                description: Some(DESCRIPTION.into()),
                handler: Arc::new(move |_, ctx| {
                    let state = state.clone();
                    let runtime = runtime.clone();
                    Box::pin(async move {
                        let output = state.lock().await.loaded_files();
                        if ctx.has_ui {
                            if let Some(ui) = &ctx.ui {
                                ui.present(PresentationChange::Notify(
                                    UiStatusSeverity::Info,
                                    &output,
                                ))?;
                            }
                        } else {
                            runtime.logger().error(Default::default(), Some(&output));
                        }
                        Ok(())
                    })
                }),
            },
        )?;
        Ok(())
    }
}

async fn discover(
    state: &Mutex<State>,
    runtime: &dyn AgentRuntime,
    ctx: &ExtensionContext,
    observed: &str,
) -> Result<()> {
    let mut state = state.lock().await;
    if let Some(status) = state.discover(runtime, &ctx.cwd, observed).await {
        ctx.set_status(ID, Some(&status))?;
    }
    Ok(())
}

fn now_ms() -> i64 {
    (time::OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000)) as i64
}
