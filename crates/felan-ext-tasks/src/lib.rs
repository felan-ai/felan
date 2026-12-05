//! Root-session task graph, tools and portable task view.
pub mod data;
pub mod detail;
pub mod graph;
pub mod presentation;
pub mod store;
pub mod ui;
pub mod view;
use async_trait::async_trait;
use felan_agent::{AgentToolResult, CancellationToken};
use felan_extension::{
    hooks::{BeforeAgentStart, SessionShutdown, SessionStart, SessionTree},
    *,
};
use felan_models::Tool;
pub use graph::{TaskState, create_task, parse_task_state, update_task};
use serde_json::{Value, json};
use std::sync::{
    Arc, LazyLock, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
pub use store::TaskStore;
use tokio::sync::RwLock;
static DEFINITIONS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("definitions.json")).expect("generated task registration")
});
pub fn declarations() -> Vec<Tool> {
    DEFINITIONS["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| Tool {
            name: graph::s(t, "name").into(),
            description: graph::s(t, "description").into(),
            parameters: t["parameters"].clone(),
            constrained_sampling: None,
        })
        .collect()
}
pub async fn execute(
    name: &str,
    args: Value,
    store: &TaskStore,
    actor: &str,
) -> Result<AgentToolResult> {
    let mut input = args;
    for (a, b) in [
        ("task_id", "taskId"),
        ("blocked_by", "blockedBy"),
        ("acceptance_criteria", "acceptanceCriteria"),
        ("add_blocked_by", "addBlockedBy"),
        ("remove_blocked_by", "removeBlockedBy"),
        ("blocked_reason", "blockedReason"),
    ] {
        if let Some(v) = input.as_object_mut().and_then(|o| o.shift_remove(a)) {
            input[b] = v
        }
    }
    let (text, details) = match name {
        "TaskList" => {
            let view = input["view"].as_str().unwrap_or("current");
            let limit = input["limit"].as_f64().unwrap_or(50.) as usize;
            let state = store.snapshot().await?;
            let tasks = state.list(view);
            (
                presentation::list(&state, &tasks, view, limit),
                json!({"revision":state.revision,"tasks":&tasks[..tasks.len().min(limit)],"total":tasks.len(),"view":view}),
            )
        }
        "TaskCreate" | "TaskUpdate" | "TaskGet" => {
            let (state, t) = match name {
                "TaskCreate" => store.create(&input).await?,
                "TaskUpdate" => store.update(&input, actor).await?,
                _ => store.get(graph::s(&input, "taskId")).await?,
            };
            let text = match name {
                "TaskCreate" => presentation::mutation("Created", &state, &t),
                "TaskUpdate" => presentation::mutation("Updated", &state, &t),
                _ => presentation::details(&state, &t),
            };
            (text, json!({"revision":state.revision,"task":t}))
        }
        _ => return Err(format!("Unknown task tool: {name}")),
    };
    Ok(
        json!({"content":[{"type":"text","text":text}],"details":details})
            .as_object()
            .unwrap()
            .clone(),
    )
}
#[derive(Default)]
pub struct TasksExtension;
struct Status {
    ctx: Mutex<Option<ExtensionContext>>,
}
impl Status {
    fn set(&self, state: &TaskState) -> Result<()> {
        let ctx = self.ctx.lock().unwrap().clone();
        if let Some(ctx) = ctx {
            let c = state.counts();
            let text = (!state.tasks.is_empty()).then(|| {
                format!(
                    "Tasks {} · {} · {}",
                    state
                        .tasks
                        .iter()
                        .filter(|t| matches!(graph::s(t, "status"), "pending" | "blocked"))
                        .count(),
                    c["active"],
                    c["completed"]
                )
            });
            ctx.set_status("tasks", text.as_deref())?
        }
        Ok(())
    }
}
const DESCRIPTION: &str = "View session tasks and their dependency graph";
#[async_trait]
impl Extension for TasksExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-tasks"
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        init.register_capability(
            "tasks",
            graph::s(&DEFINITIONS["capability"], "instructions"),
        )?;
        let reg = &init.api.registration;
        let store = Arc::new(TaskStore::new(init.api.runtime.clone()));
        for (decl, source) in declarations()
            .into_iter()
            .zip(DEFINITIONS["tools"].as_array().unwrap())
        {
            let store = store.clone();
            let name = decl.name.clone();
            reg.register_tool(
                Arc::new(ExtensionTool {
                    declaration: decl,
                    label: graph::s(source, "label").into(),
                    mode: None,
                    replay: None,
                    output_schema: None,
                    prepare: None,
                    host: init.api.actions.clone(),
                    execute: Arc::new(move |_, args, _, _, ctx| {
                        let store = store.clone();
                        let name = name.clone();
                        Box::pin(async move { execute(&name, args, &store, &ctx.session_id).await })
                    }),
                }),
                ToolMetadata {
                    prompt_snippet: Some(graph::s(source, "promptSnippet").into()),
                    ..Default::default()
                },
            )?
        }
        let lifetime = CancellationToken::new();
        let views = Arc::new(RwLock::new(()));
        let open: ShortcutHandler = {
            let ui = init.api.ui.clone();
            let store = store.clone();
            let lifetime = lifetime.clone();
            let views = views.clone();
            let seq = AtomicU64::new(0);
            Arc::new(move |ctx| {
                let store = store.clone();
                let ui = ui.clone();
                let views = views.clone();
                let token = lifetime.clone();
                let n = seq.fetch_add(1, Ordering::Relaxed) + 1;
                Box::pin(async move {
                    let _guard = views.read().await;
                    if token.is_cancelled() {
                        return Err("This operation was aborted".into());
                    }
                    let result = ui::show(
                        ui.as_ref(),
                        &store,
                        format!("tasks-{n}"),
                        &ctx.session_id,
                        &token,
                        true,
                    )
                    .await;
                    if token.is_cancelled() { Ok(()) } else { result }
                })
            })
        };
        let handler = open.clone();
        reg.register_command(
            "tasks",
            Command {
                description: Some(DESCRIPTION.into()),
                handler: Arc::new(move |_, ctx| handler(ctx)),
            },
        )?;
        let sub = Arc::new(Mutex::new(None::<store::Subscription>));
        let status = Arc::new(Status {
            ctx: Mutex::new(None),
        });
        let registered = Arc::new(AtomicBool::new(false));
        reg.on::<SessionStart>({
            let sub = sub.clone();
            let store = store.clone();
            let status = status.clone();
            let reg = reg.clone();
            move |_, ctx| {
                let sub = sub.clone();
                let store = store.clone();
                let status = status.clone();
                let reg = reg.clone();
                let registered = registered.clone();
                let open = open.clone();
                Box::pin(async move {
                    if let Some(old) = sub.lock().unwrap().take() {
                        old.unsubscribe()
                    }
                    *status.ctx.lock().unwrap() = ctx.has_ui.then(|| ctx.clone());
                    let notify = status.clone();
                    *sub.lock().unwrap() = Some(store.subscribe(Arc::new(move |state| {
                        let _ = notify.set(state);
                    }))?);
                    let state = store.snapshot().await?;
                    store.publish(&state, true);
                    status.set(&state)?;
                    if !registered.swap(true, Ordering::SeqCst) {
                        reg.register_shortcut(
                            "ctrl+shift+t",
                            Shortcut {
                                description: Some(DESCRIPTION.into()),
                                handler: open,
                            },
                        )?
                    }
                    Ok(None)
                })
            }
        })?;
        reg.on::<SessionTree>({
            let store = store.clone();
            let status = status.clone();
            move |_, ctx| {
                let store = store.clone();
                let status = status.clone();
                Box::pin(async move {
                    *status.ctx.lock().unwrap() = ctx.has_ui.then(|| ctx.clone());
                    let state = store.snapshot().await?;
                    store.publish(&state, true);
                    status.set(&state)?;
                    Ok(None)
                })
            }
        })?;
        reg.on::<BeforeAgentStart>({
            let store = store.clone();
            move |event, _| {
                let store = store.clone();
                Box::pin(async move {
                    let state = store.snapshot().await?;
                    event.edit_options(|o| {
                        if state.has_open_tasks() {
                            o.sections
                                .insert("session_tasks".into(), presentation::context(&state));
                        } else {
                            o.sections.shift_remove("session_tasks");
                        }
                    });
                    Ok(None)
                })
            }
        })?;
        reg.on::<SessionShutdown>(move |_, _| {
            let store = store.clone();
            let status = status.clone();
            let sub = sub.clone();
            let views = views.clone();
            lifetime.cancel();
            Box::pin(async move {
                let _guard = views.write().await;
                if let Some(old) = sub.lock().unwrap().take() {
                    old.unsubscribe()
                }
                if let Some(ctx) = status.ctx.lock().unwrap().take() {
                    ctx.set_status("tasks", None)?
                }
                store.close();
                Ok(None)
            })
        })?;
        Ok(())
    }
}
