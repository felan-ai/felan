//! Read-only prompt history for the current session and provider-visible sessions.

mod fuzzy;
pub mod history;
pub mod sessions;
pub mod text;
mod view;

use async_trait::async_trait;
use felan_extension::{
    Command, Extension, ExtensionContext, Init, Result, Shortcut, ShortcutHandler,
    hooks::SessionShutdown,
    services::{Requirements, SESSIONS_HISTORY_SERVICE},
};
pub use history::{
    PROMPT_HISTORY_SCOPES, PromptHistoryHost, PromptHistoryItem, PromptHistoryScope,
    PromptHistorySearch, PromptHistorySearchState, PromptHistorySession,
    PromptHistorySessionReference,
};
use serde::Serialize;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const NAME: &str = "@felan-ai/ext-prompt-history";
const COMMAND: &str = "prompt-history";
const DESCRIPTION: &str = "Search prompt history";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PromptHistoryHint {
    pub id: &'static str,
    pub version: &'static str,
}

pub const PROMPT_HISTORY_HINT: PromptHistoryHint = PromptHistoryHint {
    id: "felan.prompt-history",
    version: "1",
};

pub struct PromptHistoryExtension;

#[async_trait]
impl Extension for PromptHistoryExtension {
    fn name(&self) -> &str {
        NAME
    }

    fn service_requirements(&self) -> Requirements {
        Requirements {
            required: vec![SESSIONS_HISTORY_SERVICE.key()],
            ..Default::default()
        }
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let sessions = init
            .api
            .services
            .get(&SESSIONS_HISTORY_SERVICE)?
            .ok_or_else(|| {
                format!(
                    "Required service {} has no configured provider.",
                    SESSIONS_HISTORY_SERVICE.key()
                )
            })?;
        register(init, false, move |signal| {
            Arc::new(sessions::SessionsPromptHistory::new(
                sessions.clone(),
                signal,
            ))
        })
    }
}

pub fn create_prompt_history_extension(host: Arc<dyn PromptHistoryHost>) -> impl Extension {
    HostedPromptHistory(host)
}

struct HostedPromptHistory(Arc<dyn PromptHistoryHost>);

#[async_trait]
impl Extension for HostedPromptHistory {
    fn name(&self) -> &str {
        NAME
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        register(init, true, {
            let host = self.0.clone();
            move |_| host.clone()
        })
    }
}

fn register(
    init: &mut Init<'_>,
    direct_host: bool,
    host: impl Fn(CancellationToken) -> Arc<dyn PromptHistoryHost> + Send + Sync + 'static,
) -> Result<()> {
    let presentation = Arc::new(view::Presentation::new(init.api.ui.clone()));
    let cwd = init.api.runtime.cwd().to_owned();
    let open: ShortcutHandler = Arc::new({
        let presentation = presentation.clone();
        move |ctx: &ExtensionContext| {
            let presentation = presentation.clone();
            let cwd = cwd.clone();
            let host = host(presentation.signal.clone());
            Box::pin(async move {
                if presentation.signal.is_cancelled() {
                    return Err("This operation was aborted".into());
                }
                let source = history::PromptHistorySource::from_context(ctx, host, cwd)?;
                let result = presentation.show(source).await;
                if direct_host && presentation.signal.is_cancelled() {
                    Ok(())
                } else {
                    result
                }
            })
        }
    });
    let registration = &init.api.registration;
    registration.register_command(
        COMMAND,
        Command {
            description: Some(DESCRIPTION.into()),
            handler: Arc::new({
                let open = open.clone();
                move |_, ctx| open(ctx)
            }),
        },
    )?;
    for key in ["ctrl+r", "super+r"] {
        registration.register_shortcut(
            key,
            Shortcut {
                description: Some(DESCRIPTION.into()),
                handler: open.clone(),
            },
        )?;
    }
    registration.on::<SessionShutdown>(move |_, _| {
        let presentation = presentation.clone();
        Box::pin(async move {
            presentation.dispose().await?;
            Ok(None)
        })
    })?;
    Ok(())
}
