//! RTK command rewriting and output compaction.
mod command;
mod compact;
mod config;
mod runtime;
mod shapes;

use async_trait::async_trait;
use felan_agent::{AgentToolResult, CancellationToken};
use felan_extension::{
    Extension, ExtensionContext, Init, Result,
    automation::{
        ComparisonKind, SavingsCategory, SavingsMeasurement, SavingsOutcome, SavingsReporter,
        TokenUsage,
    },
    config::ConfigDefinition,
    hooks::{
        AgentEnd, BeforeAgentStart, SessionShutdown, SessionStart, ToolCall, ToolExecutionEnd,
        ToolExecutionStart, ToolExecutionUpdate, ToolId, ToolResult, ToolResultReply,
    },
    services::{RUNTIME_DEPENDENCIES_SERVICE, Requirements, RuntimeDependenciesService},
    ui::{ExtensionUi, PresentationChange, UiStatusSeverity},
};
use felan_models::{ContentBlock, ModelReference};
use felan_runtime::AgentRuntime;
use serde_json::{Map, Value};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Mutex as AsyncMutex;

use compact::{Options, compact, strip_ansi};
use config::Config;
use runtime::{
    GainSegment, Status, create_segment, flush_segments, inspect, persist_recovery, rewrite,
    trim_message, wrap_with_gain,
};
use shapes::{
    command_key, integer, is_compaction_tool, is_interactive_or_background, is_streaming_tool,
    read_command,
};

const PACKAGE: &str = "@felan-ai/ext-rtk-optimizer";
const NAME: &str = "RTK optimizer";
const SOURCE_FILTER_NOTE: &str = "RTK note: If file edits repeatedly fail because old text does not match, run '/rtk', disable lossy read compaction, re-read the file, apply the edit, and then re-enable compaction if desired.";

#[derive(Default)]
pub struct RtkOptimizerExtension;

pub use runtime::Status as RuntimeStatus;

impl RtkOptimizerExtension {
    pub const MANAGED_RTK_VERSION: &str = runtime::MANAGED_RTK_VERSION;

    pub async fn inspect_runtime(runtime: &dyn AgentRuntime) -> RuntimeStatus {
        inspect(runtime).await
    }

    pub async fn install_managed_rtk(
        runtime: &dyn AgentRuntime,
        on_status: &(dyn Fn(&str) + Send + Sync),
        signal: Option<&CancellationToken>,
    ) -> felan_runtime::Result<RuntimeStatus> {
        runtime::install_managed_rtk(runtime, on_status, signal).await
    }
}

#[async_trait]
impl Extension for RtkOptimizerExtension {
    fn name(&self) -> &str {
        PACKAGE
    }

    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(config::definition())
    }

    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![RUNTIME_DEPENDENCIES_SERVICE.key()],
            ..Default::default()
        }
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let api = &init.api;
        let state = Arc::new(Optimizer {
            config: Config::from(&api.config),
            agent_dir: api.agent_dir.clone(),
            runtime: api.runtime.clone(),
            ui: api.ui.clone(),
            savings: api.automation.savings.clone(),
            dependencies: api.services.get(&RUNTIME_DEPENDENCIES_SERVICE)?,
            session: Mutex::new(Session::default()),
            refresh: AsyncMutex::new(()),
            install_job: AsyncMutex::new(()),
            setup: CancellationToken::new(),
            segments: Mutex::new(HashMap::new()),
        });
        let reg = &api.registration;
        command::register(reg, state.clone())?;
        macro_rules! on {
            ($event:ty, |$state:ident, $e:ident, $ctx:ident| $body:block) => {{
                let state = state.clone();
                reg.on::<$event>(move |$e, $ctx| {
                    let $state = state.clone();
                    Box::pin(async move { $body })
                })?;
            }};
        }
        on!(SessionStart, |s, _event, ctx| {
            {
                let mut session = s.session.lock().unwrap();
                session.warnings.clear();
                session.suggestions.clear();
                session.clear_commands();
                session.missing_warning = false;
                session.deferred_warning = false;
            }
            if s.config.enabled {
                s.refresh(false).await;
                s.warn_missing(ctx).await?;
            }
            Ok(None)
        });
        on!(SessionShutdown, |s, _event, _ctx| {
            s.setup.cancel();
            drop(s.install_job.lock().await);
            s.session.lock().unwrap().clear_commands();
            s.segments.lock().unwrap().clear();
            let status = s.status();
            flush_segments(
                s.runtime.as_ref(),
                s.savings.as_deref(),
                status.command.as_deref().unwrap_or("rtk"),
            )
            .await;
            Ok(None)
        });
        on!(AgentEnd, |s, _event, _ctx| {
            s.session.lock().unwrap().active_commands.clear();
            Ok(None)
        });
        on!(BeforeAgentStart, |s, event, ctx| {
            if !s.config.enabled {
                return Ok(None);
            }
            if s.config.guard {
                s.refresh(true).await;
            }
            s.warn_missing(ctx).await?;
            if s.config.source_filter_note() {
                event.edit_options(|o| {
                    if !o.prompt_guidelines.iter().any(|g| g == SOURCE_FILTER_NOTE) {
                        o.prompt_guidelines.push(SOURCE_FILTER_NOTE.into());
                    }
                });
            }
            Ok(None)
        });
        on!(ToolCall, |s, event, ctx| {
            s.rewrite_call(event, ctx).await?;
            Ok(None)
        });
        on!(ToolExecutionStart, |s, event, _ctx| {
            if event.tool.tool_name == "exec_command"
                && let Some(command) = event
                    .args
                    .as_object()
                    .and_then(|a| read_command("exec_command", a))
            {
                s.session
                    .lock()
                    .unwrap()
                    .active_commands
                    .insert(event.tool.tool_call_id.clone(), command.into());
            }
            Ok(None)
        });
        on!(ToolExecutionUpdate, |s, event, _ctx| {
            s.execution_result(&event.tool, &mut event.partial_result, false);
            Ok(None)
        });
        on!(ToolExecutionEnd, |s, event, _ctx| {
            s.execution_result(&event.tool, &mut event.result, true);
            Ok(None)
        });
        on!(ToolResult, |s, event, ctx| {
            s.compact_result(event, ctx).await
        });
        Ok(())
    }
}

#[derive(Default)]
struct Notices {
    seen: HashSet<Arc<str>>,
    order: VecDeque<Arc<str>>,
}
impl Notices {
    fn remember(&mut self, text: &str, limit: usize) -> bool {
        if self.seen.contains(text) {
            return false;
        }
        let text: Arc<str> = text.into();
        self.seen.insert(text.clone());
        self.order.push_back(text);
        if self.order.len() > limit
            && let Some(old) = self.order.pop_front()
        {
            self.seen.remove(&old);
        }
        true
    }
    fn clear(&mut self) {
        self.seen.clear();
        self.order.clear();
    }
}

#[derive(Default)]
struct CodexSession {
    command: Option<Arc<str>>,
    model: Option<ModelReference>,
}

#[derive(Default)]
struct Session {
    status: Status,
    revision: u64,
    missing_warning: bool,
    deferred_warning: bool,
    warnings: Notices,
    suggestions: Notices,
    codex: HashMap<i64, CodexSession>,
    active_commands: HashMap<String, Arc<str>>,
    tool_models: HashMap<String, ModelReference>,
}
impl Session {
    fn clear_commands(&mut self) {
        self.codex.clear();
        self.active_commands.clear();
        self.tool_models.clear();
    }
}

type ModelKey = Option<(String, String)>;
struct Optimizer {
    config: Config,
    agent_dir: String,
    runtime: Arc<dyn AgentRuntime>,
    ui: Arc<dyn ExtensionUi>,
    savings: Option<Arc<dyn SavingsReporter>>,
    dependencies: Option<Arc<dyn RuntimeDependenciesService>>,
    session: Mutex<Session>,
    refresh: AsyncMutex<()>,
    install_job: AsyncMutex<()>,
    setup: CancellationToken,
    segments: Mutex<HashMap<ModelKey, GainSegment>>,
}

impl Optimizer {
    fn status(&self) -> Status {
        self.session.lock().unwrap().status.clone()
    }

    async fn refresh(&self, only_if_stale: bool) -> Status {
        let revision = {
            let session = self.session.lock().unwrap();
            if only_if_stale && is_fresh(&session.status) {
                return session.status.clone();
            }
            session.revision
        };
        let _refresh = self.refresh.lock().await;
        {
            let session = self.session.lock().unwrap();
            if session.revision != revision {
                return session.status.clone();
            }
        }
        self.inspect().await
    }

    async fn inspect(&self) -> Status {
        let status = inspect(self.runtime.as_ref()).await;
        let mut session = self.session.lock().unwrap();
        session.status = status.clone();
        session.revision = session.revision.wrapping_add(1);
        if status.available {
            session.deferred_warning = false;
        }
        status
    }

    fn warn_once(&self, ctx: &ExtensionContext, message: &str) -> Result<()> {
        if self.session.lock().unwrap().warnings.remember(message, 100) {
            notify_context(ctx, UiStatusSeverity::Warning, message)?;
        }
        Ok(())
    }

    async fn warn_missing(&self, ctx: &ExtensionContext) -> Result<()> {
        if !self.config.enabled || !self.config.guard {
            return Ok(());
        }
        {
            let session = self.session.lock().unwrap();
            if session.status.available || session.missing_warning {
                return Ok(());
            }
        }
        if let Some(dependencies) = &self.dependencies
            && dependencies.installing("rtk").await
        {
            let mut session = self.session.lock().unwrap();
            if !session.status.available && !session.missing_warning {
                session.deferred_warning = true;
            }
            return Ok(());
        }
        let deferred = self.session.lock().unwrap().deferred_warning;
        if deferred {
            self.refresh(false).await;
        }
        let message = {
            let mut s = self.session.lock().unwrap();
            s.deferred_warning = false;
            if s.status.available || s.missing_warning {
                return Ok(());
            }
            s.missing_warning = true;
            let reason = s
                .status
                .error
                .as_deref()
                .filter(|e| !e.is_empty())
                .map_or(String::new(), |e| format!(" ({e})"));
            format!(
                "{NAME}: rtk is unavailable; command rewriting is bypassed{reason}. Install it with /dependencies."
            )
        };
        notify_context(ctx, UiStatusSeverity::Warning, &message)
    }

    async fn rewrite_call(&self, event: &mut ToolCall, ctx: &ExtensionContext) -> Result<()> {
        let name = &event.tool.tool_name;
        let id = &event.tool.tool_call_id;
        if is_compaction_tool(name)
            && let Some(model) = &ctx.model
        {
            self.session.lock().unwrap().tool_models.insert(
                id.clone(),
                ModelReference {
                    provider: model.provider.clone(),
                    id: model.id.clone(),
                },
            );
        }
        if !self.config.enabled || is_interactive_or_background(name, &event.input) {
            return Ok(());
        }
        let Some(command) = read_command(name, &event.input) else {
            return Ok(());
        };
        if self.config.guard {
            self.refresh(true).await;
            self.warn_missing(ctx).await?;
        }
        let status = self.status();
        if self.config.guard && !status.available {
            return Ok(());
        }
        let rewritten =
            match rewrite(self.runtime.as_ref(), command, status.command.as_deref()).await {
                Ok(Some(s)) => s,
                Ok(None) => return Ok(()),
                Err(warning) => {
                    return self.warn_once(
                        ctx,
                        &format!(
                            "{NAME}: rtk rewrite skipped for '{}' ({}).",
                            trim_message(command, 100),
                            trim_message(&warning, 220)
                        ),
                    );
                }
            };
        if self.config.suggest {
            if self
                .session
                .lock()
                .unwrap()
                .suggestions
                .remember(&format!("{command}:{rewritten}"), 200)
                && ctx.has_ui
            {
                notify_context(
                    ctx,
                    UiStatusSeverity::Info,
                    &format!("RTK suggestion: {rewritten}"),
                )?;
            }
        } else {
            let replacement = if self.config.track_savings && self.savings.is_some() {
                self.track_rewrite(id, &rewritten).await
            } else {
                None
            };
            let message = (self.config.rewrite_notifications && ctx.has_ui).then(|| {
                format!(
                    "RTK rewrite: {} -> {}",
                    trim_message(command, 100),
                    trim_message(&rewritten, 120)
                )
            });
            if let Some(key) = command_key(name)
                && let Some(value) = event.input.get_mut(key)
            {
                *value = Value::String(replacement.unwrap_or(rewritten));
            }
            if let Some(message) = message {
                notify_context(ctx, UiStatusSeverity::Info, &message)?;
            }
        }
        Ok(())
    }

    async fn track_rewrite(&self, call_id: &str, rewritten: &str) -> Option<String> {
        let model = self
            .session
            .lock()
            .unwrap()
            .tool_models
            .get(call_id)
            .cloned();
        let key = model.as_ref().map(|m| (m.provider.clone(), m.id.clone()));
        if let Some(segment) = self.segments.lock().unwrap().get(&key) {
            return Some(wrap_with_gain(rewritten, segment));
        }
        let segment = create_segment(self.runtime.as_ref(), model).await?;
        let wrapped = wrap_with_gain(rewritten, &segment);
        self.segments.lock().unwrap().insert(key, segment);
        Some(wrapped)
    }

    fn execution_result(&self, tool: &ToolId, result: &mut AgentToolResult, end: bool) {
        if tool.tool_name == "exec_command" {
            let mut s = self.session.lock().unwrap();
            if let Some(id) = result
                .get("details")
                .and_then(|d| integer(&d["session_id"]))
                && let Some(command) = s.active_commands.get(&tool.tool_call_id).cloned()
            {
                let model = s.tool_models.get(&tool.tool_call_id).cloned();
                let codex = s.codex.entry(id).or_default();
                codex.command = Some(command);
                if model.is_some() {
                    codex.model = model;
                }
            }
            if end {
                s.active_commands.remove(&tool.tool_call_id);
            }
        }
        if self.config.enabled
            && self.config.output.enabled
            && self.config.output.strip_ansi
            && is_streaming_tool(&tool.tool_name)
            && let Some(content) = result.get_mut("content").and_then(Value::as_array_mut)
        {
            for block in content {
                if block["type"] == "text"
                    && let Some(text) = block.get_mut("text")
                    && let Some(value) = text.as_str()
                    && let Cow::Owned(clean) = strip_ansi(value)
                {
                    *text = Value::String(clean);
                }
            }
        }
    }

    async fn compact_result(
        &self,
        event: &mut ToolResult,
        ctx: &ExtensionContext,
    ) -> Result<Option<ToolResultReply>> {
        let name = &event.tool.tool_name;
        let id = &event.tool.tool_call_id;
        if !is_compaction_tool(name) {
            return Ok(None);
        }
        let command = read_command(name, &event.input);
        let exit = event
            .details
            .as_ref()
            .and_then(|d| integer(&d["exit_code"]));
        let (origin, model) = {
            let mut s = self.session.lock().unwrap();
            if name == "write_stdin" {
                let codex =
                    event
                        .input
                        .get("session_id")
                        .and_then(integer)
                        .and_then(|session_id| {
                            if exit.is_some() {
                                s.codex.remove(&session_id)
                            } else {
                                s.codex.get(&session_id).map(|c| CodexSession {
                                    command: c.command.clone(),
                                    model: c.model.clone(),
                                })
                            }
                        });
                codex.map_or((None, None), |c| (c.command, c.model))
            } else {
                if name == "exec_command"
                    && let Some(command) = command
                    && let Some(session_id) = event
                        .details
                        .as_ref()
                        .and_then(|d| integer(&d["session_id"]))
                {
                    s.codex.entry(session_id).or_default().command = Some(command.into());
                }
                (None, s.tool_models.get(id).cloned())
            }
        };
        if !self.config.enabled || !self.config.output.enabled {
            return Ok(None);
        }
        let Some(mut outcome) = compact(
            name,
            &event.input,
            &event.content,
            &self.config.output,
            Options {
                cwd: &ctx.cwd,
                agent_dir: &self.agent_dir,
                command: command.or(origin.as_deref()),
                failed: event.is_error || exit.is_some_and(|e| e != 0),
            },
        ) else {
            self.session.lock().unwrap().tool_models.remove(id);
            return Ok(None);
        };
        if let Some(metadata) = &mut outcome.metadata
            && metadata["truncated"] == true
        {
            let original = recovery_text(&event.content);
            let Some(path) = persist_recovery(self.runtime.as_ref(), &original).await else {
                self.warn_once(ctx, "RTK optimizer: output was not compacted because a recovery copy could not be stored.")?;
                return Ok(None);
            };
            if let Some(ContentBlock::Text { text, .. }) = outcome.content.first_mut() {
                use std::fmt::Write as _;
                let _ = write!(text, "\n[RTK recovery: full original output at {path}]");
            }
            metadata["recoveryPath"] = Value::String(path);
        }
        if self.config.track_savings
            && let Some(reporter) = &self.savings
        {
            let tokens =
                |content: &[ContentBlock]| texts(content).map(str::len).sum::<usize>().div_ceil(4);
            let baseline = tokens(&event.content);
            let actual = tokens(&outcome.content);
            if baseline != actual {
                let estimate = |value| SavingsOutcome {
                    cost_usd: None,
                    model: model.clone(),
                    tokens: Some(TokenUsage {
                        input: value as f64,
                        output: 0.,
                        cache_read: None,
                        cache_write: None,
                        cache_write_1h: None,
                    }),
                };
                let measurement = SavingsMeasurement {
                    category: SavingsCategory::OutputOptimization,
                    operation: Some("post-tool-compaction".into()),
                    baseline: estimate(baseline),
                    actual: estimate(actual),
                    kind: ComparisonKind::EstimatedBaseline,
                    method: "utf8-bytes/4-ceil-v1".into(),
                    calls: None,
                    tool: Some(name.clone()),
                    techniques: (!outcome.techniques.is_empty()).then_some(outcome.techniques),
                };
                let reporter = reporter.clone();
                tokio::spawn(async move {
                    let _ = reporter.report(measurement).await;
                });
            }
        }
        self.session.lock().unwrap().tool_models.remove(id);
        Ok(Some(ToolResultReply {
            content: Some(outcome.content),
            details: outcome
                .metadata
                .map(|m| merge_details(event.details.take(), m)),
            ..Default::default()
        }))
    }
}

fn is_fresh(status: &Status) -> bool {
    status
        .checked_at
        .is_some_and(|t| t.elapsed().is_ok_and(|age| age <= Duration::from_secs(30)))
}

fn notify_context(ctx: &ExtensionContext, level: UiStatusSeverity, message: &str) -> Result<()> {
    if let Some(ui) = &ctx.ui {
        ui.present(PresentationChange::Notify(level, message))?;
    }
    Ok(())
}

fn texts(content: &[ContentBlock]) -> impl Iterator<Item = &str> + Clone {
    content.iter().filter_map(|block| match block {
        ContentBlock::Text { text, .. } => Some(text.as_str()),
        _ => None,
    })
}

fn recovery_text(content: &[ContentBlock]) -> Cow<'_, str> {
    let mut text = texts(content);
    let Some(first) = text.next() else {
        return Cow::Borrowed("");
    };
    let Some(second) = text.next() else {
        return Cow::Borrowed(first);
    };
    let size = first.len() + second.len() + 1 + text.clone().map(|s| s.len() + 1).sum::<usize>();
    let mut out = String::with_capacity(size);
    out.push_str(first);
    for value in std::iter::once(second).chain(text) {
        out.push('\n');
        out.push_str(value);
    }
    Cow::Owned(out)
}

fn merge_details(details: Option<Value>, compaction: Value) -> Value {
    let (mut base, raw) = match details {
        Some(Value::Object(map)) if !map.is_empty() => (map, None),
        raw => (Map::new(), raw),
    };
    base.insert("rtkCompaction".into(), compaction.clone());
    let metadata = base
        .entry("metadata")
        .or_insert_with(|| Value::Object(Map::new()));
    if !metadata.is_object() {
        *metadata = Value::Object(Map::new());
    }
    metadata["rtkCompaction"] = compaction;
    if let Some(raw) = raw {
        base.insert("rawDetails".into(), raw);
    }
    Value::Object(base)
}

#[cfg(test)]
mod tests;
