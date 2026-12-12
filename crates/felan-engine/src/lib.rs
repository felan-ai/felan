//! Felan's in-process session over a Pi transcript and a host runtime.
mod actions;
mod bridge;
mod compaction;
mod dynamic_thinking;
mod events;
mod tool_approval;
mod turn_classification;
pub use tool_approval::ToolApproval;
mod cache_warming;
mod navigation;
mod nested;
pub mod prompt;
pub mod resources;
mod retry;
mod run;
mod step_hold;
pub use step_hold::{StepHold, StepState};
pub mod selection;
mod session_access;
pub mod tiers;
pub mod tools;

pub use actions::SessionHandle;
use felan_agent::{Agent, AgentLoopConfig, AgentOptions, AgentState, Clock, QueueMode};
pub use felan_extension::hooks::{PromptOptions, StreamingBehavior};
use felan_extension::{
    ExtensionContext, RegisteredTool, Runner, ToolExposure, format_capabilities, hooks as h,
    providers::ModelRuntime,
};
use felan_models::{Model, StreamFn, clamp_thinking_level};
use felan_runtime::AgentRuntime;
use felan_session::Transcript;
use futures::FutureExt;
use indexmap::{IndexMap, IndexSet};
pub use run::{PromptInput, Submission};
use selection::{ScopedModel, Selection};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tokio::sync::watch;

type Result<T> = std::result::Result<T, String>;
pub type Listener = Arc<dyn Fn(&Value) + Send + Sync>;
pub enum SessionEvent<'a> {
    Json(&'a Value),
    MessageUpdate {
        message: &'a felan_models::AssistantMessageSnapshot,
        event: &'a felan_models::AssistantMessageEvent,
    },
}

#[derive(Clone)]
enum Observer {
    Json(Listener),
    Event(Arc<dyn Fn(SessionEvent<'_>) + Send + Sync>),
}

pub type PreviewSources = Arc<dyn Fn() -> Box<dyn felan_session::Sources> + Send + Sync>;
pub type SettingsWriter = Arc<dyn Fn(&Value) -> Result<()> + Send + Sync>;
pub struct SessionOptions {
    pub runtime: Arc<dyn AgentRuntime>,
    pub transcript: Transcript,
    pub models: Arc<dyn ModelRuntime>,
    pub model: Option<Model>,
    pub scoped_models: Vec<ScopedModel>,
    pub thinking_level: Option<String>,
    pub dynamic_thinking: bool,
    pub dynamic_thinking_savings: Option<Arc<dyn felan_extension::automation::SavingsReporter>>,
    pub settings: Value,
    pub write_settings: Option<SettingsWriter>,
    pub runner: Runner,
    pub actions: SessionHandle,
    pub context: ExtensionContext,
    pub skills: Option<Vec<Value>>,
    pub skill_paths: Vec<std::path::PathBuf>,
    pub skill_scopes: IndexMap<std::path::PathBuf, resources::LocalSkillScope>,
    pub custom_tools: Vec<RegisteredTool>,
    pub tool_approval: Option<ToolApproval>,
    pub append_system_prompt: Vec<String>,
    pub child_instructions: Option<String>,
    pub initial_name: Option<String>,
    pub clock: Option<Arc<dyn Clock>>,
    pub preview_sources: PreviewSources,
    pub stream_fn: Option<Arc<dyn StreamFn>>,
    pub start: h::SessionStart,
}
impl SessionOptions {
    pub fn new(
        runtime: Arc<dyn AgentRuntime>,
        transcript: Transcript,
        models: Arc<dyn ModelRuntime>,
    ) -> Self {
        Self {
            runtime,
            transcript,
            models,
            model: None,
            scoped_models: vec![],
            thinking_level: None,
            dynamic_thinking: false,
            dynamic_thinking_savings: None,
            settings: json!({}),
            write_settings: None,
            runner: Runner::default(),
            actions: SessionHandle::default(),
            context: Default::default(),
            skills: None,
            skill_paths: vec![],
            skill_scopes: IndexMap::new(),
            custom_tools: vec![],
            tool_approval: None,
            append_system_prompt: vec![],
            child_instructions: None,
            initial_name: None,
            clock: None,
            preview_sources: Arc::new(|| Box::new(felan_session::SystemSources)),
            stream_fn: None,
            start: h::SessionStart {
                reason: h::StartReason::Startup,
                previous_session_file: None,
            },
        }
    }
}
#[derive(Default)]
struct Pending {
    steering: Vec<String>,
    follow_up: Vec<String>,
    custom: Vec<Value>,
    bash: Vec<Value>,
    next_turn: Vec<Value>,
}
pub struct AgentSession {
    pub step_hold: StepHold,
    agent: Agent,
    cache_warmer: cache_warming::Warmer,
    stream: Arc<dyn StreamFn>,
    summary_stream_needs_auth: bool,
    rt: Arc<dyn AgentRuntime>,
    models: Arc<felan_extension::providers::SessionModels>,
    transcript: Mutex<Transcript>,
    runner: Runner,
    clock: Arc<dyn Clock>,
    preview_sources: PreviewSources,
    settings: Mutex<Value>,
    write_settings: Option<SettingsWriter>,
    base: Mutex<PromptOptions>,
    run_options: Mutex<Option<PromptOptions>>,
    child_instructions: Option<String>,
    project: Option<Value>,
    custom_tools: Vec<RegisteredTool>,
    registry: Mutex<IndexMap<String, RegisteredTool>>,
    tool_approval: Option<tool_approval::ToolApprovals>,
    nested: nested::NestedCalls,
    finalized: Mutex<Vec<(Value, String)>>,
    edited: AtomicBool,
    delivered_image_content: Mutex<Option<Value>>,
    listeners: Mutex<IndexMap<u64, Observer>>,
    reply_barrier: Mutex<Option<run::ReplyBarrier>>,
    serial: AtomicU64,
    pending: Mutex<Pending>,
    busy: watch::Sender<bool>,
    activities: watch::Sender<usize>,
    deferred: Mutex<Option<Vec<run::Deferred>>>,
    aborted: AtomicBool,
    abort_generation: AtomicU64,
    closing: AtomicBool,
    closed: AtomicBool,
    turn: AtomicU64,
    attempt: AtomicU64,
    last_assistant: Mutex<Option<(Value, String)>>,
    retry_cancel: watch::Sender<()>,
    summary: Mutex<Option<felan_models::CancellationToken>>,
    overflow_recovery_attempted: AtomicBool,
    context: ExtensionContext,
    handle: SessionHandle,
    outcome: Mutex<h::Outcome>,
    pub model_fallback: Option<String>,
    pub diagnostics: Mutex<Vec<Value>>,
    start: Mutex<Option<h::SessionStart>>,
    skill_paths: Vec<std::path::PathBuf>,
    skill_scopes: IndexMap<std::path::PathBuf, resources::LocalSkillScope>,
    explicit_skills: bool,
    skill_generation: AtomicU64,
    selected: AtomicBool,
    pub selection: Selection,
    scoped: Mutex<Vec<ScopedModel>>,
    invalidated: AtomicBool,
    turn_classification: Option<Arc<turn_classification::Registry>>,
    dynamic_thinking: Option<dynamic_thinking::DynamicThinking>,
}
impl AgentSession {
    pub async fn create(o: SessionOptions) -> Result<Arc<Self>> {
        let s = Self::compose(o).await?;
        s.activate().await;
        Ok(s)
    }
    pub async fn compose(mut o: SessionOptions) -> Result<Arc<Self>> {
        if o.dynamic_thinking
            && o.runtime.classifier().is_some()
            && o.actions.turn_classification.is_none()
        {
            o.actions.enable_turn_classification(false);
        }
        let history = o.transcript.build_session_context();
        let existing = !history.messages.is_empty();
        let models = Arc::new(o.runner.model_registry(o.models));
        let patterns: Vec<_> = o.settings["enabledModels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let available_models = if o.model.is_none() || !patterns.is_empty() {
            models.get_available().await?
        } else {
            Vec::new()
        };
        if o.scoped_models.is_empty() && !patterns.is_empty() {
            o.scoped_models = felan_catalog::resolver::resolve_scope(&patterns, &available_models)
                .scoped_models
                .into_iter()
                .map(|scoped| ScopedModel {
                    model: scoped.model.clone(),
                    thinking_level: scoped.thinking_level,
                })
                .collect();
        }
        let available = |p: &str, id: &str| {
            available_models
                .iter()
                .find(|m| m.provider == p && m.id == id)
                .cloned()
        };
        let mut fallback = None;
        let mut model = o.model.take();
        if model.is_none()
            && existing
            && let Some(old) = history.model
        {
            let p = old["provider"].as_str().unwrap_or_default();
            let id = old["modelId"].as_str().unwrap_or_default();
            model = available(p, id);
            if model.is_none() {
                fallback = Some(format!("Could not restore model {p}/{id}"));
            }
        }
        let mut scoped_level = None;
        if model.is_none() {
            if !existing && let Some(scoped) = o.scoped_models.first() {
                model = Some(scoped.model.clone());
                scoped_level.clone_from(&scoped.thinking_level);
            } else {
                model = o.settings["defaultProvider"]
                    .as_str()
                    .zip(o.settings["defaultModel"].as_str())
                    .and_then(|(p, id)| available(p, id))
                    .or_else(|| {
                        felan_catalog::host::FELAN_DEFAULT_MODEL_PER_PROVIDER
                            .iter()
                            .find_map(|(p, id)| available(p, id))
                    })
                    .or_else(|| available_models.first().cloned());
            }
            if let (Some(s), Some(m)) = (&mut fallback, &model) {
                s.push_str(&format!(". Using {}/{}", m.provider, m.id));
            }
        }
        let selected = model.is_some();
        let model = model.unwrap_or_else(|| AgentOptions::default().config.model);
        if !selected {
            fallback = Some("No models available.".into());
        }
        let has_level = o
            .transcript
            .get_branch(None)
            .iter()
            .any(|e| e["type"] == "thinking_level_change");
        let level = o
            .thinking_level
            .as_deref()
            .or_else(|| (existing && has_level).then_some(history.thinking_level.as_str()))
            .or(scoped_level.as_deref())
            .or_else(|| {
                (!existing)
                    .then(|| {
                        o.settings["modelThinkingLevels"]
                            [format!("{}/{}", model.provider, model.id)]
                        .as_str()
                    })
                    .flatten()
            })
            .or(o.settings["defaultThinkingLevel"].as_str())
            .unwrap_or("medium");
        let level = clamp_thinking_level(&model, level).to_owned();
        if !existing && selected {
            o.transcript
                .append_model_change(&model.provider, &model.id)
                .map_err(err)?;
        }
        if !existing || !has_level {
            o.transcript
                .append_thinking_level_change(&level)
                .map_err(err)?;
        }
        if let Some(name) = o.initial_name.as_deref() {
            o.transcript.append_session_info(name).map_err(err)?;
        }
        let mut config = AgentLoopConfig::new(model.clone());
        if let Some(c) = o.clock {
            config.clock = c;
        }
        let clock = config.clock.clone();
        let project = prompt::project(&*o.runtime, clock.timestamp()).await;
        let handle = o.actions.clone();
        config.hooks = Arc::new(handle.clone());
        let mut stream: Arc<dyn StreamFn> = models.clone();
        let mut wrapped = false;
        for ext in o.runner.execution_contributions() {
            stream = ext.wrap_stream_fn(stream);
            wrapped = true;
        }
        let summary_stream_needs_auth = o.stream_fn.is_some() || wrapped;
        let replay = o.stream_fn.clone().unwrap_or_else(|| models.clone());
        let stream = o.stream_fn.unwrap_or(stream);
        config.stream_fn = Some(Arc::new(cache_warming::SessionStream {
            session: handle.clone(),
            active: stream.clone(),
            replay,
        }));
        let opts = &mut config.options;
        opts.http_client = Some(felan_models::OpenAiCompletions::session_http_client()?);
        opts.reasoning = Some(level);
        opts.session_id = Some(o.transcript.session_id().into());
        // Pi's settings manager gives every session this default, a worker's session too.
        opts.transport = Some(
            o.settings["transport"]
                .as_str()
                .unwrap_or("auto")
                .to_owned(),
        );
        opts.thinking_budgets =
            serde_json::from_value(o.settings["thinkingBudgets"].clone()).unwrap_or_default();
        let retry = &o.settings["retry"]["provider"];
        opts.max_retry_delay_ms = Some(retry["maxRetryDelayMs"].as_u64().unwrap_or(60000));
        opts.max_retries = retry["maxRetries"].as_u64().and_then(|v| v.try_into().ok());
        opts.timeout_ms = retry["timeoutMs"].as_u64().or_else(|| {
            o.settings["httpIdleTimeoutMs"]
                .as_u64()
                .map(|n| if n == 0 { 2147483647 } else { n })
        });
        bridge::install_provider_hooks(opts, &handle);
        let mut options = AgentOptions::new(config);
        options.context.messages = history.messages;
        let mode = |key: &str| {
            if o.settings[key] == "all" {
                QueueMode::All
            } else {
                QueueMode::OneAtATime
            }
        };
        options.steering_mode = mode("steeringMode");
        options.follow_up_mode = mode("followUpMode");
        let agent = Agent::new(options)?;
        let (registry, runtime_tools) =
            tools::registry_with_runtime(o.runtime.clone(), model, &o.runner, &o.custom_tools);
        let tool_approval = o.tool_approval.map(|config| {
            tool_approval::ToolApprovals::new(config, &registry, &runtime_tools, &o.custom_tools)
        });
        // Felan supplies its own tools, so Pi does not replay the transcript's loadout at startup.
        let names = defaults(&registry);
        let addendum = format_capabilities(o.runner.capabilities())
            .into_iter()
            .chain(
                o.append_system_prompt
                    .into_iter()
                    .filter(|s| !prompt::trim(s).is_empty()),
            )
            .collect::<Vec<_>>()
            .join("\n\n");
        let resources =
            resources::load_scoped_skills(&*o.runtime, &o.skill_paths, &o.skill_scopes).await;
        let explicit_skills = o.skills.is_some();
        let base = PromptOptions {
            cwd: o.runtime.cwd().to_string_lossy().into(),
            custom_prompt: Some(prompt::PREAMBLE.into()),
            skills: o.skills.unwrap_or(resources.skills),
            append_system_prompt: addendum,
            selected_tools: vec![],
            ..Default::default()
        };
        o.context.cwd = base.cwd.clone();
        o.context.session_id = o.transcript.session_id().into();
        o.context.session_access = Some(Arc::new(handle.clone()));
        o.context.model_registry = Some(models.clone());
        o.context.tool_host = Some(Arc::new(handle.clone()));
        let dynamic_thinking =
            (o.dynamic_thinking && o.runtime.classifier().is_some() && o.thinking_level.is_none())
                .then(|| dynamic_thinking::DynamicThinking::new(o.dynamic_thinking_savings));
        let s = Arc::new(Self {
            agent,
            cache_warmer: Default::default(),
            stream,
            summary_stream_needs_auth,
            rt: o.runtime,
            models,
            transcript: Mutex::new(o.transcript),
            runner: o.runner,
            clock,
            preview_sources: o.preview_sources,
            settings: Mutex::new(o.settings),
            write_settings: o.write_settings,
            base: Mutex::new(base),
            run_options: Mutex::new(None),
            child_instructions: o.child_instructions,
            project,
            custom_tools: o.custom_tools,
            registry: Mutex::new(registry),
            tool_approval,
            nested: Default::default(),
            finalized: Default::default(),
            edited: false.into(),
            delivered_image_content: Default::default(),
            listeners: Default::default(),
            reply_barrier: Default::default(),
            serial: 1.into(),
            pending: Default::default(),
            busy: watch::channel(false).0,
            activities: watch::channel(0).0,
            deferred: Default::default(),
            aborted: false.into(),
            abort_generation: 0.into(),
            closing: false.into(),
            closed: false.into(),
            turn: 0.into(),
            attempt: 0.into(),
            last_assistant: Default::default(),
            retry_cancel: watch::channel(()).0,
            summary: Default::default(),
            overflow_recovery_attempted: false.into(),
            context: o.context,
            handle: handle.clone(),
            outcome: Mutex::new(h::Outcome::Completed),
            step_hold: StepHold::default(),
            model_fallback: fallback,
            diagnostics: Mutex::new(resources.diagnostics),
            start: Mutex::new(Some(o.start)),
            skill_paths: o.skill_paths,
            skill_scopes: o.skill_scopes,
            explicit_skills,
            skill_generation: 0.into(),
            selected: selected.into(),
            selection: handle.selection.clone(),
            turn_classification: handle.turn_classification.clone(),
            dynamic_thinking,
            scoped: Mutex::new(o.scoped_models),
            invalidated: false.into(),
        });
        handle.bind(&s)?;
        s.apply_tools(&names);
        let cb = handle.clone();
        s.agent.subscribe(Arc::new(move |event, _| {
            let h = cb.clone();
            async move { h.session()?.event(event).await }.boxed()
        }));
        Ok(s)
    }
    pub async fn activate(&self) {
        let Some(mut start) = self.start.lock().unwrap().take() else {
            return;
        };
        self.runner.notify(&mut start, &self.context()).await;
        let paths = self
            .runner
            .resources(
                &h::ResourcesDiscover {
                    cwd: self.context.cwd.clone(),
                    reason: if matches!(start.reason, h::StartReason::Reload) {
                        h::DiscoverReason::Reload
                    } else {
                        h::DiscoverReason::Startup
                    },
                },
                &self.context(),
            )
            .await;
        if !self.explicit_skills && !paths.skill_paths.is_empty() {
            let mut all = self.skill_paths.clone();
            for r in paths.skill_paths {
                let p = std::path::Path::new(&r.extension_path);
                all.push(p.parent().unwrap_or(self.rt.cwd()).join(r.path));
            }
            let resources =
                resources::load_scoped_skills(&*self.rt, &all, &self.skill_scopes).await;
            self.base.lock().unwrap().skills = resources.skills;
            self.skill_generation.fetch_add(1, Ordering::Release);
            self.diagnostics
                .lock()
                .unwrap()
                .extend(resources.diagnostics);
        }
        self.refresh_tools();
    }
    pub fn state(&self) -> AgentState {
        let mut state = self.agent.state();
        if let Some(message) = &mut state.streaming_message {
            run::take_queued_image_flag(message);
        }
        state
    }
    pub fn scoped_models(&self) -> Vec<ScopedModel> {
        self.scoped.lock().unwrap().clone()
    }
    pub fn is_streaming(&self) -> bool {
        *self.busy.borrow() && self.deferred.lock().unwrap().is_none()
    }
    pub fn is_idle(&self) -> bool {
        !self.is_streaming() && self.summary.lock().unwrap().is_none()
    }
    pub fn read_transcript<T>(&self, f: impl FnOnce(&Transcript) -> T) -> T {
        f(&self.transcript.lock().unwrap())
    }
    pub fn model_selection(&self) -> (Option<Model>, String) {
        let (model, thinking) = self.agent.selection();
        (
            self.selected.load(Ordering::Acquire).then_some(model),
            thinking,
        )
    }
    pub fn context(&self) -> ExtensionContext {
        let (model, thinking) = self.model_selection();
        let handle = self.handle.clone();
        ExtensionContext {
            signal: self.agent.signal(),
            model,
            thinking_level: Some(thinking),
            get_system_prompt: Some(Arc::new(move || {
                prompt::render(&handle.session()?.options())
            })),
            ..self.context.clone()
        }
    }
    pub async fn expand_skill_command(&self, name: &str, args: &str) -> Option<String> {
        let skill = self
            .base
            .lock()
            .unwrap()
            .skills
            .iter()
            .find(|s| s["name"] == name)
            .cloned()?;
        let path = skill["filePath"].as_str()?;
        let dir = skill["baseDir"].as_str()?;
        let limit = 256 * 1024;
        let bytes = self
            .rt
            .read_file(
                std::path::Path::new(path),
                &felan_runtime::FileReadOptions {
                    max_bytes: Some(limit + 1),
                },
            )
            .await
            .ok()?;
        if bytes.len() > limit {
            return None;
        }
        let (_, body) = resources::frontmatter(std::str::from_utf8(&bytes).ok()?).ok()?;
        let mut text = format!(
            "<skill name=\"{name}\" location=\"{path}\">\nReferences are relative to {dir}.\n\n{}\n</skill>",
            prompt::trim(&body)
        );
        let args = prompt::trim(args);
        if !args.is_empty() {
            text.push_str("\n\n");
            text.push_str(args);
        }
        Some(text)
    }
    pub fn skill_generation(&self) -> u64 {
        self.skill_generation.load(Ordering::Acquire)
    }
    pub fn loaded_skills(&self) -> Vec<Value> {
        self.base.lock().unwrap().skills.clone()
    }
    pub fn options(&self) -> PromptOptions {
        let mut options = self.effective_prompt_options();
        options.model = Some((&self.agent.selection().0).into());
        options
    }
    fn base_prompt_options(&self) -> PromptOptions {
        let mut options = self.base.lock().unwrap().clone();
        options.model = Some((&self.agent.selection().0).into());
        options
    }
    fn effective_prompt_options(&self) -> PromptOptions {
        self.run_options
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| self.base.lock().unwrap().clone())
    }
    pub fn subscribe(&self, listener: Listener) -> u64 {
        self.observe(Observer::Json(listener))
    }
    pub fn subscribe_events(&self, listener: Arc<dyn Fn(SessionEvent<'_>) + Send + Sync>) -> u64 {
        self.observe(Observer::Event(listener))
    }
    fn observe(&self, listener: Observer) -> u64 {
        let id = self.serial.fetch_add(1, Ordering::Relaxed);
        self.listeners.lock().unwrap().insert(id, listener);
        id
    }
    pub fn unsubscribe(&self, id: u64) {
        self.listeners.lock().unwrap().shift_remove(&id);
    }
    fn for_each_observer(&self, mut emit: impl FnMut(Observer)) {
        let mut id = 0;
        loop {
            let next = self
                .listeners
                .lock()
                .unwrap()
                .iter()
                .find(|(k, _)| **k > id)
                .map(|(k, f)| (*k, f.clone()));
            let Some((k, f)) = next else { break };
            id = k;
            emit(f);
        }
    }
    fn emit(&self, v: Value) {
        self.for_each_observer(|observer| match observer {
            Observer::Json(f) => f(&v),
            Observer::Event(f) => f(SessionEvent::Json(&v)),
        });
    }
    fn emit_update(
        &self,
        message: &felan_models::AssistantMessageSnapshot,
        event: &felan_models::AssistantMessageEvent,
        parent: Option<&str>,
    ) {
        let mut json = None;
        self.for_each_observer(|observer| match observer {
            Observer::Json(f) => f(json.get_or_insert_with(|| {
                let mut wire = json!({"type":"message_update","assistantMessageEvent":event,"message":message});
                if let Some(id) = parent {
                    wire["parentToolCallId"] = id.into();
                }
                wire
            })),
            Observer::Event(f) => f(SessionEvent::MessageUpdate { message, event }),
        });
    }
    pub fn run_hold_refusals(&self) -> Vec<String> {
        self.runner.run_hold_refusals()
    }
    pub fn commands(&self) -> Vec<felan_extension::ResolvedCommand> {
        self.runner.commands()
    }
    pub fn active_tools(&self) -> Vec<String> {
        self.base.lock().unwrap().selected_tools.clone()
    }
    /// Names of every registered tool, active or not, grouped by the package that registered it
    /// in load order. A package that registers a tool late keeps its place, as in Pi's registry.
    pub fn registered_tool_names(&self) -> Vec<String> {
        self.registry.lock().unwrap().keys().cloned().collect()
    }
    pub fn registered_tool_declarations(&self) -> Vec<felan_models::Tool> {
        self.registry
            .lock()
            .unwrap()
            .values()
            .filter(|t| !matches!(t.metadata.exposure, ToolExposure::Hidden))
            .map(|t| t.tool.declaration().clone())
            .collect()
    }
    pub fn apply_tools(&self, names: &[String]) {
        let map = self.registry.lock().unwrap().clone();
        let previous = self.active_tools();
        let active: IndexSet<_> = previous
            .iter()
            .filter(|n| names.contains(n))
            .chain(names)
            .filter(|n| {
                map.get(*n)
                    .is_some_and(|t| !matches!(t.metadata.exposure, ToolExposure::Hidden))
            })
            .cloned()
            .collect();
        let (tools, hidden) = tools::loadout(&map, &active);
        self.agent.set_tools(tools);
        let mut b = self.base.lock().unwrap();
        b.hidden_tools = hidden;
        b.selected_tools = active.into_iter().collect();
        b.tool_snippets = map
            .iter()
            .filter_map(|(n, t)| Some((n.clone(), t.metadata.prompt_snippet.clone()?)))
            .collect();
        b.tool_guidelines = map
            .iter()
            .filter(|(_, t)| !t.metadata.prompt_guidelines.is_empty())
            .map(|(n, t)| (n.clone(), t.metadata.prompt_guidelines.clone()))
            .collect();
    }
    pub fn refresh_tools(&self) {
        let (fresh, runtime) = tools::registry_with_runtime(
            self.rt.clone(),
            self.state().model,
            &self.runner,
            &self.custom_tools,
        );
        let mut active = self.active_tools();
        {
            let mut map = self.registry.lock().unwrap();
            active.extend(
                defaults(&fresh)
                    .into_iter()
                    .filter(|n| !map.contains_key(n)),
            );
            if let Some(approval) = &self.tool_approval {
                approval.refresh_runtime(&fresh, &runtime);
            }
            *map = fresh;
        }
        self.apply_tools(&active);
    }
    pub fn settings(&self) -> Value {
        self.settings.lock().unwrap().clone()
    }
    pub fn replace_settings(&self, settings: Value) {
        let off = settings
            .get("cacheWarming")
            .is_none_or(|value| value == "off");
        *self.settings.lock().unwrap() = settings;
        if off {
            self.cache_warmer.cancel();
        }
    }
    pub fn suspend_cache_warming(&self, suspended: bool) {
        self.cache_warmer.set_suspended(suspended);
    }
    fn update_settings(&self, f: impl FnOnce(&mut Value)) -> Result<()> {
        let settings = {
            let mut s = self.settings.lock().unwrap();
            f(&mut s);
            s.clone()
        };
        if let Some(w) = &self.write_settings {
            w(&settings)?;
        }
        Ok(())
    }
    fn change_thinking(
        &self,
        level: &str,
        persist: bool,
    ) -> Result<Option<h::ThinkingLevelSelect>> {
        let (model, previous) = self.agent.selection();
        let v = clamp_thinking_level(&model, level);
        self.agent.set_thinking_level(v.into());
        if persist {
            self.update_settings(|s| s["defaultThinkingLevel"] = json!(level))?;
        }
        if previous == v {
            return Ok(None);
        }
        self.transcript
            .lock()
            .unwrap()
            .append_thinking_level_change(v)
            .map_err(err)?;
        self.emit(json!({"type":"thinking_level_changed","level":v}));
        Ok(Some(h::ThinkingLevelSelect {
            level: serde_json::from_value(json!(v)).map_err(err)?,
            previous_level: serde_json::from_value(json!(previous)).map_err(err)?,
        }))
    }
    pub async fn set_thinking_level(&self, level: &str, persist: bool) -> Result<()> {
        let event = self.change_thinking(level, persist)?;
        if let Some(mut event) = event {
            self.manual_thinking_selection();
            self.runner.notify(&mut event, &self.context()).await;
        } else if self.turn_classification.is_none() {
            self.selection.manual_thinking();
        }
        Ok(())
    }
    fn finish_classification(&self) {
        if let Some(registry) = &self.turn_classification {
            registry.finish();
        }
    }
    fn manual_thinking_selection(&self) {
        self.selection.manual_thinking();
        if let Some(dynamic) = &self.dynamic_thinking {
            dynamic.manual();
        }
        self.finish_classification();
    }
    pub async fn wait_for_idle(&self) {
        let mut rx = self.activities.subscribe();
        let _ = rx.wait_for(|n| *n == 0).await;
    }
    pub fn request_close(&self) {
        self.closing.store(true, Ordering::Release);
        self.cache_warmer.cancel();
        self.request_abort();
    }
    pub fn request_abort(&self) {
        if self.turn_classification.is_some() {
            self.abort_generation.fetch_add(1, Ordering::AcqRel);
        }
        if self.is_streaming() {
            self.aborted.store(true, Ordering::Release);
            self.retry_cancel.send_replace(());
            self.agent.abort();
        }
        self.finish_classification();
        if let Some(signal) = self.summary.lock().unwrap().as_ref() {
            signal.cancel();
        }
    }
    pub async fn abort(&self) {
        self.request_abort();
        self.wait_for_idle().await;
    }
    pub async fn shutdown(&self, reason: h::ShutdownReason, target_session_file: Option<String>) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.cache_warmer.cancel();
            self.abort().await;
            self.runner
                .notify(
                    &mut h::SessionShutdown {
                        reason,
                        target_session_file,
                    },
                    &self.context(),
                )
                .await;
            self.runner.revoke_event_bus();
            self.selection.reset();
            self.invalidated.store(true, Ordering::Release);
            self.listeners.lock().unwrap().clear();
        }
    }
}
fn defaults(map: &IndexMap<String, RegisteredTool>) -> Vec<String> {
    map.iter()
        .filter(|(_, t)| {
            matches!(
                t.metadata.exposure,
                ToolExposure::Direct | ToolExposure::ModelOnly
            ) && t.metadata.default_active != Some(false)
        })
        .map(|(k, _)| k.clone())
        .collect()
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn transcript_tools(
    transcript: &Transcript,
    default_names: impl FnOnce() -> Vec<String>,
) -> Option<Vec<String>> {
    let system: Vec<_> = transcript
        .get_branch(None)
        .into_iter()
        .filter(|e| e["type"] == "message" && e["message"]["role"] == "system")
        .map(|e| e["message"].clone())
        .collect();
    let head = prompt::current_system(&system)?;
    let mentioned: IndexSet<&str> = system
        .iter()
        .flat_map(|m| {
            ["toolsAdded", "toolsRemoved"]
                .into_iter()
                .flat_map(move |k| {
                    m[k].as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|t| t["name"].as_str())
                })
        })
        .collect();
    let recorded = head["toolsAdded"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str().map(str::to_owned));
    Some(
        recorded
            .chain(
                default_names()
                    .into_iter()
                    .filter(|n| !mentioned.contains(n.as_str())),
            )
            .collect(),
    )
}
