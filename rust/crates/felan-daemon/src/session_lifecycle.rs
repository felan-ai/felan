use crate::{
    Error, Result,
    projection::{CatalogInputs, LiveProjection, SessionView, ViewReader},
    provider::{
        EnvironmentRequest, SESSION_RUNTIME, Service, SessionCompositionRequest, SessionInputs,
    },
    registry::{Entry, Registry},
    session_services::ports,
};
use felan_engine::{AgentSession, SessionOptions};
use felan_extension::{LoadResult, config::ConfigOverride};
use felan_session::Transcript;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot};

fn unavailable(e: impl ToString) -> Error {
    Error::new("unavailable", e.to_string())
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
fn catalog(
    engine: &AgentSession,
    commands: &[Value],
    models: &[Value],
    sources: &indexmap::IndexMap<String, String>,
) -> Result<Value> {
    let mut defs = indexmap::IndexMap::new();
    for t in engine.state().context.tools {
        let d = t.declaration();
        defs.insert(
            d.name.clone(),
            json!({"name":d.name,"description":d.description,"parameters":d.parameters}),
        );
    }
    defs.insert(
        "powershell".into(),
        felan_json::parse(include_str!("session_lifecycle/powershell.json"))?,
    );
    let mut inputs = CatalogInputs {
        active: engine.active_tools(),
        commands: commands.to_vec(),
        available_models: models.to_vec(),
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
impl Registry {
    pub async fn create(self: &Arc<Self>, params: &Value) -> Result<String> {
        self.open(params, None).await
    }
    pub async fn restore(self: &Arc<Self>, id: &str) -> Result<Arc<Entry>> {
        if let Ok(e) = self.entry(id) {
            return Ok(e);
        }
        let _opening = self.opening.lock().await;
        if let Ok(e) = self.entry(id) {
            return Ok(e);
        }
        let row = self.input.store.lock().unwrap().session_metadata(id)?;
        if row.get("deletedAt").is_some() {
            return Err(Error::new("not_found", "Session was deleted."));
        }
        let path = self
            .input
            .owner
            .assert_owns_path(Path::new(row["piPath"].as_str().unwrap()))?;
        let params = json!({"cwd":row["cwd"],"sessionDir":path.parent()});
        self.open(&params, Some((id, &path))).await?;
        self.entry(id)
    }
    async fn open(
        self: &Arc<Self>,
        params: &Value,
        resume: Option<(&str, &Path)>,
    ) -> Result<String> {
        self.check()?;
        let services = self.input.providers.services().await;
        let Some(Service::SessionRuntime(provider)) = services.get(SESSION_RUNTIME) else {
            return Err(unavailable("Session runtime is unavailable."));
        };
        let owner = &self.input.owner;
        let target = owner.target();
        let dir = target.agent_dir();
        let cwd = Path::new(
            params["cwd"]
                .as_str()
                .ok_or_else(|| unavailable("Missing session cwd."))?,
        )
        .canonicalize()?;
        if !target
            .directory()
            .parent()
            .is_some_and(|root| cwd.starts_with(root))
        {
            return Err(Error::new(
                "forbidden",
                "Session cwd must be inside the isolated fixture.",
            ));
        }
        let env = provider.resolve_environment(EnvironmentRequest {
            cwd: cwd.clone(),
            agent_dir: dir.into(),
            home_dir: target.directory().into(),
            session_dir: params["sessionDir"].as_str().map(Into::into),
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
        provider.validate_configuration(&env, &packages, &[])?;
        let transcript = if let Some((id, path)) = resume {
            let t = Transcript::open(path)?;
            if t.session_id() != id || t.cwd() != cwd {
                return Err(unavailable("Restored session identity changed."));
            }
            t
        } else {
            Transcript::create(&cwd, &env.session_dir)?
        };
        let id = transcript.session_id().to_owned();
        let path = transcript
            .session_file()
            .ok_or_else(|| unavailable("Session has no transcript path."))?
            .to_owned();
        owner.assert_owns_path(&path)?;
        let comp = provider.prepare(SessionCompositionRequest {
            environment: env,
            root_id: id.clone(),
            packages,
            overrides: vec![],
            model: params.get("model").cloned(),
            thinking_level: params["thinking"].as_str().map(String::from),
        })?;
        let (scope_id, scope) = self
            .input
            .providers
            .open_session(SessionInputs {
                session_id: id.clone(),
                root_id: id.clone(),
                runtime: comp.runtime.clone(),
                models: self.input.models.clone(),
                ports: ports(&id),
                secrets: None,
                allowed_models: None,
            })
            .await?;
        let opened = async {
            let ui = crate::ui_vocabulary::UiVocabulary::new(Arc::new(crate::broker::SessionUi {
                registry: Arc::downgrade(self),
                session: id.clone(),
            }));
            let mut opts = SessionOptions::new(comp.runtime.clone(), transcript, self.input.models.clone());
            opts.settings = match std::fs::read_to_string(dir.join("settings.json")) {
                Ok(s) => felan_json::parse(&s)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
                Err(e) => return Err(e.into()),
            };
            opts.model = comp
                .model
                .as_ref()
                .and_then(|v| {
                    self.input
                        .models
                        .find(v["provider"].as_str()?, v["id"].as_str()?)
                })
                .cloned();
            opts.thinking_level = comp.thinking_level;
            opts.skill_paths = comp.skill_paths;
            opts.append_system_prompt = comp.append_system_prompt;
            if let Some(s) = params["instructions"].as_str() {
                opts.append_system_prompt.push(s.into());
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
            let actions = Arc::new(crate::session_services::OpeningActions {
                handle: opts.actions.clone(),
                registering: true.into(),
            });
            for package in &comp.packages {
                let ext = (self.extensions)(package)
                    .ok_or_else(|| unavailable(format!("Extension {package} is unavailable.")))?;
                let mut binding = opts.actions.binding(comp.runtime.clone());
                binding.ui = ui.create_extension_ui(package)?;
                binding.actions = actions.clone();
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
            let sources = opts
                .runner
                .tools()
                .into_iter()
                .map(|(n, t)| (n, t.source))
                .collect();
            let mut commands=opts.runner.commands().into_iter().map(|c|json!({"name":c.invocation_name,"description":c.command.description,"sourceInfo":{"path":format!("<inline:{}>",c.source),"scope":"temporary"}})).collect::<Vec<_>>();
            if self
                .input
                .config
                .services()
                .iter()
                .any(|r| r["use"] == "@felan-ai/felan/providers/savings")
            {
                commands.push(json!({"name":"savings","description":"Show estimated API-equivalent savings by session, extension, project and period","sourceInfo":{"path":"<inline:@felan-ai/felan/savings>","scope":"temporary"}}));
            }
            let models = self
                .input
                .models
                .get_available()
                .map(|m| json!(m))
                .collect::<Vec<_>>();
            let slot = Arc::new(OnceLock::<Weak<Entry>>::new());
            let callback = slot.clone();
            let before_request = slot.clone();
            opts.runner
                .add_group("<inline:daemon-projection>")
                .map_err(unavailable)?
                .on::<felan_extension::hooks::BeforeProviderRequest>(move |_, _| {
                    let slot = before_request.clone();
                    Box::pin(async move {
                        if let Some(entry) = slot.get().and_then(Weak::upgrade) {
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
                        }
                        Ok(None)
                    })
                })
                .map_err(unavailable)?;
            opts.context.has_ui = true;
            opts.context.status = Some(Arc::new(move |key, text| {
                let Some(entry) = callback.get().and_then(Weak::upgrade) else {
                    return Ok(());
                };
                let id = format!("status:{}", hex::encode(Sha256::digest(key)));
                let value = match text {
                    Some(t) => {
                        json!({"id":id,"kind":"status","key":key,"value":{"kind":"text","text":t},"fallback":if t.is_empty(){"Status".into()}else{String::from_utf16_lossy(&t.encode_utf16().take(1024).collect::<Vec<_>>())}})
                    }
                    None => json!({"id":id,"remove":true}),
                };
                entry
                    .projection
                    .with_state(|p, _, s| p.set_presentation(s, &value))
                    .map_err(|e| e.message)
            }));
            let engine = AgentSession::compose(opts).await.map_err(unavailable)?;
            actions.registering.store(false, Ordering::Release);
            let busy = Arc::new(AtomicBool::new(false));
            let running = busy.clone();
            let cache = Mutex::new(None::<(Vec<String>, Value)>);
            let reader: ViewReader = Arc::new(move |e| {
                let names = e.active_tools();
                let mut cache = cache.lock().unwrap();
                if cache.as_ref().is_none_or(|(n, _)| n != &names) {
                    *cache = Some((names, catalog(e, &commands, &models, &sources)?));
                }
                let mut v = SessionView::from_engine(e, cache.as_ref().unwrap().1.clone());
                v.can_settle = !running.load(Ordering::Acquire);
                Ok(v)
            });
            let view = reader(&engine)?;
            let branch = view.leaf.as_deref().unwrap_or(&id);
            if resume.is_some() {
                self.input
                    .store
                    .lock()
                    .unwrap()
                    .update_session(&id, json!({"state":"open","residency":"warm"}))?;
            } else {
                self.input.store.lock().unwrap().create_session(json!({"id":id,"root":id,"cwd":cwd,"piPath":path,"title":view.title,"state":"open","residency":"warm","run":{"state":"idle"},"draft":true,"policy":{"effective":"host-default","generation":0},"branch":branch,"observedTip":branch,"model":view.model,"thinking":view.thinking}))?;
            }
            let (projection, frames) =
                LiveProjection::bind(&id, engine.clone(), self.input.store.clone(), reader)?;
            let (barrier, mut sync) = mpsc::channel::<oneshot::Sender<()>>(8);
            let entry = Arc::new(Entry {
                run_done: tokio::sync::watch::channel(true).0,
                cancelling: false.into(),
                ui,
                engine: engine.clone(),
                projection,
                scope: scope_id,
                busy,
                attachments: Default::default(),
                barrier,
            });
            let weak = Arc::downgrade(&entry);
            let registry = Arc::downgrade(self);
            let frames = Arc::new(Mutex::new(frames));
            let events = frames.clone();
            let live = weak.clone();
            let session = id.clone();
            engine.subscribe(Arc::new(move |event| {
                let Some(e) = live.upgrade() else { return };
                if !e
                    .attachments
                    .lock()
                    .unwrap()
                    .values()
                    .any(|(_, seq)| seq.is_some())
                {
                    return;
                }
                while let Ok(Ok(frame)) = events.lock().unwrap().try_recv() {
                    e.publish(frame);
                }
                let data = crate::server::native::event(event);
                e.attachments.lock().unwrap().retain(|_, (out, seq)| {
                    let Some(n) = seq else { return true };
                    let Ok(data) = &data else {
                        out.closed.cancel();
                        return false;
                    };
                    let frame = crate::server::native::frame(&session, *n, data);
                    *n += 1;
                    out.send(&frame).is_ok()
                });
            }));
            tokio::spawn(async move {
                loop {
                    tokio::select! {biased;
                        frame=std::future::poll_fn(|cx|frames.lock().unwrap().poll_recv(cx))=>match (weak.upgrade(),frame){(Some(e),Some(Ok(frame)))=>e.publish(frame),(_,Some(Err(_)))=>{if let Some(r)=registry.upgrade(){r.fenced.store(true,Ordering::Release);}break},_=>break},
                        ack=sync.recv()=>match ack{Some(a)=>{let _=a.send(());},None=>break}
                    }
                }
            });
            slot.set(Arc::downgrade(&entry))
                .map_err(|_| unavailable("Duplicate session binding."))?;
            scope.lock().await.activate().await?;
            engine.activate().await;
            entry.projection.with_state(|p, v, s| p.refresh(v, s))?;
            entry.flush().await?;
            self.entries.lock().unwrap().insert(id.clone(), entry);
            Ok(())
        }.await;
        if let Err(e) = opened {
            self.input.providers.close_session(scope_id).await?;
            return Err(e);
        }
        Ok(id)
    }
}
