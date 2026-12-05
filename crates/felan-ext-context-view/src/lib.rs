mod history;
mod report;
mod ui;

use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_extension::{
    Command, Extension, ExtensionContext, HostActions, Init, Result,
    hooks::{BeforeAgentStart, ContextWithSystem, SessionShutdown},
    session::CommandSource,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::RwLock;

pub struct ContextViewExtension;

#[derive(Default)]
struct Latest {
    prompt: Option<Arc<Prompt>>,
    project: Option<Arc<str>>,
}

struct Prompt {
    text: String,
    files: usize,
    skills: Vec<Value>,
}

fn report(
    ctx: &ExtensionContext,
    actions: &dyn HostActions,
    latest: &Mutex<Latest>,
) -> Result<Value> {
    let session = ctx.session()?;
    let usage = session.context_usage()?;
    let projection = ctx.read_transcript(|t| t.build_session_projection())?;
    let history = history::History::project(
        &projection.messages,
        projection
            .entries
            .iter()
            .map(|p| (&p.source_entry, p.messages.as_slice())),
    );
    let current = ctx
        .get_system_prompt
        .as_ref()
        .map(|f| f())
        .transpose()?
        .unwrap_or_default();
    let active = actions
        .get_active_tools()?
        .into_iter()
        .collect::<HashSet<_>>();
    let mut tools = vec![];
    for t in session.all_tools()? {
        let d = t.tool.declaration();
        if active.contains(&d.name) {
            let path = if t.source.starts_with('@') {
                format!("<inline:{}>", t.source)
            } else {
                t.source
            };
            let source = if path.starts_with("builtin:") {
                "builtin"
            } else if let Some(s) = path.strip_prefix('<').and_then(|v| v.strip_suffix('>')) {
                s.split(':').next().unwrap_or("local")
            } else {
                "local"
            };
            tools.push(json!({"name":d.name,"description":d.description,"parameters":d.parameters,"sourceInfo":{"path":path,"source":source}}));
        }
    }
    let commands = session
        .commands()?
        .into_iter()
        .filter(|c| matches!(c.source, CommandSource::Skill))
        .map(|c| json!({"source":"skill","name":c.name,"description":c.description}))
        .collect::<Vec<_>>();
    let (cached, project) = {
        let cache = latest.lock().unwrap();
        (cache.prompt.clone(), cache.project.clone())
    };
    let fallback;
    let (prompt, files, skills) = if let Some(cache) = cached.as_deref() {
        (
            if current.is_empty() {
                &cache.text
            } else {
                &current
            },
            cache.files,
            cache.skills.as_slice(),
        )
    } else {
        fallback = session.system_prompt_options()?;
        (
            &current,
            fallback.context_files.len(),
            fallback.skills.as_slice(),
        )
    };
    let model = ctx.model.as_ref().map(|m| {
        (
            if m.name.is_empty() {
                m.id.as_str()
            } else {
                m.name.as_str()
            },
            m.context_window,
        )
    });
    Ok(report::collect(
        report::Inputs {
            prompt,
            files: Some(files),
            skills: Some(skills),
            commands: &commands,
            project_instructions: project.as_deref(),
            tools: &tools,
            model,
            window: usage.map(|u| u.context_window),
        },
        history,
    ))
}

#[async_trait]
impl Extension for ContextViewExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-context-view"
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let reg = &init.api.registration;
        let lifetime = CancellationToken::new();
        let active = Arc::new(RwLock::new(()));
        let stop = lifetime.clone();
        let pending = active.clone();
        reg.on::<SessionShutdown>(move |_, _| {
            let pending = pending.clone();
            stop.cancel();
            Box::pin(async move {
                let _drained = pending.write().await;
                Ok(None)
            })
        })?;
        let latest = Arc::new(Mutex::new(Latest::default()));
        let state = latest.clone();
        reg.on::<BeforeAgentStart>(move |event, _| {
            let state = state.clone();
            Box::pin(async move {
                let prompt = event.system_prompt()?;
                let (n, skills) = event.edit_options(|o| (o.context_files.len(), o.skills.clone()));
                state.lock().unwrap().prompt = Some(Arc::new(Prompt {
                    text: prompt,
                    files: n,
                    skills,
                }));
                Ok(None)
            })
        })?;
        let state = latest.clone();
        reg.on::<ContextWithSystem>(move |event, _| {
            let found = event.messages.iter().find_map(|m| {
                m.edit(|v| {
                    (v["role"] == "custom" && v["customType"] == "felan-project-instructions")
                        .then(|| v["details"]["contextText"].as_str().map(Arc::from))
                })
            });
            state.lock().unwrap().project = found.flatten();
            Box::pin(async { Ok(None) })
        })?;
        let ui = init.api.ui.clone();
        let actions = init.api.actions.clone();
        let sequence = Arc::new(AtomicU64::new(0));
        reg.register_command(
            "context",
            Command {
                description: Some("Show current context window usage".into()),
                handler: Arc::new(move |_, ctx| {
                    let ui = ui.clone();
                    let active = active.clone();
                    let lifetime = lifetime.clone();
                    let actions = actions.clone();
                    let latest = latest.clone();
                    let sequence = sequence.clone();
                    Box::pin(async move {
                        let _pending = active.read().await;
                        if lifetime.is_cancelled() {
                            return Err("This operation was aborted".into());
                        }
                        let report = report(ctx, &*actions, &latest)?;
                        let n = sequence.fetch_add(1, Ordering::Relaxed) + 1;
                        let result = ui::show(&*ui, &report, n, &lifetime).await;
                        if lifetime.is_cancelled() {
                            Ok(())
                        } else {
                            result
                        }
                    })
                }),
            },
        )
    }
}
