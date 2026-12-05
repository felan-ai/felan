//! Repository indexing and structural queries through codebase-memory-mcp.
mod auto_index_paths;
mod cache;
mod catalog;
mod client;
mod config;
mod grep_augmentation;
mod installer;
mod recovery;
mod runtime_path;
mod services;
mod tools;

pub use client::{
    CODEBASE_MEMORY_VERSION as MANAGED_CODEBASE_MEMORY_VERSION, Invocation, Source,
    detect as inspect_codebase_memory_runtime,
};
pub use installer::install_managed_codebase_memory;

use async_trait::async_trait;
use felan_extension::{
    Command, Extension, ExtensionContext, Init, Result,
    automation::Release,
    config::ConfigDefinition,
    hooks::{SessionShutdown, SessionStart},
    services::{
        InstallResult, RUNTIME_DEPENDENCIES_SERVICE, RUNTIME_LIFETIME_SERVICE, Requirements,
        RuntimeDependenciesService, RuntimeLifecycle, SettleMode,
    },
    ui::{ExtensionUi, PresentationChange, UiStatusSeverity},
};
use felan_runtime::{AgentRuntime, CancellationToken, LoggerLevel, RuntimeKind};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tokio::sync::{Mutex as AsyncMutex, watch};

const ID: &str = "codebase-memory";
const CMD: &str = "Refresh the repository index or explicitly install Codebase Memory";
const HINT: &str =
    "Codebase Memory is unavailable. Run /codebase-memory install to install the reviewed binary.";

pub type Telemetry = Arc<dyn Fn(&str, Value) + Send + Sync>;
pub type Log = Arc<dyn Fn(LoggerLevel, &str, Value) + Send + Sync>;

#[derive(Default)]
pub struct CodebaseMemoryExtension {
    pub telemetry: Option<Telemetry>,
    pub log: Option<Log>,
}
impl CodebaseMemoryExtension {
    fn logger(&self, runtime: &Arc<dyn AgentRuntime>) -> Log {
        self.log.clone().unwrap_or_else(|| {
            let runtime = runtime.clone();
            Arc::new(move |level, message, fields| {
                if let Value::Object(fields) = fields {
                    runtime.logger().emit(level, fields, Some(message));
                }
            })
        })
    }
}
#[async_trait]
impl Extension for CodebaseMemoryExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-codebase-memory"
    }
    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![
                RUNTIME_DEPENDENCIES_SERVICE.key(),
                RUNTIME_LIFETIME_SERVICE.key(),
            ],
            ..Default::default()
        }
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(config::definition())
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let runtime = init.api.runtime.clone();
        let log = self.logger(&runtime);
        let deps = init.api.services.get(&RUNTIME_DEPENDENCIES_SERVICE)?;
        let lifetime = init.api.services.get(&RUNTIME_LIFETIME_SERVICE)?;
        let detection = client::detect(runtime.as_ref()).await;
        let missing = detection.as_ref().err().cloned();
        let mut active = None;
        if let Ok(invocation) = detection {
            let mode = match init.api.config.get("mode").and_then(Value::as_str) {
                Some("direct") => "direct",
                Some("proxy") => "proxy",
                _ => "curated",
            };
            init.register_capability(
                ID,
                catalog::DEFINITIONS[mode]["capabilities"][0]["instructions"]
                    .as_str()
                    .expect("validated Codebase Memory mode"),
            )?;
            let lease = client::acquire(runtime.clone(), invocation).await;
            let telemetry = self.telemetry.clone().unwrap_or_else(|| {
                let kind = runtime.kind();
                Arc::new(move |event, fields| {
                    if kind != RuntimeKind::Host {
                        log(LoggerLevel::Info, &format!("telemetry.{event}"), fields);
                    }
                })
            });
            let services = Arc::new(services::Services::new(
                runtime.clone(),
                lease.client.clone(),
                &init.api.config,
                telemetry,
            ));
            tools::register_tools(&init.api.registration, services.clone(), mode)?;
            grep_augmentation::register(&init.api.registration, services.clone())?;
            active = Some((lease, services));
        } else if runtime.kind() != RuntimeKind::Host {
            let kind = match runtime.kind() {
                RuntimeKind::Host => "host",
                RuntimeKind::Docker => "docker",
                RuntimeKind::Daytona => "daytona",
            };
            log(
                LoggerLevel::Error,
                "Compatible codebase-memory-mcp binary is unavailable; extension disabled nonfatally.",
                json!({"runtimeKind":kind,"reason":missing}),
            );
        }
        let state = Arc::new(State {
            runtime,
            ui: init.api.ui.clone(),
            deps,
            missing: Mutex::new(missing),
            active,
            hint_shown: false.into(),
            generation: 0.into(),
            work: watch::channel(0).0,
            installing: false.into(),
            shutdown: CancellationToken::new(),
            disposal: AsyncMutex::new(false),
            unregister: Default::default(),
        });
        if let Some(lifetime) = lifetime {
            *state.unregister.lock().unwrap() = Some(lifetime.register(state.clone())?);
        }
        let reg = &init.api.registration;
        let s = state.clone();
        reg.register_command(
            ID,
            Command {
                description: Some(CMD.into()),
                handler: Arc::new(move |args, ctx| {
                    let s = s.clone();
                    Box::pin(async move { s.command(args, ctx).await })
                }),
            },
        )?;
        let s = state.clone();
        reg.on::<SessionStart>(move |_, ctx| {
            let result = s.start(ctx);
            Box::pin(async move { result.map(|()| None) })
        })?;
        reg.on::<SessionShutdown>(move |_, ctx| {
            let s = state.clone();
            Box::pin(async move {
                let status = ctx.set_status(ID, None);
                s.dispose().await?;
                status.map(|()| None)
            })
        })?;
        Ok(())
    }
}
struct State {
    runtime: Arc<dyn AgentRuntime>,
    ui: Arc<dyn ExtensionUi>,
    deps: Option<Arc<dyn RuntimeDependenciesService>>,
    missing: Mutex<Option<String>>,
    active: Option<(client::Lease, Arc<services::Services>)>,
    hint_shown: AtomicBool,
    generation: AtomicU64,
    work: watch::Sender<usize>,
    installing: AtomicBool,
    shutdown: CancellationToken,
    disposal: AsyncMutex<bool>,
    unregister: Mutex<Option<Release>>,
}
struct Work(watch::Sender<usize>);
impl Drop for Work {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}
struct Install<'a>(&'a AtomicBool);
impl Drop for Install<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
fn notify(ctx: &ExtensionContext, level: UiStatusSeverity, text: &str) -> Result<()> {
    if let Some(ui) = &ctx.ui {
        ui.present(PresentationChange::Notify(level, text))
    } else {
        Ok(())
    }
}
fn stale(e: &str) -> bool {
    e.starts_with("This extension ctx is stale after session replacement or reload.")
}
impl State {
    fn work(&self) -> Work {
        self.work.send_modify(|n| *n += 1);
        Work(self.work.clone())
    }
    async fn idle(&self) {
        let _ = self.work.subscribe().wait_for(|n| *n == 0).await;
    }
    fn start(self: &Arc<Self>, ctx: &ExtensionContext) -> Result<()> {
        let epoch = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        if self.active.is_none() {
            if self.runtime.kind() == RuntimeKind::Host
                && ctx.has_ui
                && !self.hint_shown.swap(true, Ordering::AcqRel)
            {
                notify(ctx, UiStatusSeverity::Info, HINT)?;
            }
            return Ok(());
        }
        let Some(work) = self.begin(ctx)? else {
            return Ok(());
        };
        let s = self.clone();
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _work = work;
            if let Err(e) = s.refresh(&ctx, epoch).await {
                s.runtime.logger().error(Default::default(), Some(&e));
            }
        });
        Ok(())
    }
    fn begin(&self, ctx: &ExtensionContext) -> Result<Option<Work>> {
        if self.shutdown.is_cancelled() {
            return Ok(None);
        }
        match ctx.set_status(ID, Some("cbm: idx")) {
            Err(e) if stale(&e) => Ok(None),
            result => result.map(|()| Some(self.work())),
        }
    }
    async fn refresh(&self, ctx: &ExtensionContext, epoch: u64) -> Result<()> {
        let Some((_, services)) = &self.active else {
            return Ok(());
        };
        let result = services.index(ctx.signal.clone().unwrap_or_default()).await;
        if self.generation.load(Ordering::Acquire) != epoch || self.shutdown.is_cancelled() {
            return Ok(());
        }
        let reported = ctx.set_status(ID, None).and_then(|()| {
            if !ctx.has_ui {return Ok(());}
            let warning = match result {
                Ok(None) => return Ok(()),
                Ok(Some(reason)) => format!("Codebase Memory: {reason} — skipped auto-indexing. Launch Felan from inside a project directory, or ask the agent to index it explicitly."),
                Err(error) => format!("Codebase Memory index failed: {error}. Automatic recovery is attempted for known daemon-coordination failures; if this persists, close other Felan sessions and retry."),
            };
            notify(ctx, UiStatusSeverity::Warning, &warning)
        });
        match reported {
            Err(e) if stale(&e) => Ok(()),
            r => r,
        }
    }
    async fn install(&self, ctx: &ExtensionContext) -> Result<()> {
        use UiStatusSeverity::{Info, Warning};

        let Some(deps) = &self.deps else {
            return self.ui.notify(Warning,
                "Codebase Memory installation is unavailable: no runtime-dependencies provider is configured.",
            ).await;
        };
        if self.installing.swap(true, Ordering::AcqRel) {
            return self
                .ui
                .notify(
                    Warning,
                    "Codebase Memory installation is already in progress.",
                )
                .await;
        }
        let _guard = Install(&self.installing);
        let _work = self.work();
        let signal = self.shutdown.child_token();
        if signal.is_cancelled()
            || ctx
                .signal
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err("This operation was aborted".into());
        }
        let request = deps.install(ID, Some(&signal));
        tokio::pin!(request);
        let outcome = if let Some(source) = &ctx.signal {
            tokio::select! {
                result = &mut request => result,
                () = source.cancelled() => { signal.cancel(); request.await }
            }
        } else {
            request.await
        };
        let outcome = match outcome {
            Err(e)
                if signal.is_cancelled()
                    && matches!(e.as_str(), "AbortError" | "This operation was aborted") =>
            {
                InstallResult::Cancelled("Codebase Memory setup request cancelled.".into())
            }
            r => r?,
        };
        match outcome {
            InstallResult::Installed => {
                let missing = client::detect(self.runtime.as_ref()).await.err();
                *self.missing.lock().unwrap() = missing.clone();
                match missing {
                    Some(e) => self.ui.notify(Warning, &e).await,
                    None => {
                        self.ui
                            .notify(
                                Info,
                                "Codebase Memory installed. Restart Felan to activate it.",
                            )
                            .await
                    }
                }
            }
            InstallResult::Unavailable(message) | InstallResult::Cancelled(message) => {
                self.ui.notify(Warning, &message).await
            }
        }
    }
    async fn command(&self, args: &str, ctx: &ExtensionContext) -> Result<()> {
        use UiStatusSeverity::Warning;
        match args
            .trim_matches(auto_index_paths::js_whitespace)
            .to_lowercase()
            .as_str()
        {
            "install" => self.install(ctx).await,
            "" | "refresh" => {
                if self.active.is_none() {
                    let missing = self.missing.lock().unwrap().clone();
                    let msg = match missing {
                        Some(reason) => format!("{reason} Use /codebase-memory install to install it."),
                        None => "Codebase Memory was installed after this session started. Restart Felan to activate it.".into(),
                    };
                    return self.ui.notify(Warning, &msg).await;
                }
                let epoch = self.generation.load(Ordering::Acquire);
                let Some(_work) = self.begin(ctx)? else {
                    return Ok(());
                };
                self.refresh(ctx, epoch).await
            }
            _ => {
                self.ui
                    .notify(Warning, "Usage: /codebase-memory [refresh|install]")
                    .await
            }
        }
    }
}
#[async_trait]
impl RuntimeLifecycle for State {
    fn busy(&self) -> bool {
        *self.work.borrow() != 0 || self.active.as_ref().is_some_and(|(l, _)| l.client.busy())
    }
    async fn settle(&self, mode: SettleMode) -> Result<()> {
        if matches!(mode, SettleMode::Drain) {
            self.idle().await;
            if let Some((l, _)) = &self.active {
                l.client.wait_idle().await;
            }
        }
        self.dispose().await
    }
    async fn dispose(&self) -> Result<()> {
        let mut done = self.disposal.lock().await;
        if !*done {
            self.shutdown.cancel();
            self.generation.fetch_add(1, Ordering::AcqRel);
            if let Some((lease, _)) = &self.active {
                lease.release().await;
            }
            self.idle().await;
            if let Some(release) = self.unregister.lock().unwrap().take() {
                release();
            }
            *done = true;
        }
        Ok(())
    }
}
