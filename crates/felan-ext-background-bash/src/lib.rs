//! The provider-neutral Bash tool and root-session background process controls.
pub mod data;
mod foreground;
mod launches;
mod manager;
mod output;
mod pty;
mod retention;
mod store;
mod view;
use async_trait::async_trait;
use felan_extension::{config::*, hooks::*, ui::UiStatusSeverity, *};
use felan_models::{InputContent, Tool};
use felan_runtime::{CancellationToken, Error as RtError, Result as RtResult};
use indexmap::IndexSet;
use manager::check;
pub use manager::{BackgroundBashManager, inspect_background_bash_runtime};
pub use output::normalize_background_command;
use output::*;
use serde_json::{Value, json};
use std::{
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use store::*;
pub use store::{valid_id, workspace_key};
use tokio::{
    sync::{Notify, OnceCell},
    task::{JoinHandle, JoinSet},
};
pub const COMPLETION_MESSAGE_TYPE: &str = "felan-background-bash-completion";
static DEFINITIONS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("tools.json")).expect("built-in bash tool declarations")
});
pub fn supports_background_bash_model<T>(model: Option<&T>) -> bool {
    model.is_some()
}
pub struct BackgroundBashExtension;
#[derive(Default)]
struct Watches {
    session: String,
    watched: IndexSet<String>,
    sent: IndexSet<String>,
    stored: IndexSet<String>,
}
struct State {
    api: ExtensionApi,
    manager: Arc<BackgroundBashManager>,
    view: Arc<view::Presentation>,
    timeout: f64,
    enabled: OnceCell<bool>,
    registered: OnceCell<()>,
    watches: Mutex<Watches>,
    wake: Arc<Notify>,
    end: CancellationToken,
    poller: Mutex<Option<JoinHandle<()>>>,
    notice_writes: Mutex<JoinSet<()>>,
}
impl Drop for State {
    fn drop(&mut self) {
        self.end.cancel()
    }
}
impl State {
    fn watch(&self, id: &str) {
        let mut w = self.watches.lock().unwrap();
        let idle = w.watched.is_empty();
        w.watched.insert(id.into());
        if idle {
            self.wake.notify_one()
        }
    }
    fn suppress(&self, id: &str) -> bool {
        self.watches.lock().unwrap().watched.shift_remove(id)
    }
    async fn ack(&self, v: &Value) {
        self.suppress(text(v, "id"));
        let session = self.watches.lock().unwrap().session.clone();
        if v["notice"] == "pending" && v["noticeSession"] == session {
            let _ = self.manager.store.settle(text(v, "id"), &session).await;
        }
    }
    async fn poll(&self) {
        let ids = self.watches.lock().unwrap().watched.clone();
        let mut changed = false;
        for id in ids {
            let rt = &self.manager.store.rt;
            let Ok(v) = felan_runtime::passive(rt.as_ref(), self.manager.info(&id)).await else {
                continue;
            };
            if self.end.is_cancelled() {
                return;
            }
            if !terminal(&v) {
                continue;
            }
            {
                let mut w = self.watches.lock().unwrap();
                if !w.watched.shift_remove(&id) {
                    continue;
                }
                changed = true;
                if v.get("notice").is_some() {
                    if v["notice"] != "pending" || v["noticeSession"] != w.session {
                        continue;
                    }
                    w.sent.insert(id.clone());
                }
            }
            let d = select(
                &v,
                &[
                    "id",
                    "status",
                    "command",
                    "cwd",
                    "logPath",
                    "infoPath",
                    "startedAt",
                    "completedAt",
                    "exitCode",
                    "signal",
                    "error",
                ],
            );
            let msg = format!(
                "Background process reached terminal status: {}.\n\n{}\n\nUse read_background_bash with id \"{id}\" if its output is needed.",
                text(&v, "status"),
                details(&v)
            );
            let _ = self.api.actions.send_message(
                CustomMessage {
                    custom_type: COMPLETION_MESSAGE_TYPE.into(),
                    content: InputContent::Text(msg),
                    display: true,
                    details: Some(json!({"job":d})),
                },
                MessageOptions {
                    trigger_turn: Some(true),
                    deliver_as: Some(Delivery::Steer),
                },
            );
        }
        if changed {
            let _ = self.view.refresh().await;
        }
    }
    fn start_poller(self: &Arc<Self>) {
        let mut p = self.poller.lock().unwrap();
        if p.is_some() {
            return;
        }
        let weak = Arc::downgrade(self);
        *p = Some(tokio::spawn(async move {
            while let Some(s) = weak.upgrade() {
                if s.end.is_cancelled() {
                    break;
                }
                let idle = s.watches.lock().unwrap().watched.is_empty();
                let end = s.end.clone();
                let wake = s.wake.clone();
                drop(s);
                tokio::select! {_ = end.cancelled()=>break,_=wake.notified()=>(),_=tokio::time::sleep(Duration::from_millis(500)),if !idle=>()}
                if let Some(s) = weak.upgrade() {
                    s.poll().await
                }
            }
        }));
    }
    async fn restore(&self, session: &str) -> RtResult<()> {
        let store = &self.manager.store;
        let ids = store.list(&store.notices, false).await?;
        let present = store.list(&store.jobs, true).await?;
        let mut pending = vec![];
        for id in ids {
            let _l = store.lock(&id).await;
            if !present.contains(&id) {
                let _ = store
                    .storage()
                    .remove(&store.notices.join(&id), false)
                    .await;
                continue;
            }
            let Ok(v) = store.read(&id).await else {
                continue;
            };
            if v["notice"] == "pending" {
                pending.push(v)
            } else {
                let _ = store
                    .storage()
                    .remove(&store.notices.join(&id), false)
                    .await;
            }
        }
        pending.sort_by_key(|v| v["startedAt"].as_i64());
        for v in pending {
            let id = text(&v, "id");
            if let Some(fg) = v["foreground"].as_str() {
                if fg == *PROCESS_INSTANCE {
                    continue;
                }
                store.promote(id).await?;
            }
            if v["noticeSession"] == session {
                self.watch(id)
            }
        }
        Ok(())
    }
    fn settle(&self) {
        let (ids, session) = {
            let mut w = self.watches.lock().unwrap();
            if w.stored.is_empty() {
                return;
            }
            (
                std::mem::take(&mut w.stored),
                Arc::<str>::from(w.session.as_str()),
            )
        };
        let mut writes = self.notice_writes.lock().unwrap();
        if self.end.is_cancelled() {
            return;
        }
        while writes.try_join_next().is_some() {}
        for id in ids {
            let manager = self.manager.clone();
            let session = session.clone();
            writes.spawn(async move {
                let _ = manager.store.settle(&id, &session).await;
            });
        }
    }
    async fn show(&self) -> Result<()> {
        if !self.enabled.get().copied().unwrap_or(false) {
            return self
                .api
                .ui
                .notify(
                    UiStatusSeverity::Info,
                    "Background processes are unavailable in this runtime.",
                )
                .await;
        }
        self.view.show().await
    }
    async fn enable(self: &Arc<Self>) -> Result<()> {
        if !*self
            .enabled
            .get_or_init(|| self.manager.runtime_available())
            .await
        {
            return Ok(());
        }
        self.registered
            .get_or_try_init(|| async {
                let timeout = felan_json::to_string(&json!(self.timeout));
                for d in DEFINITIONS.as_array().unwrap() {
                    let name = text(d, "name").to_owned();
                    let mut parameters = d["parameters"].clone();
                    if name == "bash" {
                        let field = &mut parameters["properties"]["timeout"]["description"];
                        *field =
                            Value::String(field.as_str().unwrap().replace("{timeout}", &timeout));
                    }
                    let s = self.clone();
                    let tool = ExtensionTool {
                        declaration: Tool {
                            name: name.clone(),
                            description: text(d, "description").into(),
                            parameters,
                            constrained_sampling: None,
                        },
                        label: text(d, "label").into(),
                        mode: None,
                        replay: None,
                        output_schema: None,
                        prepare: None,
                        host: self.api.actions.clone(),
                        execute: Arc::new(move |_, args, signal, _, ctx| {
                            let s = s.clone();
                            let name = name.clone();
                            Box::pin(async move {
                                let v = s
                                    .execute(&name, &args, signal, &ctx.session_id)
                                    .await
                                    .map_err(|e| e.to_string())?;
                                Ok(v.as_object().unwrap().clone())
                            })
                        }),
                    };
                    self.api.registration.register_tool(
                        Arc::new(tool),
                        ToolMetadata {
                            prompt_snippet: Some(text(d, "promptSnippet").into()),
                            prompt_guidelines: d["promptGuidelines"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|s| {
                                    s.as_str().map(|s| s.replace("{timeout}", &timeout))
                                })
                                .collect(),
                            ..Default::default()
                        },
                    )?
                }
                Ok::<_, String>(())
            })
            .await?;
        let mut names: IndexSet<_> = self.api.actions.get_active_tools()?.into_iter().collect();
        for d in DEFINITIONS.as_array().unwrap() {
            names.insert(text(d, "name").into());
        }
        self.api
            .actions
            .set_active_tools(names.into_iter().collect())?;
        self.start_poller();
        Ok(())
    }
    async fn execute(
        &self,
        name: &str,
        a: &Value,
        signal: &CancellationToken,
        session: &str,
    ) -> RtResult<Value> {
        let m = &self.manager;
        let id = text(a, "id");
        match name {
            "bash" => {
                check(signal)?;
                let timeout = a["timeout"].as_f64().unwrap_or(self.timeout);
                let cmd = a["command"]
                    .as_str()
                    .ok_or_else(|| RtError::message("command must be a string"))?;
                let pty = a["tty"] == true;
                let bg = a["background"] == true;
                let foreground_timeout = timeout.min(self.timeout);
                let fg = !pty && !bg && foreground_timeout > 0.;
                let normalized = (!pty && !fg)
                    .then(|| normalize_background_command(cmd))
                    .flatten();
                let v = if fg {
                    match m
                        .foreground(cmd, foreground_timeout, session, signal)
                        .await?
                    {
                        Foreground::Done(r) => return Ok(r),
                        Foreground::Promoted(v) => v,
                    }
                } else {
                    m.start(normalized.as_deref().unwrap_or(cmd), pty, false, session)
                        .await?
                };
                let id = text(&v, "id");
                if signal.is_cancelled() {
                    let _ = m.stop(id, "SIGTERM").await;
                    if !pty {
                        let _ = m.store.settle(id, session).await;
                    }
                    return Err(RtError::message("Command cancelled"));
                }
                if pty && !bg && timeout > 0. {
                    let end = deadline(timeout);
                    loop {
                        let r = m
                            .interactive(id, end.saturating_sub(now()).max(0) as u64, signal, None)
                            .await;
                        if signal.is_cancelled() {
                            let _ = m.stop(id, "SIGTERM").await;
                            return Err(RtError::message("Command cancelled"));
                        }
                        let (output, running) = r?;
                        if !running {
                            let done = m.info(id).await?;
                            return Ok(result(
                                fg_text(&done, &output),
                                json!({"background":false,"id":id,"status":done["status"],"output":output}),
                            ));
                        }
                        if now() >= end {
                            break;
                        }
                    }
                }
                if !fg && !bg {
                    m.store.promote(id).await?;
                }
                self.watch(id);
                Ok(started(&v, normalized.as_ref().map(|_| cmd), pty))
            }
            "list_background_bash" => {
                let page = m.query(a).await?;
                for v in &page.jobs {
                    if terminal(v) {
                        self.ack(v).await
                    }
                }
                let _ = self.view.refresh().await;
                page.result()
            }
            "read_background_bash" => {
                let lines = a["lines"].as_u64().unwrap_or(80) as usize;
                let output = m.tail(id, lines).await?;
                let v = m.info(id).await?;
                if terminal(&v) {
                    self.ack(&v).await
                }
                let _ = self.view.refresh().await;
                Ok(result(
                    output,
                    json!({"id":id,"status":v["status"],"lines":lines}),
                ))
            }
            "wait_background_bash" => {
                let watched = self.suppress(id);
                let r = m
                    .wait(id, a["timeout"].as_f64().map(deadline), signal, false)
                    .await;
                if watched && r.as_ref().map_or(true, |(_, t)| *t) {
                    self.watch(id)
                }
                let (v, t) = r?;
                if !t {
                    self.ack(&v).await
                }
                let _ = self.view.refresh().await;
                Ok(wait_result(&v, t))
            }
            "stop_background_bash" => {
                let watched = self.suppress(id);
                let r = m.stop(id, a["signal"].as_str().unwrap_or("SIGTERM")).await;
                if watched && r.is_err() {
                    self.watch(id)
                }
                let v = r?;
                if terminal(&v) {
                    self.ack(&v).await
                }
                let _ = self.view.refresh().await;
                Ok(result(
                    format!("Background process stop result.\n\n{}", details(&v)),
                    json!({"job":job(&v)}),
                ))
            }
            "write_background_bash" => {
                let (output, running) = m
                    .interactive(id, 0, &CancellationToken::new(), Some(text(a, "chars")))
                    .await?;
                let v = m.info(id).await?;
                if !running {
                    self.ack(&v).await
                }
                Ok(result(
                    if output.is_empty() {
                        "(no output)".into()
                    } else {
                        output
                    },
                    json!({"id":id,"status":v["status"],"tty":true}),
                ))
            }
            _ => Err(RtError::message("Unknown background process tool")),
        }
    }
}
#[async_trait]
impl Extension for BackgroundBashExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-background-bash"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        let mut field = ConfigField::new(
            FieldType::Number,
            json!(120),
            "Seconds before a foreground Bash command is promoted to the background",
        );
        field.validate = Some(Arc::new(|v| {
            (!v.as_f64().is_some_and(|x| x.is_finite() && x >= 0.))
                .then(|| "must be a finite non-negative number".into())
        }));
        Some(ConfigDefinition {
            id: "backgroundBash".into(),
            title: "Background processes".into(),
            fields: [("foregroundTimeoutSeconds".into(), field)].into(),
        })
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let api = init.api.clone();
        let manager = Arc::new(BackgroundBashManager::new(api.runtime.clone()));
        let state = Arc::new(State {
            timeout: api
                .config
                .get("foregroundTimeoutSeconds")
                .and_then(Value::as_f64)
                .unwrap_or(120.),
            view: view::Presentation::new(manager.clone(), api.ui.clone()),
            api,
            manager,
            enabled: OnceCell::new(),
            registered: OnceCell::new(),
            watches: Default::default(),
            wake: Arc::new(Notify::new()),
            end: CancellationToken::new(),
            poller: Default::default(),
            notice_writes: Default::default(),
        });
        let reg = &init.api.registration;
        let s = state.clone();
        reg.register_command(
            "processes",
            Command {
                description: Some("View processes and logs".into()),
                handler: Arc::new(move |_, _| {
                    let s = s.clone();
                    Box::pin(async move { s.show().await })
                }),
            },
        )?;
        let s = state.clone();
        reg.on::<SessionStart>(move |_, ctx| {
            let s = s.clone();
            Box::pin(async move {
                s.watches.lock().unwrap().session = ctx.session_id.clone();
                let s2 = s.clone();
                s.api.registration.register_shortcut(
                    "ctrl+shift+j",
                    Shortcut {
                        description: Some("View processes and logs".into()),
                        handler: Arc::new(move |_| {
                            let s = s2.clone();
                            Box::pin(async move { s.show().await })
                        }),
                    },
                )?;
                s.enable().await?;
                if s.enabled.get() == Some(&true)
                    && let Err(e) = s.restore(&ctx.session_id).await
                {
                    s.api.runtime.logger().warn(
                        json!({"component":"background-bash","error":e.to_string()})
                            .as_object()
                            .unwrap()
                            .clone(),
                        Some(
                            "Finish notices of earlier background processes could not be restored.",
                        ),
                    );
                }
                Ok(None)
            })
        })?;
        let s = state.clone();
        reg.on::<ModelSelect>(move |_, _| {
            let s = s.clone();
            Box::pin(async move {
                s.enable().await?;
                Ok(None)
            })
        })?;
        let s = state.clone();
        reg.on::<MessageEnd>(move |e, _| {
            let s = s.clone();
            Box::pin(async move {
                let v = &e.message;
                if v["role"] == "custom"
                    && v["customType"] == COMPLETION_MESSAGE_TYPE
                    && let Some(id) = v.pointer("/details/job/id").and_then(Value::as_str)
                {
                    let mut w = s.watches.lock().unwrap();
                    if w.sent.shift_remove(id) {
                        w.stored.insert(id.into());
                    }
                }
                Ok(None)
            })
        })?;
        let s = state.clone();
        reg.on::<MessageStart>(move |_, _| {
            let s = s.clone();
            Box::pin(async move {
                s.settle();
                Ok(None)
            })
        })?;
        let s = state.clone();
        reg.on::<AgentEnd>(move |_, _| {
            let s = s.clone();
            Box::pin(async move {
                s.settle();
                Ok(None)
            })
        })?;
        let s = state;
        reg.on::<SessionShutdown>(move |e, _| {
            let s = s.clone();
            Box::pin(async move {
                s.end.cancel();
                s.view.cancel();
                let p = s.poller.lock().unwrap().take();
                if let Some(p) = p {
                    let _ = p.await;
                }
                s.watches.lock().unwrap().watched.clear();
                let mut writes = std::mem::take(&mut *s.notice_writes.lock().unwrap());
                while writes.join_next().await.is_some() {}
                let closed = s.view.dispose().await;
                if e.reason != ShutdownReason::Reload {
                    s.manager.shutdown().await.map_err(|e| e.to_string())?
                }
                closed?;
                Ok(None)
            })
        })?;
        Ok(())
    }
}
