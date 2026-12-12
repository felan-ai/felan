use crate::{
    Error, Result,
    projection::{CatalogInputs, LiveProjection, SessionView, ViewReader},
    provider::{
        EnvironmentRequest, SESSION_RUNTIME, Service, SessionCompositionRequest,
        SessionEnvironment, SessionInputs, SessionRuntimeProvider,
    },
    registry::{Entry, Registry},
    session_services::{OpeningActions, ports},
};
use felan_engine::{AgentSession, SessionOptions};
use felan_extension::{
    ExtensionContext, HostActions, LoadResult, MessageOptions, config::ConfigOverride,
    hooks::CustomMessage,
};
use felan_session::Transcript;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot};

#[path = "session_directory.rs"]
mod session_directory;

fn unavailable(e: impl ToString) -> Error {
    Error::new("unavailable", e.to_string())
}

struct ProjectedActions {
    inner: Arc<OpeningActions>,
    entry: Arc<OnceLock<Weak<Entry>>>,
    restoring_ui: Option<Arc<crate::context_ui::RestoringUi>>,
}

#[async_trait::async_trait]
impl HostActions for ProjectedActions {
    fn context(&self) -> ExtensionContext {
        self.inner.context()
    }

    fn send_message(
        &self,
        message: CustomMessage,
        options: MessageOptions,
    ) -> felan_extension::Result<()> {
        if let Some(entry) = self.entry.get().and_then(Weak::upgrade) {
            entry.send_projected_message(message, options)
        } else {
            self.inner.send_message(message, options)
        }
    }

    fn get_active_tools(&self) -> felan_extension::Result<Vec<String>> {
        self.inner.get_active_tools()
    }

    fn set_active_tools(&self, tools: Vec<String>) -> felan_extension::Result<()> {
        if self
            .restoring_ui
            .as_ref()
            .is_some_and(|ui| ui.is_activating())
            && let Some(entry) = self.entry.get().and_then(Weak::upgrade)
        {
            entry
                .projection
                .with_state(|p, view, store| p.refresh_catalog(&view.catalog, store))
                .map_err(|error| error.message)?;
        }
        self.inner.set_active_tools(tools)
    }

    fn refresh_tools(&self) -> felan_extension::Result<()> {
        self.inner.refresh_tools()
    }

    async fn set_model(
        &self,
        model: felan_models::Model,
        update_default: bool,
    ) -> felan_extension::Result<bool> {
        self.inner.set_model(model, update_default).await
    }

    fn set_thinking_level(&self, level: &str, update_default: bool) -> felan_extension::Result<()> {
        self.inner.set_thinking_level(level, update_default)
    }
}

impl Entry {
    pub(crate) fn send_projected_message(
        &self,
        message: CustomMessage,
        options: MessageOptions,
    ) -> felan_extension::Result<()> {
        self.actions
            .handle
            .send_message_observed(message, options, |message, kind| {
                self.projection
                    .with_state(|p, _, _| {
                        p.observe_enqueue(message, kind, None);
                        Ok(())
                    })
                    .map_err(|error| error.message)
            })
    }
}

const BUILTINS: [&str; 8] = [
    "read",
    "bash",
    "powershell",
    "edit",
    "write",
    "grep",
    "find",
    "ls",
];
pub(crate) fn catalog(
    engine: &AgentSession,
    commands: &[Value],
    models: &[Value],
    sources: &indexmap::IndexMap<String, String>,
    disable_skill_commands: bool,
) -> Result<Value> {
    // Codemode changes descriptions in model requests, but the client catalog uses the registered descriptions.
    let mut defs = indexmap::IndexMap::new();
    for d in engine.registered_tool_declarations() {
        let def = json!({"name":d.name,"description":d.description,"parameters":d.parameters});
        defs.insert(d.name, def);
    }
    defs.insert(
        "powershell".into(),
        felan_json::parse(include_str!("session_lifecycle/powershell.json"))?,
    );
    let mut inputs = CatalogInputs {
        skills: engine.loaded_skills(),
        disable_skill_commands,
        active: engine.active_tools(),
        commands: commands.to_vec(),
        available_models: models.to_vec(),
        scoped_models: engine
            .scoped_models()
            .iter()
            .map(|m| json!(m.model))
            .collect(),
        ..Default::default()
    };
    let mut order = indexmap::IndexSet::<String>::from_iter(BUILTINS.map(String::from));
    order.extend(defs.keys().cloned());
    for name in order {
        let Some(tool) = defs.get(&name) else {
            continue;
        };
        inputs.tools.push(tool.clone());
        let source = if name == "powershell" {
            Some("builtin:powershell".into())
        } else if BUILTINS.contains(&name.as_str()) {
            Some("<inline:@felan-ai/agent-core/runtime-tools>".into())
        } else {
            sources.get(&name).map(|p| format!("<inline:{p}>"))
        };
        if let Some(source) = source {
            inputs
                .provenance
                .push(json!({"name":name,"source":"builtin","sourceId":source}));
        }
    }
    inputs.catalog(|_| true)
}
#[derive(Clone, Copy)]
pub(crate) enum OpenTarget<'a> {
    New(Option<&'a str>),
    Child(&'a Value),
    Resume {
        id: &'a str,
        path: &'a Path,
        registered: bool,
        execution_instructions: bool,
    },
    Copy {
        session: &'a str,
        path: &'a Path,
        before: Option<&'a str>,
    },
    Import(&'a crate::admission::Command),
}
enum Activation<'a> {
    New,
    Child(Cow<'a, Value>),
    Resume {
        registered: bool,
        execution_instructions: bool,
    },
    Copy(Cow<'a, str>),
    Import,
}
struct PreparedOpen<'a> {
    provider: Arc<dyn SessionRuntimeProvider>,
    env: Arc<SessionEnvironment>,
    cwd: PathBuf,
    packages: Vec<String>,
    overrides: Vec<Value>,
    transcript: Transcript,
    identity: felan_extension::services::SessionRef,
    path: PathBuf,
    activation: Activation<'a>,
    params: Cow<'a, Value>,
    execution: Option<Cow<'a, Value>>,
}
impl Registry {
    pub(crate) async fn create_with_id(
        self: &Arc<Self>,
        params: &Value,
        id: Option<&str>,
    ) -> Result<String> {
        if let Some(threads) = &self.session_threads {
            let id = match id {
                Some(id) => id.to_owned(),
                None => felan_session::Sources::session_id(&mut felan_session::SystemSources)?,
            };
            let owner = threads.reserve(&id)?;
            if owner.is_remote() {
                let registry = self.clone();
                let params = params.clone();
                return crate::session_threads::on(owner, async move {
                    registry.open(&params, OpenTarget::New(Some(&id))).await
                })
                .await;
            }
            return self.open(params, OpenTarget::New(Some(&id))).await;
        }
        self.open(params, OpenTarget::New(id)).await
    }
    pub async fn restore(self: &Arc<Self>, id: &str) -> Result<Arc<Entry>> {
        self.restore_from(id, None, false).await
    }
    pub(crate) async fn restore_execution(self: &Arc<Self>, id: &str) -> Result<Arc<Entry>> {
        self.restore_inner(id, None, false, true).await
    }

    pub(crate) async fn restore_from(
        self: &Arc<Self>,
        id: &str,
        directory: Option<&Path>,
        require_strict: bool,
    ) -> Result<Arc<Entry>> {
        self.restore_inner(id, directory, require_strict, false)
            .await
    }

    async fn restore_inner(
        self: &Arc<Self>,
        id: &str,
        directory: Option<&Path>,
        require_strict: bool,
        execution_instructions: bool,
    ) -> Result<Arc<Entry>> {
        match self.session_owner(id)? {
            Some(owner) if owner.is_remote() => {
                let registry = self.clone();
                let id = id.to_owned();
                let directory = directory.map(Path::to_owned);
                crate::session_threads::on(owner, async move {
                    registry
                        .restore_here(
                            &id,
                            directory.as_deref(),
                            require_strict,
                            execution_instructions,
                        )
                        .await
                })
                .await
            }
            _owner => {
                self.restore_here(id, directory, require_strict, execution_instructions)
                    .await
            }
        }
    }

    async fn restore_here(
        self: &Arc<Self>,
        id: &str,
        directory: Option<&Path>,
        require_strict: bool,
        execution_instructions: bool,
    ) -> Result<Arc<Entry>> {
        let _opening = self.opening.lock().await;
        self.check()?;
        if let Ok(e) = self.entry(id) {
            e.last_detached
                .store(crate::lifecycle::now(), Ordering::Release);
            return Ok(e);
        }
        let stored = self.input.store.lock().unwrap().find_session_metadata(id)?;
        let registered = stored.is_some();
        let row = if let Some(row) = stored {
            row
        } else {
            let rows = self.input.store.lock().unwrap().session_metadatas()?;
            self.legacy_rows(&rows, directory)?
                .into_iter()
                .find(|r| r["id"] == id)
                .ok_or_else(|| Error::new("not_found", "Session is not registered."))?
        };
        if row.get("deletedAt").is_some() {
            return Err(Error::new("not_found", "Session was deleted."));
        }
        if let Some(root) = row["root"].as_str().filter(|root| *root != id)
            && registered
            && self.entry(root).is_err()
        {
            // Hold the opening lock until the child is resident so eviction cannot remove its root during binding.
            let root_row = self
                .input
                .store
                .lock()
                .unwrap()
                .find_session_metadata(root)?;
            let root_row =
                root_row.ok_or_else(|| Error::new("not_found", "Session is not registered."))?;
            if root_row.get("deletedAt").is_some() {
                return Err(Error::new("not_found", "Session was deleted."));
            }
            self.restore_row(root, &root_row, true, false, false)
                .await?;
        }
        self.restore_row(id, &row, registered, require_strict, execution_instructions)
            .await
    }

    async fn restore_row(
        self: &Arc<Self>,
        id: &str,
        row: &Value,
        registered: bool,
        require_strict: bool,
        execution_instructions: bool,
    ) -> Result<Arc<Entry>> {
        let reopening = registered && row["state"] == "closed";
        if reopening {
            self.input
                .store
                .lock()
                .unwrap()
                .update_session(id, json!({"state":"open"}))?;
        }
        let opened = async {
            let owner = &self.input.owner;
            let path = owner.assert_owns_path(Path::new(row["piPath"].as_str().unwrap()))?;
            if let Some(directory) = path.parent() {
                // A remembered root is addressable before this daemon locks it.
                owner.own_root(directory)?;
            }
            if !path.try_exists()? {
                return Err(unavailable(format!(
                    "ENOENT: no such file or directory, realpath '{}'",
                    path.display()
                )));
            }
            let mut params =
                json!({"cwd":row["cwd"],"sessionDir":path.parent(),"profile":row["profile"]});
            if !registered && require_strict {
                params["requirePolicy"] = json!("acp-strict");
            }
            self.open(
                &params,
                OpenTarget::Resume {
                    id,
                    path: &path,
                    registered,
                    execution_instructions,
                },
            )
            .await
            .map_err(|error| {
                if error.code == "EACCES"
                    && nix::unistd::access(&path, nix::unistd::AccessFlags::R_OK)
                        == Err(nix::errno::Errno::EACCES)
                {
                    unavailable(format!(
                        "EACCES: permission denied, open '{}'",
                        path.display()
                    ))
                } else {
                    error
                }
            })
        }
        .await;
        if let Err(error) = opened {
            if reopening && self.check().is_ok() && self.entry(id).is_err() {
                let mut store = self.input.store.lock().unwrap();
                if store.session_metadata(id)?["state"] == "open" {
                    store.transition_session_for_safety(id, "closed")?;
                }
            }
            return Err(error);
        }
        self.entry(id)
    }
    pub(crate) async fn open(
        self: &Arc<Self>,
        params: &Value,
        source: OpenTarget<'_>,
    ) -> Result<String> {
        self.check()?;
        let services = self.input.providers.services().await;
        let Some(Service::SessionRuntime(provider)) = services.get(SESSION_RUNTIME) else {
            return Err(unavailable("Session runtime is unavailable."));
        };
        let owner = &self.input.owner;
        let target = owner.target();
        let dir = target.agent_dir();
        let requested = Path::new(
            params["cwd"]
                .as_str()
                .ok_or_else(|| unavailable("Missing session cwd."))?,
        );
        let cwd = target
            .canonical_cwd(requested)
            .map_err(|error| {
                if error.code == "invalid_target" {
                    Error::new(
                        "forbidden",
                        if target.is_trial() {
                            error.message.as_str()
                        } else {
                            "Session cwd must be inside the isolated fixture."
                        },
                    )
                } else {
                    error
                }
            })?
            .canonicalize()?;
        let home = std::env::home_dir().unwrap_or_else(|| target.directory().into());
        let mut session_dir = params["sessionDir"].as_str().map(PathBuf::from);
        if target.is_trial() {
            target.check_trial_project(&cwd)?;
            target.check_trial_data_paths()?;
            if let Some(path) = session_dir.take().or_else(|| {
                crate::network::read_settings(dir)["sessionDir"]
                    .as_str()
                    .filter(|s| !s.is_empty() && !s.contains('\0'))
                    .map(PathBuf::from)
            }) {
                let path = crate::provider::local::session_directory_path(path, &cwd, &home);
                session_dir = Some(owner.assert_owns_path(&path)?);
            }
        }
        let env = provider.resolve_environment(EnvironmentRequest {
            cwd: cwd.clone(),
            agent_dir: dir.into(),
            home_dir: home,
            session_dir,
        })?;
        for path in &env.writable_roots {
            owner.assert_owns_path(path)?;
        }
        let packages = self
            .input
            .config
            .extensions()
            .iter()
            .map(|e| e["package"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        let overrides = params["profile"]["extensionConfigOverrides"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        provider.validate_configuration(&env, &packages, &overrides)?;
        if !matches!(
            source,
            OpenTarget::Resume {
                registered: true,
                ..
            } | OpenTarget::Copy { .. }
                | OpenTarget::Child(_)
        ) {
            let dest = &env.session_dir;
            if dest == dir
                || dest.starts_with(target.runtime_directory())
                || dest.starts_with(self.input.store.lock().unwrap().directory())
                || env
                    .writable_roots
                    .iter()
                    .any(|r| r != dest && dest.starts_with(r))
                || dest.starts_with(&env.session_storage_base)
                || dest.starts_with(&env.agent_storage_root)
            {
                return Err(Error::new(
                    "forbidden",
                    "Client session directory is reserved for daemon state.",
                ));
            }
        }
        let retained = match source {
            OpenTarget::Resume {
                registered: true,
                id,
                ..
            } => Some(self.input.store.lock().unwrap().session_metadata(id)?),
            _ => None,
        };
        let lineage = match source {
            OpenTarget::Child(child) => Some(child),
            _ => retained.as_ref(),
        };
        if matches!(
            source,
            OpenTarget::New(_) | OpenTarget::Child(_) | OpenTarget::Copy { before: None, .. }
        ) {
            session_directory::prepare(owner, &env.session_dir)?;
        }
        let mut transcript = match source {
            OpenTarget::New(id) => Transcript::create_with(
                &cwd,
                &env.session_dir,
                felan_session::SessionOptions {
                    id: id.map(str::to_owned),
                    ..Default::default()
                },
                Box::new(felan_session::SystemSources),
            )?,
            OpenTarget::Child(_) => Transcript::create_with(
                &cwd,
                &env.session_dir,
                felan_session::SessionOptions {
                    id: Some(uuid::Uuid::new_v4().to_string()),
                    parent_session: None,
                },
                Box::new(felan_session::SystemSources),
            )?,
            OpenTarget::Resume { id, path, .. } => {
                let t = Transcript::open_with(
                    path,
                    Some(&env.session_dir),
                    Some(&cwd),
                    dir,
                    Box::new(felan_session::SystemSources),
                )?;
                if t.session_id() != id
                    || t.header()
                        .and_then(|h| h["cwd"].as_str())
                        .and_then(|p| target.canonical_cwd(Path::new(p)).ok())
                        .as_ref()
                        != Some(&cwd)
                {
                    return Err(unavailable("Restored session identity changed."));
                }
                t
            }
            OpenTarget::Import(cmd) => {
                let bytes = crate::session_files::prepare_import(
                    owner,
                    Path::new(params["path"].as_str().unwrap()),
                )?;
                cmd.dispatch(|| ())?;
                crate::session_files::import(owner, &env.session_dir, &cwd, &bytes)?
            }
            OpenTarget::Copy {
                path, before: None, ..
            } => Transcript::fork_from(
                path,
                &cwd,
                &env.session_dir,
                Default::default(),
                Box::new(felan_session::SystemSources),
            )?,
            OpenTarget::Copy {
                path,
                before: Some(entry),
                ..
            } => {
                let mut t = Transcript::open_with(
                    path,
                    Some(&env.session_dir),
                    Some(&cwd),
                    dir,
                    Box::new(felan_session::SystemSources),
                )?;
                let parent = t
                    .entry(entry)
                    .ok_or_else(|| unavailable("Invalid entry ID for forking"))?["parentId"]
                    .as_str()
                    .map(str::to_owned);
                if let Some(parent) = parent {
                    t.create_branched_session(&parent)?;
                } else {
                    t.new_session(felan_session::SessionOptions {
                        id: None,
                        parent_session: Some(path.to_string_lossy().into_owned()),
                    })?;
                }
                t
            }
        };
        let id = transcript.session_id().to_owned();
        let identity = felan_extension::services::SessionRef {
            id: id.clone(),
            root: lineage
                .and_then(|r| r["root"].as_str())
                .unwrap_or(&id)
                .to_owned(),
            parent: lineage
                .and_then(|r| r["parent"].as_str())
                .map(str::to_owned),
        };
        let path = transcript
            .session_file()
            .ok_or_else(|| unavailable("Session has no transcript path."))?
            .to_owned();
        owner.assert_owns_path(&path)?;
        if !path.try_exists()? {
            use std::os::unix::fs::OpenOptionsExt;
            let f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(nix::libc::O_NOFOLLOW)
                .open(&path)?;
            owner.assert_current()?;
            transcript.write_to(&f)?;
            f.sync_all()?;
            felan_store::sync_owned_directory(owner, path.parent().unwrap())?;
            transcript.set_session_file(&path)?;
        }
        let activation = match source {
            OpenTarget::New(_) => Activation::New,
            OpenTarget::Child(child) => Activation::Child(Cow::Borrowed(child)),
            OpenTarget::Resume {
                registered,
                execution_instructions,
                ..
            } => Activation::Resume {
                registered,
                execution_instructions,
            },
            OpenTarget::Copy { session, .. } => Activation::Copy(Cow::Borrowed(session)),
            OpenTarget::Import(_) => Activation::Import,
        };
        let thread = self
            .session_threads
            .as_ref()
            .map(|threads| threads.reserve(&identity.root))
            .transpose()?;
        let prepared = PreparedOpen {
            provider: provider.clone(),
            env,
            cwd,
            packages,
            overrides,
            transcript,
            identity,
            path,
            activation,
            params: Cow::Borrowed(params),
            execution: lineage
                .and_then(|row| row.get("execution"))
                .map(Cow::Borrowed),
        };
        match thread {
            Some(thread) if thread.is_remote() => {
                let registry = self.clone();
                let prepared = PreparedOpen {
                    activation: match prepared.activation {
                        Activation::Child(child) => {
                            Activation::Child(Cow::Owned(child.into_owned()))
                        }
                        Activation::Copy(source) => {
                            Activation::Copy(Cow::Owned(source.into_owned()))
                        }
                        Activation::Resume {
                            registered,
                            execution_instructions,
                        } => Activation::Resume {
                            registered,
                            execution_instructions,
                        },
                        Activation::New => Activation::New,
                        Activation::Import => Activation::Import,
                    },
                    params: Cow::Owned(prepared.params.into_owned()),
                    execution: prepared
                        .execution
                        .map(|execution| Cow::Owned(execution.into_owned())),
                    ..prepared
                };
                crate::session_threads::on(thread, async move {
                    registry.activate_session(prepared).await
                })
                .await
            }
            _owner => self.activate_session(prepared).await,
        }
    }

    async fn activate_session(self: &Arc<Self>, prepared: PreparedOpen<'_>) -> Result<String> {
        let PreparedOpen {
            provider,
            env,
            cwd,
            packages,
            overrides,
            transcript,
            identity,
            path,
            activation,
            params,
            execution,
        } = prepared;
        let source = &activation;
        let params = params.as_ref();
        let execution = execution.as_deref();
        let owner = &self.input.owner;
        let dir = owner.target().agent_dir();
        let id = identity.id.clone();
        let user_skill_dir = env.home_dir.join(".agents/skills");
        let project_skill_dir = env.cwd.join(".agents/skills");
        let comp = provider
            .prepare(SessionCompositionRequest {
                environment: env,
                root_id: identity.root.clone(),
                parent_id: identity.parent.clone(),
                packages,
                overrides: overrides.clone(),
                model: params.get("model").cloned(),
                thinking_level: params["thinking"].as_str().map(String::from),
            })
            .await?;
        let runtime = crate::process_runtime::ProcessRuntime::new(
            self,
            &id,
            &identity.root,
            comp.runtime.clone(),
        );
        let models = match comp.model_runtime {
            Some(models) => models,
            None => provider.create_model_runtime(dir)?,
        };
        let session_models = Arc::new(OnceLock::new());
        let slot = Arc::new(OnceLock::<Weak<Entry>>::new());
        let update_extension_config = crate::configuration::session_config_writer(
            Arc::downgrade(self),
            slot.clone(),
            provider.clone(),
            comp.packages.clone(),
            overrides,
        );
        let (scope_id, scope) = self
            .input
            .providers
            .open_session(SessionInputs {
                session_id: id.clone(),
                root_id: identity.root.clone(),
                runtime: runtime.clone(),
                models: models.clone(),
                session_models: session_models.clone(),
                image_models: comp.image_models,
                ports: ports(self, identity.clone(), &cwd)?,
                secrets: None,
                allowed_models: None,
                update_extension_config: Some(update_extension_config),
            })
            .await?;
        let opened = async {
            let port = Arc::new(crate::broker::SessionUi {
                registry: Arc::downgrade(self),
                entry: slot.clone(),
                session: id.clone(),
            });
            let restored = matches!(source, Activation::Resume { registered: true, .. });
            let mut opts = SessionOptions::new(runtime.clone(), transcript, models.clone());
            opts.settings = crate::configuration::read_engine_settings(&dir.join("settings.json"))?;
            let session_extension = self.session_extension
                .map(|create| create(&opts.settings)).transpose()?.flatten();
            let restoring_ui = matches!(source, Activation::Resume { .. })
                .then(|| crate::context_ui::RestoringUi::new(port.clone(), !restored && session_extension.is_none()));
            let callbacks: Arc<dyn crate::ui_vocabulary::UiCallbacks> = match &restoring_ui {
                Some(ui) => ui.clone(),
                None => port.clone(),
            };
            let ui = crate::ui_vocabulary::UiVocabulary::new(callbacks);
            let mut trusted_inline_paths = comp.trusted_inline_paths;
            if let Some(ext) = &session_extension {
                trusted_inline_paths.push(format!("<inline:{}>", ext.name()));
            }
            let approval_port = port.clone();
            opts.tool_approval = Some(felan_engine::ToolApproval {
                approval_exempt_tools: comp.approval_exempt_tools,
                trusted_inline_paths,
                request: Arc::new(move |call, args, signal| {
                    let port = approval_port.clone();
                    Box::pin(async move {
                        port.approve_tool(&call.id, &call.name, args, signal).await
                    })
                }),
            });
            let root = (identity.root != id).then(|| self.entry(&identity.root)).transpose()?;
            let execution_limits = root.as_ref().map_or_else(
                || crate::executions::Limits::from_settings(&opts.settings),
                |entry| entry.execution_limits,
            );
            opts.thinking_level = comp.thinking_level;
            opts.dynamic_thinking = comp.dynamic_thinking;
            if opts.runtime.classifier().is_some() && (identity.parent.is_none() || opts.dynamic_thinking) {
                opts.actions.enable_turn_classification(identity.parent.is_none());
            }
            opts.skill_paths = comp.skill_paths;
            use felan_engine::resources::LocalSkillScope;
            opts.skill_scopes = indexmap::IndexMap::from([
                (user_skill_dir, LocalSkillScope::User),
                (project_skill_dir, LocalSkillScope::Project),
            ]);
            let disable_skill_commands = opts.settings["enableSkillCommands"] == false;
            opts.append_system_prompt = comp.append_system_prompt;
            if let Some(s) = params["instructions"].as_str().or(params["profile"]["instructions"].as_str()) {
                opts.append_system_prompt.push(s.into());
            }
            if matches!(source, Activation::Child(_) | Activation::Resume { execution_instructions: true, .. }) {
                opts.child_instructions = execution.and_then(|v| v["request"]["appendSystemPrompt"].as_str()).filter(|s| !s.is_empty()).map(str::to_owned);
            }
            if let Activation::Child(child) = source {
                opts.initial_name = child["execution"]["request"]["description"].as_str().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "));
            }
            let overrides = comp
                .overrides
                .iter()
                .map(|v| ConfigOverride {
                    extension_id: v["extensionId"].as_str().unwrap_or_default().into(),
                    values: v["values"].as_object().cloned().unwrap_or_default(),
                    source: v["source"].as_str().unwrap_or_default().into(),
                })
                .collect::<Vec<_>>();
            let actions = Arc::new(OpeningActions {
                handle: opts.actions.clone(),
                registering: true.into(),
            });
            let projected_actions = Arc::new(ProjectedActions {
                inner: actions.clone(),
                entry: slot.clone(),
                restoring_ui: None,
            });
            let services=felan_extension::services::Services::default();
            scope.lock().await.bind_extension_services(&services)?;
            let llama_enabled = comp.llama.is_some();
            let llama_source = llama_enabled.then(crate::provider::local::llama::command_source);
            if let Some(router) = comp.llama {
                let ext = crate::provider::local::llama::LlamaExtension::new(router, slot.clone(), Arc::new(owner.clone()));
                opts.runner.load(&ext, &[], opts.actions.binding(runtime.clone())).await.map_err(unavailable)?;
            }
            let dynamic_savings = if let Some(root) = &root {
                root.dynamic_savings.clone().ok_or_else(|| unavailable("Root execution services are unavailable."))?
            } else {
                Arc::new(crate::provider::usage::DynamicThinkingReporter::new(
                    opts.runtime.clone(), identity.root.clone(), models.clone(),
                ))
            };
            if opts.dynamic_thinking {
                opts.dynamic_thinking_savings = Some(dynamic_savings.clone());
            }
            for package in &comp.packages {
                let ext = (self.extensions)(package)
                    .ok_or_else(|| unavailable(format!("Extension {package} is unavailable.")))?;
                let mut binding = opts.actions.binding(runtime.clone());
                binding.ui = ui.create_extension_ui(package)?;
                binding.services=services.clone();
                binding.automation.savings = Some(dynamic_savings.for_extension(package));
                binding.actions = projected_actions.clone();
                binding.agent_dir = dir.to_string_lossy().into_owned();
                if !matches!(
                    opts.runner
                        .load(ext.as_ref(), &overrides, binding)
                        .await
                        .map_err(unavailable)?,
                    LoadResult::Loaded
                ) {
                    return Err(unavailable(format!("Missing service for {package}.")));
                }
            }
            // The session's own extension loads after the configured ones, as in the original, so its tool is last
            // in the catalog and in a provider request.
            if let Some(ext) = session_extension {
                let mut binding = opts.actions.binding(runtime.clone());
                binding.actions = Arc::new(ProjectedActions {
                    inner: actions.clone(),
                    entry: slot.clone(),
                    restoring_ui: restoring_ui.clone(),
                });
                opts.runner.load(ext.as_ref(), &[], binding).await.map_err(unavailable)?;
            }
            if comp.packages.iter().any(|name| name == "@felan-ai/ext-claude-code")
                && let Some(ext) = self.host.get().and_then(|host| host.subscriptions.as_ref()).and_then(|port| port.session_extension())
            {
                let binding = opts.actions.binding(runtime.clone());
                opts.runner.load(ext.as_ref(), &[], binding).await.map_err(unavailable)?;
            }
            let sources = opts
                .runner
                .tools()
                .into_iter()
                .map(|(n, t)| (n, t.source))
                .collect();
            if self
                .input
                .config
                .services()
                .iter()
                .any(|r| r["use"] == "@felan-ai/felan/providers/savings")
            {
                let project = root.as_ref().map_or(cwd.as_path(), |entry| entry.runtime.cwd());
                let ext = crate::savings_command::SavingsExtension::new(identity.root.clone(), project);
                let mut binding = opts.actions.binding(runtime.clone());
                binding.ui = ui.create_extension_ui(crate::savings_command::NAME)?;
                binding.services = services.clone();
                opts.runner.load(&ext, &[], binding).await.map_err(unavailable)?;
            }
            let commands=opts.runner.commands().into_iter().map(|c|json!({"name":c.invocation_name,"description":c.command.description,"sourceInfo":{"path":if llama_enabled && c.source == crate::provider::local::llama::ID { llama_source.clone().unwrap_or_default() } else { format!("<inline:{}>",c.source) },"scope":"temporary"}})).collect::<Vec<_>>();
            let registry=Arc::new(opts.runner.model_registry(models));
            opts.model=comp.model.as_ref().and_then(|v|registry.find(v["provider"].as_str()?,v["id"].as_str()?));
            let mut available = registry.get_available().await.map_err(unavailable)?;
            if llama_enabled { crate::provider::local::llama::order_models(&mut available); }
            let models=available.iter().map(|m|json!(m)).collect::<Vec<_>>();
            session_models.set(registry.clone()).map_err(|_|unavailable("Duplicate session model binding."))?;
            let catalog_models = Arc::new(tokio::sync::watch::channel(Arc::new(models)).0);
            let before_request = slot.clone();
            let parent_entry = identity.parent.as_deref().and_then(|id| self.entry(id).ok()).map(|e| Arc::downgrade(&e));
            let first_request = AtomicBool::new(true);
            opts.runner
                .add_group("<inline:daemon-projection>")
                .map_err(unavailable)?
                .on::<felan_extension::hooks::BeforeProviderRequest>(move |_, ctx| {
                    let slot = first_request.swap(false,Ordering::AcqRel).then(||before_request.clone());
                    let parent = slot.as_ref().and(parent_entry.as_ref()).and_then(Weak::upgrade);
                    let codex = ctx.model.as_ref().is_some_and(|m| m.api == "openai-codex-responses");
                    // Codex projects at assistant start or the normal flush, not at request dispatch.
                    let entry = slot.filter(|_| !codex).and_then(|s|s.get().and_then(Weak::upgrade));
                    Box::pin(async move {
                        if let Some(parent) = parent {
                            parent.projection.with_state(|p,v,s|p.refresh(v,s)).map_err(|e|e.message)?;
                        }
                        if let Some(entry) = entry {
                            entry
                                .projection
                                .with_state(|p, v, s| {
                                    if v.entries
                                        .last()
                                        .is_some_and(|e| e["message"]["role"] == "user")
                                    {
                                        p.refresh(v, s)?;
                                    }
                                    Ok(())
                                })
                                .map_err(|e| e.message)?;
                            entry.flush().await.map_err(|e|e.message)?;
                        }
                        Ok(None)
                    })
                })
                .map_err(unavailable)?;
            opts.context.has_ui = true;
            let context_ui=Arc::new(crate::context_ui::DaemonUi::new(port,slot.clone()));
            opts.context.ui=Some(context_ui.clone());
            let engine = AgentSession::compose(opts).await.map_err(unavailable)?;
            actions.registering.store(false, Ordering::Release);
            let busy = Arc::new(AtomicBool::new(false));
            let running = busy.clone();
            let cache = Mutex::new(None::<(Vec<String>, u64, Arc<Vec<Value>>, Arc<Value>)>);
            let live_models = catalog_models.clone();
            let reader: ViewReader = Arc::new(move |e| {
                let names = e.active_tools();
                let generation = e.skill_generation();
                let mut cache = cache.lock().unwrap();
                let models = live_models.borrow();
                if cache.as_ref().is_none_or(|(n, g, m, _)| n != &names || *g != generation || !Arc::ptr_eq(m, &models)) {
                    let value = catalog(e, &commands, &models, &sources, disable_skill_commands)?;
                    *cache = Some((names, generation, models.clone(), Arc::new(value)));
                }
                let mut v = SessionView::from_engine(e, cache.as_ref().unwrap().3.clone());
                v.can_settle = !running.load(Ordering::Acquire);
                Ok(v)
            });
            let view = reader(&engine)?;
            let branch = view.leaf.as_deref().unwrap_or(&id);
            if matches!(source,Activation::Resume{registered:true,..}) {
                self.input
                    .store
                    .lock()
                    .unwrap()
                    .update_session(&id, json!({"residency":"warm"}))?;
            } else {
                let mut row = json!({"id":id,"root":identity.root});
                if let Activation::Child(child) = source {
                    row["parent"] = child["parent"].clone();
                    row["execution"] = child["execution"].clone();
                }
                let _policy = self.policy_lane.lock().unwrap();
                let mut s = self.input.store.lock().unwrap();
                let policy = match source {
                    Activation::Child(_) => s.session_metadata(&identity.root)?["policy"].clone(),
                    Activation::Copy(session) => s.session_metadata(session)?["policy"].clone(),
                    _ => json!({"effective":crate::execution_policy::initial_mode(params),"generation":0}),
                };
                let mut fields = json!({
                    "cwd":cwd,"piPath":path,"title":view.title,
                    "state":"open","residency":"warm","run":{"state":"idle"},"draft":true,
                    "policy":policy,
                    "branch":branch,"observedTip":view.entries.last().map_or_else(||json!(id),|r|r["id"].clone()),
                    "model":view.model,"thinking":view.thinking
                });
                if !matches!(source, Activation::New) {
                    fields.as_object_mut().unwrap().shift_remove("draft");
                }
                row.as_object_mut().unwrap().extend(std::mem::take(fields.as_object_mut().unwrap()));
                if params["profile"].is_object() {
                    row["profile"] = params["profile"].clone();
                }
                if let Some(text) = params["instructions"].as_str() {
                    row["profile"]["instructions"] = json!(text);
                }
                s.create_session(row)?;
            }
            let (projection, frames) =
                LiveProjection::bind(&id, engine.clone(), self.input.store.clone(), reader)?;
            projection.with_state(|p, _, _| {
                p.set_projector(self.projector.clone());
                Ok(())
            })?;
            let (barrier, mut sync) = mpsc::channel::<oneshot::Sender<()>>(8);
            let frames = Arc::new(Mutex::new(frames));
            let entry = Arc::new(Entry {
                last_detached: crate::lifecycle::now().into(),
                continuation_lane: Default::default(),
                title_lane: Default::default(),
                runtime:comp.runtime.clone(),
                process_runtime:runtime.clone(),
                shells: tokio::sync::watch::channel(Default::default()).0,
                run_done: tokio::sync::watch::channel(true).0,
                held:false.into(),
                cancelling: false.into(),
                closing: false.into(),
                ui,
                context_ui,
                services,
                engine: engine.clone(),
                execution_limits,
                dynamic_savings: Some(dynamic_savings),
                actions,
                projection,
                model_registry: registry,
                catalog_models,
                llama: llama_enabled.then(Default::default),
                scope: Some(scope_id),
                worker: None,
                busy,
                attachments: Default::default(),
                history_listeners: self.history_listeners.clone(),
                frames: frames.clone(),
                barrier,
                remote: self.remote.get().cloned(),
            });
            let weak = Arc::downgrade(&entry);
            let registry = Arc::downgrade(self);
            let live = weak.clone();
            let native_registry = registry.clone();
            let session = id.clone();
            let native = entry.attachments.native_flag();
            engine.subscribe_events(Arc::new(move |event| {
                if !native.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                let Some(e) = live.upgrade() else { return };
                if e.publish_queued().is_err() {
                    if let Some(r) = native_registry.upgrade() {
                        r.fenced.store(true, Ordering::Release);
                    }
                    return;
                }
                let data = crate::server::native::event(event);
                let mut encoded = indexmap::IndexMap::new();
                e.attachments.retain(|(out, seq)| {
                    let Some(n) = seq else { return true };
                    let Ok(data) = &data else {
                        out.closed.cancel();
                        return false;
                    };
                    let frame = encoded.entry(*n).or_insert_with(|| {
                        crate::server::output::Frame::new(&crate::server::native::frame(&session, *n, data))
                    });
                    *n += 1;
                    match frame {
                        Ok(frame) => out.send_frame(frame).is_ok(),
                        Err(_) => {
                            out.closed.cancel();
                            false
                        }
                    }
                });
            }));
            tokio::spawn(async move {
                loop {
                    tokio::select! {biased;
                        frame = std::future::poll_fn(|cx| {
                            weak.upgrade().map_or(std::task::Poll::Ready(None), |e| e.poll_frame(cx))
                        }) => match frame {
                            Some(Ok(())) => {},
                            Some(Err(_)) => {
                                if let Some(r) = registry.upgrade() {
                                    r.fenced.store(true, Ordering::Release);
                                }
                                break;
                            }
                            None => break,
                        },
                        ack=sync.recv()=>match ack{Some(a)=>{let _=a.send(());},None=>break}
                    }
                }
            });
            slot.set(Arc::downgrade(&entry))
                .map_err(|_| unavailable("Duplicate session binding."))?;
            scope.lock().await.activate().await?;
            if restored {
                // Startup services use the registry to read the session and its executions.
                self.install_entry(id.clone(), entry.clone())?;
                self.bind_execution_events(&identity, &entry);
            }
            let activated = async {
                if let Some(ui) = &restoring_ui {
                    ui.activate(engine.activate()).await?;
                } else {
                    engine.activate().await;
                }
                if let Some(allowed) = params["profile"]["allowedTools"].as_array() {
                    let available = engine.registered_tool_names();
                    let names = allowed.iter().filter_map(Value::as_str)
                        .filter(|name| available.iter().any(|tool| tool == name))
                        .map(str::to_owned).collect::<Vec<_>>();
                    engine.apply_tools(&names);
                    if engine.active_tools().len() != names.len() {
                        return Err(unavailable("Worker tool restrictions could not be installed."));
                    }
                }
                if restored && identity.parent.is_none()
                    && let Err(error) = self.refresh_processes(&id, runtime).await
                {
                    self.fenced.store(true, Ordering::Release);
                    return Err(error);
                }
                entry.projection.with_state(|p, v, s| p.refresh(v, s))?;
                entry.flush().await
            }.await;
            if let Err(error) = activated {
                if restored {
                    self.entries.lock().unwrap().shift_remove(&id);
                }
                return Err(error);
            }
            if !restored {
                self.install_entry(id.clone(), entry.clone())?;
                self.bind_execution_events(&identity, &entry);
            }
            if let Some(remote) = self.remote.get() {
                remote.resident(id.clone());
            }
            if let Some(ui) = restoring_ui {
                ui.release();
            }
            Ok(())
        }.await;
        if let Err(e) = opened {
            self.input.providers.close_session(scope_id).await?;
            return Err(e);
        }
        Ok(id)
    }
}
