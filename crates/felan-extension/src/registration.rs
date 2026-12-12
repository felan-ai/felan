use crate::{
    PendingNamespace, PendingNamespaceCompletion, Result, Runner,
    config::*,
    hooks::{CustomMessage, SessionShutdown},
    pending_namespaces::PendingNamespaces,
    runner::Handlers,
    services::*,
    ui::*,
};
use async_trait::async_trait;
use felan_agent::{
    AgentTool, AgentToolResult, CancellationToken, ReplayPolicy, ToolExecutionMode, ToolUpdate,
};
use felan_models::{Model, StreamFn, Tool};
use felan_runtime::{AgentRuntime, ExecOptions, ExecResult};
use futures::future::BoxFuture;
use indexmap::IndexMap;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
};
#[derive(Clone, Copy, Debug, Default)]
pub enum Mode {
    Tui,
    Rpc,
    Json,
    #[default]
    Print,
}
#[derive(Clone, Default)]
pub struct ExtensionContext {
    pub ui: Option<Arc<dyn ContextUi>>,
    pub session_access: Option<Arc<dyn crate::session::SessionAccess>>,
    pub model_registry: Option<Arc<crate::providers::SessionModels>>,
    pub tool_host: Option<Arc<dyn crate::tool_context::NestedTools>>,
    pub tool_call_id: Option<String>,
    pub mode: Mode,
    pub has_ui: bool,
    pub cwd: String,
    pub session_id: String,
    pub model: Option<Model>,
    pub thinking_level: Option<String>,
    pub signal: Option<CancellationToken>,
    pub status: Option<StatusSink>,
    pub get_system_prompt: Option<Arc<dyn Fn() -> Result<String> + Send + Sync>>,
}
pub type StatusSink = Arc<dyn Fn(&str, Option<&str>) -> Result<()> + Send + Sync>;
impl ExtensionContext {
    pub fn set_status(&self, id: &str, text: Option<&str>) -> Result<()> {
        if let Some(ui) = &self.ui {
            ui.present(PresentationChange::Status(id, text))
        } else if let Some(f) = &self.status {
            f(id, text)
        } else {
            Ok(())
        }
    }
}
#[async_trait]
pub trait TrustUi: Send + Sync {
    async fn select(&self, title: &str, options: Vec<String>) -> Result<Option<String>>;
    async fn confirm(&self, title: &str, message: &str) -> Result<bool>;
    async fn input(&self, title: &str, placeholder: Option<&str>) -> Result<Option<String>>;
    fn notify(&self, message: &str, level: UiStatusSeverity);
}
pub struct ProjectTrustContext {
    pub cwd: String,
    pub mode: Mode,
    pub has_ui: bool,
    pub ui: Option<Arc<dyn TrustUi>>,
}
#[derive(Clone, Copy)]
pub enum Delivery {
    Steer,
    FollowUp,
    NextTurn,
}
#[derive(Default)]
pub struct MessageOptions {
    pub trigger_turn: Option<bool>,
    pub deliver_as: Option<Delivery>,
}
#[async_trait]
pub trait HostActions: Send + Sync {
    fn context(&self) -> ExtensionContext;
    fn send_message(&self, message: CustomMessage, options: MessageOptions) -> Result<()>;
    fn get_active_tools(&self) -> Result<Vec<String>>;
    fn set_active_tools(&self, names: Vec<String>) -> Result<()>;
    fn refresh_tools(&self) -> Result<()>;
    async fn set_model(&self, model: Model, update_default: bool) -> Result<bool>;
    fn set_thinking_level(&self, level: &str, update_default: bool) -> Result<()>;
}
#[derive(Clone)]
pub struct ExtensionApi {
    pub registration: Registration,
    pub agent_dir: String,
    pub runtime: Arc<dyn AgentRuntime>,
    pub config: Arc<Config>,
    pub config_binding: ConfigBinding,
    pub services: ServiceAccess,
    pub ui: Arc<dyn ExtensionUi>,
    pub actions: Arc<dyn HostActions>,
    pub automation: crate::automation::Automation,
}
impl ExtensionApi {
    pub async fn set_model(&self, model: Model, update_default: Option<bool>) -> Result<bool> {
        let update = update_default.unwrap_or(true);
        if !update && self.automation.selection.is_none() {
            return Err(
                "Session-only model selection requires Agent Core session composition".into(),
            );
        }
        self.actions.set_model(model, update).await
    }
    pub fn set_thinking_level(&self, level: &str, update_default: Option<bool>) -> Result<()> {
        let update = update_default.unwrap_or(true);
        if !update && self.automation.selection.is_none() {
            return Err(
                "Session-only thinking selection requires Agent Core session composition".into(),
            );
        }
        self.actions.set_thinking_level(level, update)
    }

    pub async fn exec(
        &self,
        command: &str,
        args: &[String],
        mut options: ExecOptions,
    ) -> Result<ExecResult> {
        options.max_buffer.get_or_insert(256 * 1024 * 1024);
        let mut r = self
            .runtime
            .exec(command, args, &options)
            .await
            .map_err(|e| e.to_string())?;
        r.truncated.get_or_insert(false);
        Ok(r)
    }
}
pub struct Init<'a> {
    pub api: ExtensionApi,
    capabilities: &'a mut Vec<Capability>,
    source: String,
}
impl Init<'_> {
    pub fn register_capability(&mut self, id: &str, instructions: &str) -> Result<()> {
        let source = &self.source;
        if !id.split(['.', '_', '-']).all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        }) {
            return Err(format!(
                "Invalid capability id from {source}: expected lowercase letters, numbers, dots, dashes, or underscores"
            ));
        }
        let instructions = crate::js_trim(instructions);
        if instructions.is_empty() {
            return Err(format!(
                "Invalid capability instructions for {id} from {source}: expected non-blank text"
            ));
        }
        if let Some(c) = self.capabilities.iter().find(|c| c.id == id) {
            return Err(format!(
                "Duplicate capability id {id} from {source}; already registered by {}",
                c.source
            ));
        }
        self.capabilities.push(Capability {
            id: id.into(),
            instructions: instructions.into(),
            source: source.clone(),
        });
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct Capability {
    pub id: String,
    pub instructions: String,
    pub source: String,
}
pub fn format_capabilities(capabilities: &[Capability]) -> Option<String> {
    if capabilities.is_empty() {
        return None;
    }
    Some(
        std::iter::once("## Enabled capabilities".into())
            .chain(
                capabilities
                    .iter()
                    .map(|c| format!("### {}\n\n{}", c.id, crate::js_trim(&c.instructions))),
            )
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}
#[async_trait]
pub trait Extension: Send + Sync {
    fn name(&self) -> &str;
    fn config_definition(&self) -> Option<ConfigDefinition> {
        None
    }
    fn service_requirements(&self) -> Requirements {
        Requirements::default()
    }
    fn execution(
        &self,
        _config: &Config,
        _services: &ServiceAccess,
    ) -> Option<Arc<dyn ExecutionContribution>> {
        None
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()>;
}
pub trait ExecutionContribution: Send + Sync {
    fn wrap_stream_fn(&self, original: Arc<dyn StreamFn>) -> Arc<dyn StreamFn> {
        original
    }
    fn supports_native_thinking_updates(&self, _: &Model) -> bool {
        false
    }
}
pub struct Binding {
    pub runtime: Arc<dyn AgentRuntime>,
    pub agent_dir: String,
    pub services: Services,
    pub ui: Arc<dyn ExtensionUi>,
    pub actions: Arc<dyn HostActions>,
    pub automation: crate::automation::Automation,
    pub config_writer: Option<ConfigWriter>,
    pub config_activations: ConfigActivations,
}
impl Binding {
    pub fn new(runtime: Arc<dyn AgentRuntime>, actions: Arc<dyn HostActions>) -> Self {
        Self {
            agent_dir: runtime.cwd().to_string_lossy().into_owned(),
            runtime,
            actions,
            automation: Default::default(),
            services: Services::default(),
            ui: Arc::new(UnavailableUi),
            config_writer: None,
            config_activations: Default::default(),
        }
    }
}
pub enum LoadResult {
    Loaded,
    MissingService(ServiceKey),
}
#[derive(Clone)]
pub struct Registration {
    owner: Weak<Group>,
}
#[derive(Default)]
pub(crate) struct Group {
    pub(crate) providers: Mutex<crate::providers::ProviderList>,
    pub(crate) bus: Weak<crate::named_events::EventBus>,
    pending_namespaces: PendingNamespaces,
    pub path: String,
    pub handlers: Mutex<Handlers>,
    tools: Mutex<IndexMap<String, RegisteredTool>>,
    commands: Mutex<IndexMap<String, (Command, Option<ArgumentCompletions>)>>,
    shortcuts: Mutex<IndexMap<String, Shortcut>>,
    actions: Option<Arc<dyn HostActions>>,
    execution: Option<Arc<dyn ExecutionContribution>>,
}
impl Registration {
    pub(crate) fn group(&self) -> Result<Arc<Group>> {
        self.owner.upgrade().ok_or_else(||"This extension ctx is stale after session replacement or reload. Do not use a captured pi or command ctx after ctx.newSession(), ctx.fork(), ctx.switchSession(), or ctx.reload(). For newSession, fork, and switchSession, move post-replacement work into withSession and use the ctx passed to withSession. For reload, do not use the old ctx after await ctx.reload().".into())
    }
    pub fn register_pending_namespace(
        &self,
        namespace: ToolNamespace,
    ) -> Result<PendingNamespaceCompletion> {
        Ok(PendingNamespaceCompletion::register(
            &self.group()?.pending_namespaces,
            namespace,
        ))
    }
    pub fn pending_namespaces(&self) -> Result<Vec<PendingNamespace>> {
        Ok(self
            .group()?
            .pending_namespaces
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect())
    }
    pub fn register_tool(&self, tool: Arc<dyn AgentTool>, metadata: ToolMetadata) -> Result<()> {
        let g = self.group()?;
        let name = &tool.declaration().name;
        if !tool.declaration().parameters.is_object() {
            return Err(format!(
                "Tool \"{name}\" registered by extension \"{}\" must define an object parameter schema.",
                g.path
            ));
        }
        g.tools.lock().unwrap().insert(
            name.clone(),
            RegisteredTool {
                source: g.path.clone(),
                tool,
                metadata,
            },
        );
        if let Some(a) = &g.actions {
            a.refresh_tools()?;
        }
        Ok(())
    }
    pub fn register_command(&self, name: &str, command: Command) -> Result<()> {
        self.register_command_with_completions(name, command, None)
    }
    pub fn register_command_with_completions(
        &self,
        name: &str,
        command: Command,
        completions: Option<ArgumentCompletions>,
    ) -> Result<()> {
        let g = self.group()?;
        if name.is_empty() {
            return Err(format!(
                "Command registered by extension \"{}\" must have a non-empty string name. Use pi.registerCommand(\"name\", {{ description, handler }}).",
                g.path
            ));
        }
        g.commands
            .lock()
            .unwrap()
            .insert(name.into(), (command, completions));
        Ok(())
    }
    pub fn register_shortcut(&self, key: &str, shortcut: Shortcut) -> Result<()> {
        self.group()?
            .shortcuts
            .lock()
            .unwrap()
            .insert(key.into(), shortcut);
        Ok(())
    }
}
#[derive(Default, Clone)]
pub struct ToolMetadata {
    pub prompt_snippet: Option<String>,
    pub prompt_guidelines: Vec<String>,
    pub default_active: Option<bool>,
    pub exposure: ToolExposure,
    pub namespace: Option<ToolNamespace>,
    pub annotations: Option<ToolAnnotations>,
    pub reaches_tools: Option<ReachesTools>,
    pub prepare_loadout: Option<PrepareLoadout>,
}
#[derive(Clone)]
pub struct ToolNamespace {
    pub name: String,
    pub aliases: Option<Vec<String>>,
    pub description: Option<String>,
    pub instructions: Option<String>,
}
#[derive(Clone, Default)]
pub struct ToolAnnotations {
    pub read_only_hint: Option<bool>,
    pub destructive_hint: Option<bool>,
    pub idempotent_hint: Option<bool>,
    pub open_world_hint: Option<bool>,
}
pub enum Reach {
    All,
    Words(Vec<String>),
}
pub type ReachesTools = Arc<dyn Fn(&serde_json::Map<String, Value>) -> Reach + Send + Sync>;
pub struct ToolLoadout<'a> {
    pub declared: &'a [RegisteredTool],
    pub callable: &'a [RegisteredTool],
    pub registered: &'a [RegisteredTool],
}
pub struct LoadoutChanges {
    pub descriptions: Option<IndexMap<String, String>>,
    pub hidden_declarations: Option<Vec<String>>,
}
pub type PrepareLoadout = Arc<dyn Fn(&ToolLoadout<'_>) -> Option<LoadoutChanges> + Send + Sync>;
#[derive(Default, Copy, Clone)]
pub enum ToolExposure {
    #[default]
    Direct,
    ModelOnly,
    Codemode,
    Deferred,
    Hidden,
}
#[derive(Clone)]
pub struct RegisteredTool {
    pub source: String,
    pub tool: Arc<dyn AgentTool>,
    pub metadata: ToolMetadata,
}
pub type CommandHandler =
    Arc<dyn for<'a> Fn(&'a str, &'a ExtensionContext) -> BoxFuture<'a, Result<()>> + Send + Sync>;
#[derive(Clone)]
pub struct Command {
    pub description: Option<String>,
    pub handler: CommandHandler,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct CompletionItem {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}
pub type ArgumentCompletions = Arc<
    dyn for<'a> Fn(&'a str) -> BoxFuture<'a, Result<Option<Vec<CompletionItem>>>> + Send + Sync,
>;
#[derive(Clone)]
pub struct ResolvedCommand {
    pub get_argument_completions: Option<ArgumentCompletions>,
    pub name: String,
    pub invocation_name: String,
    pub source: String,
    pub command: Command,
}
pub type ShortcutHandler =
    Arc<dyn for<'a> Fn(&'a ExtensionContext) -> BoxFuture<'a, Result<()>> + Send + Sync>;
#[derive(Clone)]
pub struct Shortcut {
    pub description: Option<String>,
    pub handler: ShortcutHandler,
}
pub struct ShortcutResolution {
    pub keys: IndexMap<String, (String, Shortcut)>,
    pub warnings: Vec<(String, String)>,
}
impl Runner {
    pub fn capabilities(&self) -> &[Capability] {
        &self.capabilities
    }
    pub fn execution_contributions(&self) -> impl Iterator<Item = &dyn ExecutionContribution> {
        self.groups.iter().filter_map(|g| g.execution.as_deref())
    }
    pub fn add_group(&mut self, path: &str) -> Result<Registration> {
        self.reserve_package(path)?;
        Ok(self.insert_group(Group {
            path: path.into(),
            ..Default::default()
        }))
    }
    fn reserve_package(&mut self, name: &str) -> Result<()> {
        if !self.packages.insert(name.to_string()) {
            return Err(format!("Duplicate Felan extension package: {name}"));
        }
        Ok(())
    }
    fn insert_group(&mut self, mut g: Group) -> Registration {
        g.bus = Arc::downgrade(&self.bus);
        g.pending_namespaces = self.pending_namespaces.clone();
        let g = Arc::new(g);
        let r = Registration {
            owner: Arc::downgrade(&g),
        };
        self.groups.push(g);
        r
    }
    pub async fn load(
        &mut self,
        extension: &dyn Extension,
        overrides: &[ConfigOverride],
        binding: Binding,
    ) -> Result<LoadResult> {
        let name = extension.name();
        self.reserve_package(name)?;
        let req = extension.service_requirements();
        if let Some(key) = req.missing(&binding.services)? {
            return Ok(LoadResult::MissingService(key));
        }
        let services = req.bind(binding.services)?;
        let def = extension.config_definition().map(Arc::new);
        let config = if let Some(d) = def.as_deref() {
            let selected: Vec<_> = overrides
                .iter()
                .filter(|o| o.extension_id == d.id)
                .cloned()
                .collect();
            resolve_configs(std::slice::from_ref(d), &selected)?
                .shift_remove(&d.id)
                .unwrap()
        } else {
            Config::new()
        };
        let execution = extension.execution(&config, &services);
        let reg = self.insert_group(Group {
            path: name.into(),
            actions: Some(binding.actions.clone()),
            execution,
            ..Default::default()
        });
        let persist = binding.config_writer.is_some();
        let config_binding =
            binding
                .config_activations
                .activate(name.into(), def, binding.config_writer);
        let n = self.capabilities.len();
        let api = ExtensionApi {
            registration: reg.clone(),
            agent_dir: binding.agent_dir,
            runtime: binding.runtime,
            config: Arc::new(config),
            config_binding: config_binding.clone(),
            services,
            ui: binding.ui,
            actions: binding.actions,
            automation: binding.automation,
        };
        if let Err(err) = extension
            .register(&mut Init {
                api,
                capabilities: &mut self.capabilities,
                source: name.into(),
            })
            .await
        {
            self.bus.remove_package(name);
            self.groups.pop();
            self.capabilities.truncate(n);
            config_binding.revoke();
            return Err(err);
        }
        if persist {
            reg.on::<SessionShutdown>(move |_, _| {
                config_binding.revoke();
                Box::pin(async { Ok(None) })
            })?;
        }
        Ok(LoadResult::Loaded)
    }
    pub fn tools(&self) -> IndexMap<String, RegisteredTool> {
        let mut out = IndexMap::new();
        for g in &self.groups {
            for (n, t) in &*g.tools.lock().unwrap() {
                out.entry(n.clone()).or_insert_with(|| t.clone());
            }
        }
        out
    }
    pub fn commands(&self) -> Vec<ResolvedCommand> {
        let mut counts = HashMap::<String, usize>::new();
        let mut out = vec![];
        for g in &self.groups {
            for (n, (c, completions)) in &*g.commands.lock().unwrap() {
                *counts.entry(n.clone()).or_default() += 1;
                out.push(ResolvedCommand {
                    name: n.clone(),
                    invocation_name: n.clone(),
                    source: g.path.clone(),
                    command: c.clone(),
                    get_argument_completions: completions.clone(),
                });
            }
        }
        let mut seen = HashMap::<String, usize>::new();
        let mut taken = HashSet::new();
        for c in &mut out {
            let n = &c.name;
            let i = seen.entry(n.clone()).or_default();
            *i += 1;
            let mut suffix = *i;
            if counts[n] > 1 {
                c.invocation_name = format!("{n}:{suffix}");
            }
            while !taken.insert(c.invocation_name.clone()) {
                suffix += 1;
                c.invocation_name = format!("{n}:{suffix}");
            }
        }
        out
    }
    pub fn shortcuts(&self, builtins: &IndexMap<String, Vec<String>>) -> ShortcutResolution {
        const RESERVED: &[&str] = &[
            "app.interrupt",
            "app.clear",
            "app.exit",
            "app.suspend",
            "app.thinking.cycle",
            "app.model.cycleForward",
            "app.model.cycleBackward",
            "app.model.select",
            "app.tools.expand",
            "app.thinking.toggle",
            "app.editor.external",
            "app.message.copy",
            "app.message.followUp",
            "tui.input.submit",
            "tui.select.confirm",
            "tui.select.cancel",
            "tui.input.copy",
            "tui.editor.deleteToLineEnd",
        ];
        let mut system = HashMap::new();
        for (action, keys) in builtins {
            let restricted = RESERVED.contains(&action.as_str());
            for k in keys {
                let entry = system.entry(k.to_lowercase()).or_insert((false, action));
                if !entry.0 || restricted {
                    *entry = (restricted, action);
                }
            }
        }
        let mut out = ShortcutResolution {
            keys: IndexMap::new(),
            warnings: vec![],
        };
        for g in &self.groups {
            for (k, v) in &*g.shortcuts.lock().unwrap() {
                let key = k.to_lowercase();
                let path = &g.path;
                let mut warn = |s| out.warnings.push((path.clone(), s));
                if let Some((restricted, action)) = system.get(&key) {
                    if *restricted {
                        warn(format!(
                            "Extension shortcut '{k}' from {path} conflicts with built-in shortcut. Skipping."
                        ));
                        continue;
                    }
                    warn(format!(
                        "Extension shortcut conflict: '{k}' is built-in shortcut for {action} and {path}. Using {path}."
                    ));
                }
                if let Some((prev, _)) = out.keys.insert(key, (path.clone(), v.clone())) {
                    warn(format!(
                        "Extension shortcut conflict: '{k}' registered by both {prev} and {path}. Using {path}."
                    ));
                }
            }
        }
        out
    }
}
pub type ToolExecutor = Arc<
    dyn for<'a> Fn(
            &'a str,
            Value,
            &'a CancellationToken,
            &'a ToolUpdate<'a>,
            ExtensionContext,
        ) -> BoxFuture<'a, Result<AgentToolResult>>
        + Send
        + Sync,
>;
pub type PrepareArguments = Arc<dyn Fn(Value) -> Result<Value> + Send + Sync>;
pub struct ExtensionTool {
    pub declaration: Tool,
    pub label: String,
    pub mode: Option<ToolExecutionMode>,
    pub replay: Option<ReplayPolicy>,
    pub output_schema: Option<Value>,
    pub prepare: Option<PrepareArguments>,
    pub execute: ToolExecutor,
    pub host: Arc<dyn HostActions>,
}
#[async_trait]
impl AgentTool for ExtensionTool {
    fn declaration(&self) -> &Tool {
        &self.declaration
    }
    fn label(&self) -> &str {
        &self.label
    }
    fn execution_mode(&self) -> Option<ToolExecutionMode> {
        self.mode
    }
    fn replay(&self) -> Option<ReplayPolicy> {
        self.replay
    }
    fn output_schema(&self) -> Option<&Value> {
        self.output_schema.as_ref()
    }
    fn prepare_arguments(&self, v: Value) -> Result<Value> {
        match &self.prepare {
            Some(f) => f(v),
            None => Ok(v),
        }
    }
    async fn execute(
        &self,
        id: &str,
        args: Value,
        signal: &CancellationToken,
        update: &ToolUpdate<'_>,
    ) -> Result<AgentToolResult> {
        let mut ctx = self.host.context();
        ctx.signal = Some(signal.clone());
        ctx.tool_call_id = Some(id.to_owned());
        (self.execute)(id, args, signal, update, ctx).await
    }
}
