pub type SessionExtensionFactory =
    fn(&serde_json::Value) -> crate::Result<Option<Box<dyn felan_extension::Extension>>>;

#[cfg(unix)]
pub(crate) mod native;
#[cfg(unix)]
pub(crate) mod output;
#[cfg(unix)]
mod local {
    use crate::{
        Result,
        admission::{Handler, OrderedAdmission, Outcome, Route},
        commands::{OPERATIONS, accepted, reject},
        host_config::DAEMON_VERSION,
        ipc::LocalConnection,
        lifecycle::{Activity, DaemonWork, HostLifecycle, RegistryInputs},
        provider::{HostServices, ServicePort},
        registry::{Extensions, Registry, Sender},
        server::output::Reply,
        workers::Maintenance,
    };
    use async_trait::async_trait;
    use felan_models::CancellationToken;
    use felan_protocol::{JsonLineDecoder, limits, wire};
    use futures::{StreamExt, stream::FuturesUnordered};
    use serde_json::{Value, json};
    use std::{
        collections::HashMap,
        sync::{
            Arc, Mutex, OnceLock,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    use tokio::{io::AsyncReadExt, sync::oneshot};

    pub struct SessionServer {
        sealed: AtomicBool,
        interruptions: Mutex<Vec<(String, String)>>,
        schedule: super::output::Schedule,
        extensions: Extensions,
        session_extension: Option<super::SessionExtensionFactory>,
        projector: Option<Arc<crate::projection::Projector>>,
        process_adapter: Option<Arc<dyn crate::processes::DetachedProcessAdapter>>,
        registry: OnceLock<Arc<Registry>>,
        maintenance: Arc<Maintenance>,
        remote_secrets: Option<Arc<dyn crate::provider::SecretStorage>>,
        remote_http: Option<Arc<crate::network::HttpSettings>>,
    }
    impl SessionServer {
        pub fn new(extensions: Extensions) -> Self {
            Self {
                sealed: false.into(),
                interruptions: Default::default(),
                schedule: super::output::Schedule::new(),
                extensions,
                session_extension: None,
                projector: None,
                process_adapter: None,
                registry: Default::default(),
                maintenance: Arc::default(),
                remote_secrets: None,
                remote_http: None,
            }
        }
        pub fn with_session_extension(mut self, create: super::SessionExtensionFactory) -> Self {
            self.session_extension = Some(create);
            self
        }
        pub fn with_message_projector(
            mut self,
            projector: Arc<crate::projection::Projector>,
        ) -> Self {
            self.projector = Some(projector);
            self
        }
        pub fn with_remote_secrets(
            mut self,
            secrets: Arc<dyn crate::provider::SecretStorage>,
        ) -> Self {
            self.remote_secrets = Some(secrets);
            self
        }
        pub fn with_remote_http(mut self, http: Arc<crate::network::HttpSettings>) -> Self {
            self.remote_http = Some(http);
            self
        }
        pub(super) fn reg(&self) -> &Arc<Registry> {
            self.registry
                .get()
                .expect("Registry is initialized before serving connections.")
        }
        pub fn with_detached_process_adapter(
            mut self,
            adapter: Arc<dyn crate::processes::DetachedProcessAdapter>,
        ) -> Self {
            self.process_adapter = Some(adapter);
            self
        }
    }
    #[derive(Clone)]
    struct Client {
        id: String,
        kind: Option<String>,
        native: bool,
        ui_actions: bool,
        header: Option<Value>,
        response_queued: bool,
        kinds: Vec<&'static str>,
        attachments: HashMap<String, String>,
        out: Sender,
    }
    fn lifecycle_detail(result: &mut Value, lc: &HostLifecycle) {
        if let Some(b) = lc.blocked() {
            result["blocked"] = b;
        }
        if let Some(h) = lc.held() {
            result["held"] = h;
        }
        result["stopModes"] = json!(lc.modes());
        if lc.holds_runs() {
            result["holdsRuns"] = true.into();
        }
    }
    impl Registry {
        fn setup(&self) -> Option<&Arc<dyn ServicePort>> {
            self.host.get()?.setup.as_ref()
        }
        fn subscriptions(&self) -> Option<&Arc<dyn ServicePort>> {
            self.host.get()?.subscriptions.as_ref()
        }
        fn host_handler(self: &Arc<Self>, client: &Client) -> Handler {
            let registry = self.clone();
            let client_id = client.id.clone();
            let signal = client.out.closed.clone();
            let kinds = client.kinds.clone();
            let sessions = client.attachments.clone();
            Box::new(move |cmd| {
                Box::pin(async move {
                    registry.check()?;
                    let request = &cmd.request;
                    let params = &request["params"];
                    if request["op"] == "host.open_interaction" {
                        if signal.is_cancelled() {
                            return Err(reject("unavailable").into());
                        }
                        return registry
                            .open_interaction(
                                params["interactionId"].as_str().unwrap_or_default(),
                                &client_id,
                                &sessions,
                                &kinds,
                            )
                            .map(|()| Outcome::ready(accepted(request, json!({}))))
                            .map_err(Into::into);
                    }
                    let setup = registry
                        .setup()
                        .ok_or_else(|| reject("unavailable"))?
                        .clone();
                    if request["op"] == "host.setup.start" {
                        setup
                            .call("validateStart", params.clone(), signal.clone())
                            .await?;
                        let value = cmd
                            .dispatch(|| {
                                setup.call(
                                    "start",
                                    json!({"request":params,"client":client_id}),
                                    signal,
                                )
                            })?
                            .await?;
                        return Ok(Outcome::ready(accepted(request, value)));
                    }
                    let mut params = params.clone();
                    params["client"] = client_id.into();
                    setup
                        .call("prepareOpenLink", params.clone(), signal.clone())
                        .await?;
                    let reply = accepted(request, json!({}));
                    cmd.dispatch(|| ())?;
                    Ok(Outcome::pending(async move {
                        setup.call("openLink", params, signal).await?;
                        Ok(reply)
                    }))
                })
            })
        }
        async fn attach(self: &Arc<Self>, req: &Value, client: &mut Client) -> Result<Value> {
            let sid = req["session"].as_str().unwrap_or_default();
            let params = &req["params"];
            let require_strict = params["requirePolicy"] == "acp-strict";
            let e = self
                .restore_from(
                    sid,
                    params["sessionDir"].as_str().map(std::path::Path::new),
                    require_strict,
                )
                .await?;
            let _policy = self.policy_lane.lock().unwrap();
            if client.out.closed.is_cancelled() {
                return Err(reject("unavailable"));
            }
            let root = self.input.store.lock().unwrap().session_metadata(sid)?["root"]
                .as_str()
                .ok_or_else(|| reject("invalid_request"))?
                .to_owned();
            if require_strict {
                self.set_tree_policy(&root, "acp-strict")?;
            }
            // Nothing may await from here to the insertion of the attachment. A frame published in
            // between would be in neither the snapshot nor this client's stream.
            let snapshot = e.projection.with_state(|p, v, s| {
                let pending = s
                    .interactions_for_session(sid)?
                    .into_iter()
                    .filter(|i| matches!(i["state"].as_str(), Some("waiting" | "deferred")))
                    .map(|i| (*i).clone())
                    .collect::<Vec<_>>();
                let children = s.child_session_metadatas(sid)?.into_iter().filter(|row| row.get("deletedAt").is_none()).map(|r| json!({"session":r["id"],"parent":sid,"root":r["root"],"title":r["title"],"state":r["state"],"run":r["run"]})).collect::<Vec<_>>();
                p.snapshot(
                    v,
                    s,
                    &json!({"children":children,"processes":self.processes.views(&s.resources(s.session_metadata(sid)?["root"].as_str())?),"interactions":pending}),
                )
            })?;
            // The snapshot covers every frame queued so far, so those go to the earlier attachments only.
            if let Err(error) = e.publish_queued() {
                self.fenced.store(true, Ordering::Release);
                return Err(error);
            }
            let id = uuid::Uuid::new_v4().to_string();
            let replaced = client.attachments.insert(sid.into(), id.clone());
            if let Some(old) = &replaced {
                self.broker.detached(old);
            }
            let seq = if client.native {
                client.header = e
                    .engine
                    .read_transcript(|t| t.header().map(|h| super::native::frame(sid, 0, h)));
                Some(u64::from(client.header.is_some()))
            } else {
                None
            };
            e.attachments
                .attach(id.clone(), client.out.clone(), seq, replaced.as_deref());
            let acp =
                (client.kind.as_deref() == Some("acp")).then(|| crate::broker::AcpAttachment {
                    root,
                    session: sid.into(),
                });
            self.broker.attached(id.clone(), client.kinds.clone(), acp);
            self.clients_changed(&mut self.input.store.lock().unwrap())?;
            Ok(accepted(
                req,
                json!({"attachmentId":id,"snapshot":snapshot}),
            ))
        }
        async fn session_query(&self, req: &Value) -> Result<Value> {
            let result = match req["op"].as_str().unwrap() {
                "processes.list" | "processes.read" => self.process_query(req).await?,
                "executions.list" | "executions.read" => self.execution_query(req)?,
                "config.get" => self.configuration(req).await?,
                "session.tree" => self.tree(req)?,
                "session.history" => self.history(req)?,
                _ => return Err(reject("unavailable")),
            };
            Ok(accepted(req, result))
        }

        fn detach_session(&self, sid: &str, id: &str) -> Result<bool> {
            let last = self.entry(sid).is_ok_and(|e| e.detach(id));
            self.detached(id)?;
            Ok(last)
        }

        async fn detach_on_owner(self: &Arc<Self>, sid: &str, id: &str) -> Result<bool> {
            if let Some(owner) = self.session_owner(sid)? {
                let registry = self.clone();
                let sid = sid.to_owned();
                let id = id.to_owned();
                return crate::session_threads::on(owner, async move {
                    registry.detach_session(&sid, &id)
                })
                .await;
            }
            self.detach_session(sid, id)
        }

        async fn receive(
            self: &Arc<Self>,
            raw: &Value,
            client: &mut Client,
            lc: &HostLifecycle,
            admission: &OrderedAdmission,
            gate: oneshot::Receiver<()>,
            done: &mut Option<oneshot::Sender<()>>,
        ) -> Result<Value> {
            self.input.owner.assert_current()?;
            let owner = &self.input.owner;
            let ident = owner.identity();
            let check = |v: &Value| {
                owner
                    .target()
                    .assert_identity(&serde_json::from_value(v.clone())?, ident)
            };
            if raw.get("control").is_some() {
                let req = wire::parse_control_request(raw)?;
                check(&req["params"]["expected"])?;
                let result = if req["op"] == "host.status" {
                    None
                } else {
                    let command =
                        json!({"v":1,"id":req["id"],"op":req["op"],"params":req["params"]});
                    let outcome = async {
                        admission
                            .submit(&command, &self.principal(), Some(lc.handler()), None)?
                            .await
                    }
                    .await;
                    Some(outcome.unwrap_or_else(|e| {
                        crate::admission::failure(req["id"].as_str().unwrap(), &e)
                    }))
                };
                let mut frame = json!({"control":1,"re":req["id"],"identity":ident,"daemonVersion":DAEMON_VERSION,"supportedProtocol":1,"state":lc.state()});
                lifecycle_detail(&mut frame, lc);
                frame["outcome"] = "accepted".into();
                if let Some(result) = result.filter(|r| r["outcome"] != "accepted") {
                    frame["outcome"] = "rejected".into();
                    frame["error"] = result["error"].clone();
                }
                return Ok(frame);
            }
            if !matches!(
                raw["op"].as_str(),
                Some("host.status" | "host.logs" | "host.stop" | "host.restart")
            ) {
                self.check()?;
            }
            if raw["op"] == "hello" && (raw["v"] != 1 || raw["params"]["protocol"] != 1) {
                felan_protocol::parse_named("BootstrapHelloSchema", raw)?;
                return Ok(
                    json!({"control":1,"re":raw["id"],"identity":ident,"daemonVersion":DAEMON_VERSION,"supportedProtocol":1,"state":"ready","outcome":"mismatch"}),
                );
            }
            let req = wire::parse_client_envelope(raw)?;
            let op = req["op"].as_str().unwrap();
            let params = &req["params"];
            let sid = req["session"].as_str().unwrap_or_default();
            let principal = self.principal();
            let composition = &self.input.providers.plan.composition;
            if op == "hello" {
                if client.kind.is_some() {
                    return Err(reject("invalid_request"));
                }
                if params["target"] != owner.target().protocol_target() {
                    return Err(reject("target_mismatch"));
                }
                client.kind = params["kind"].as_str().map(String::from);
                let kinds: Vec<_> = [
                    "select",
                    "confirm",
                    "input",
                    "editor",
                    "tool_approval",
                    "dependency",
                    "form",
                ]
                .into_iter()
                .filter(|k| {
                    params["interactionKinds"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == k))
                })
                .collect();
                client.kinds = kinds.clone();
                let caps: Vec<_> = felan_protocol::UI_CAPABILITIES
                    .iter()
                    .copied()
                    .filter(|c| {
                        params["capabilities"]
                            .as_array()
                            .is_some_and(|a| a.iter().any(|v| v == c))
                    })
                    .collect();
                client.native = caps.contains(&"native.events");
                client.ui_actions = caps.contains(&"ui.action");
                let operations: Vec<_> = OPERATIONS
                    .iter()
                    .copied()
                    .filter(|op| match *op {
                        "ui.action" => client.ui_actions,
                        "session.remote" | "remote.status" | "remote.configure" => {
                            self.remote.get().is_some()
                        }
                        "host.subscriptions" => self.subscriptions().is_some(),
                        op if op.starts_with("host.voice.") => {
                            self.host.get().is_some_and(|h| h.voice.is_some())
                        }
                        op if op.starts_with("host.setup.") => self.setup().is_some(),
                        _ => true,
                    })
                    .collect();
                return Ok(accepted(
                    &req,
                    json!({"attachmentId":client.id,"principal":principal,"daemonVersion":DAEMON_VERSION,"protocol":1,"identity":ident,"composition":composition,"operations":operations,"interactionKinds":kinds,"capabilities":caps}),
                ));
            }
            if client.kind.is_none() {
                return Err(reject("forbidden"));
            }
            if op == "ui.action" && !client.ui_actions {
                return Err(reject("unavailable"));
            }
            let retained = felan_protocol::operation_definition(op)
                .is_some_and(|d| d.storage == "durable")
                && self
                    .input
                    .store
                    .lock()
                    .unwrap()
                    .request(req["id"].as_str().unwrap())?
                    .is_some();
            if self.draining.load(Ordering::Acquire)
                && !retained
                && !matches!(
                    op,
                    "host.status"
                        | "remote.status"
                        | "host.logs"
                        | "host.stop"
                        | "host.restart"
                        | "cancel"
                        | "executions.cancel"
                        | "close"
                        | "detach"
                        | "interaction.answer"
                        | "host.setup.read"
                        | "host.setup.cancel"
                )
            {
                return Err(lc.blocked_work_error().unwrap_or_else(|| reject("busy")));
            }
            match op {
                "host.status" => {
                    let rows = self.input.store.lock().unwrap().session_metadatas()?;
                    let residents = self.residents();
                    let sessions = rows
                        .iter()
                        .filter(|row| row["state"] == "open" && row["draft"] != true)
                        .count();
                    let runs = residents
                        .iter()
                        .filter(|(_, e)| e.busy.load(Ordering::Acquire))
                        .count();
                    let attachments = residents
                        .iter()
                        .map(|(_, e)| e.attachments.clients().len())
                        .sum::<usize>();
                    let processes = self.processes.live_count();
                    let (_, interactions) = self.question_counts()?;
                    let providers = usize::from(self.input.providers.busy().await);
                    let mut result = json!({"state":lc.state(),"identity":ident,"daemonVersion":DAEMON_VERSION,"protocol":1});
                    lifecycle_detail(&mut result, lc);
                    result["composition"] = json!(composition);
                    result["active"] = json!({"sessions":sessions,"runs":runs,"work":runs+processes+providers+interactions,"attachments":attachments,"workByKind":{"sessions":runs,"processes":processes,"interactions":interactions,"providers":providers}});
                    let mut needs = Vec::new();
                    let ready = self
                        .host_models()
                        .available_models(None)
                        .await
                        .is_ok_and(|models| !models.is_empty())
                        || self.setup_model_ready().await;
                    if !ready {
                        needs.push(json!({"code":"provider","message":"Configure a local model provider. A Felan account is not required."}));
                    }
                    if let Some(remote) = self.remote.get()
                        && let Ok(status) = remote.status().await
                        && status["state"] == "stopped"
                    {
                        let message = status["message"]
                            .as_str()
                            .unwrap_or("Publishing stopped. Run /remote login to retry.");
                        needs.push(json!({"code":"remote","message":message}));
                    }
                    result["setupNeeds"] = json!(needs);
                    Ok(accepted(&req, result))
                }
                "remote.status" | "remote.configure" => {
                    let remote = self.remote.get().ok_or_else(|| reject("unavailable"))?;
                    let result = if op == "remote.status" {
                        remote.status().await?
                    } else {
                        remote.configure(params.clone()).await?
                    };
                    Ok(accepted(&req, result))
                }
                "host.logs" => Ok(accepted(
                    &req,
                    crate::operational_log::page(&mut self.input.logs.lock().unwrap(), params)?,
                )),
                "host.setup.catalog" | "host.setup.status" | "host.setup.read"
                | "host.setup.cancel" | "host.setup.answer" => {
                    let setup = self.setup().ok_or_else(|| reject("unavailable"))?;
                    let mut params = params.clone();
                    params["client"] = client.id.clone().into();
                    let method = op.trim_start_matches("host.setup.");
                    let result = setup
                        .call(method, params, client.out.closed.clone())
                        .await?;
                    Ok(accepted(&req, result))
                }
                "host.voice.models" | "host.voice.connect" | "host.voice.route" => {
                    let voice = self
                        .host
                        .get()
                        .and_then(|host| host.voice.as_ref())
                        .ok_or_else(|| reject("unavailable"))?;
                    let signal = client.out.closed.clone();
                    let result: Result<Value> = async {
                        let result = match op {
                            "host.voice.models" => {
                                serde_json::to_value(voice.models(&signal).await?)?
                            }
                            "host.voice.connect" => serde_json::to_value(
                                voice
                                    .connect(&serde_json::from_value(params.clone())?, &signal)
                                    .await?,
                            )?,
                            _ => serde_json::to_value(
                                voice
                                    .route(&serde_json::from_value(params.clone())?, &signal)
                                    .await?,
                            )?,
                        };
                        Ok(wire::parse_operation_result(op, &result)?)
                    }
                    .await;
                    Ok(match result {
                        Ok(value) => accepted(&req, value),
                        Err(error) => crate::admission::failure(
                            req["id"].as_str().unwrap(),
                            &crate::Error::new("unavailable", error.message),
                        ),
                    })
                }
                "host.subscriptions" => {
                    let port = self.subscriptions().ok_or_else(|| reject("unavailable"))?;
                    let result = port
                        .call("read", params.clone(), client.out.closed.clone())
                        .await?;
                    Ok(accepted(&req, result))
                }
                "host.setup.start" | "host.setup.open_link" | "host.open_interaction" => {
                    admission
                        .submit(&req, &principal, Some(self.host_handler(client)), None)?
                        .await
                }
                "host.stop" | "host.restart" => {
                    admission
                        .submit(&req, &principal, Some(lc.handler()), None)?
                        .await
                }
                "attach" => {
                    check(&params["expected"])?;
                    if let Some(owner) = self.session_owner(sid)? {
                        let r = self.clone();
                        let mut state = client.clone();
                        let done = done.take();
                        let (state, result) = crate::session_threads::on(owner, async move {
                            let result = r.attach(&req, &mut state).await;
                            let reply = Reply {
                                out: state.out.clone(),
                                done: None,
                                flush: false,
                            };
                            reply.send(req["id"].as_str().unwrap(), &result).await;
                            state.response_queued = true;
                            if let Some(header) = state.header.take()
                                && state.out.send(&header).is_err()
                            {
                                state.out.closed.cancel();
                            }
                            if !state.out.closed.is_cancelled()
                                && let Some(done) = done
                            {
                                let _ = done.send(());
                            }
                            Ok((state, result))
                        })
                        .await?;
                        *client = state;
                        result
                    } else {
                        self.attach(&req, client).await
                    }
                }
                "detach" => {
                    let Some(id) = client.attachments.get(sid) else {
                        return Err(reject("forbidden"));
                    };
                    if &params["attachmentId"] != id {
                        return Err(reject("forbidden"));
                    }
                    let owner = self.session_owner(sid)?;
                    let last = if let Some(owner) = &owner {
                        let registry = self.clone();
                        let sid = sid.to_owned();
                        let id = id.to_owned();
                        owner
                            .runtime()
                            .spawn(async move { registry.detach_session(&sid, &id) })
                            .await
                            .map_err(crate::session_threads::stopped)??
                    } else {
                        self.detach_session(sid, id)?
                    };
                    client.attachments.remove(sid);
                    // The detach itself has succeeded, so a failed eviction does not fail the request.
                    if last && let Err(error) = self.evict_excess_detached().await {
                        self.fenced.store(true, Ordering::Release);
                        eprintln!("Detached session eviction failed: {error}");
                    }
                    let result = Ok(accepted(&req, json!({})));
                    if let Some(owner) = owner {
                        let reply = Reply {
                            out: client.out.clone(),
                            done: done.take(),
                            flush: false,
                        };
                        client.response_queued = true;
                        let id = req["id"].as_str().unwrap().to_owned();
                        return crate::session_threads::on(owner, async move {
                            reply.send(&id, &result).await;
                            result
                        })
                        .await;
                    }
                    result
                }
                _ => {
                    if !retained
                        && !sid.is_empty()
                        && op != "session.delete"
                        && self
                            .input
                            .store
                            .lock()
                            .unwrap()
                            .find_session_metadata(sid)?
                            .is_some_and(|r| r.get("deletedAt").is_some())
                    {
                        return Err(reject("not_found"));
                    }
                    if !retained
                        && !sid.is_empty()
                        && !matches!(op, "session.delete" | "session.reload")
                        && !client.attachments.contains_key(sid)
                    {
                        return Err(reject("forbidden"));
                    }
                    if op == "sessions.list" {
                        return Ok(accepted(&req, self.list(params)?));
                    }
                    if matches!(
                        op,
                        "processes.list"
                            | "processes.read"
                            | "executions.list"
                            | "executions.read"
                            | "config.get"
                            | "session.tree"
                            | "session.history"
                    ) {
                        if let Some(owner) = self.session_owner(sid)? {
                            let registry = self.clone();
                            let reply = Reply {
                                out: client.out.clone(),
                                done: done.take(),
                                flush: false,
                            };
                            client.response_queued = true;
                            return crate::session_threads::on(owner, async move {
                                let result = registry.session_query(&req).await;
                                reply.send(req["id"].as_str().unwrap(), &result).await;
                                result
                            })
                            .await;
                        }
                        return self.session_query(&req).await;
                    }
                    if felan_protocol::operation_definition(op)
                        .is_none_or(|d| d.storage != "durable")
                    {
                        return Err(reject("unavailable"));
                    }
                    let origin = json!({"kind":client.kind,"attachment":client.attachments.get(sid).unwrap_or(&client.id)});
                    let new_session = if self.session_threads.is_some() && op == "sessions.create" {
                        Some(felan_session::Sources::session_id(
                            &mut felan_session::SystemSources,
                        )?)
                    } else {
                        None
                    };
                    let owner = self.session_owner(new_session.as_deref().unwrap_or(sid))?;
                    let handler = OPERATIONS.contains(&op).then(|| {
                        self.session_handler(
                            origin,
                            client.id.clone(),
                            client.kinds.clone(),
                            client.out.closed.clone(),
                            gate,
                            None,
                            new_session,
                        )
                    });
                    if let Some(owner) = owner {
                        let route = Route {
                            owner,
                            reply: Some(Reply {
                                out: client.out.clone(),
                                done: done.take(),
                                flush: op == "session.entry.label",
                            }),
                        };
                        let pending = admission.submit_on(&req, &principal, handler, route)?;
                        client.response_queued = true;
                        pending.await
                    } else {
                        admission.submit(&req, &principal, handler, None)?.await
                    }
                }
            }
        }
    }
    #[async_trait]
    impl DaemonWork for SessionServer {
        fn maintenance(&self) -> Arc<dyn ServicePort> {
            self.maintenance.clone()
        }
        async fn create_registry_and_broker(&self, i: RegistryInputs) -> Result<()> {
            let mut registry = Registry::new(
                i,
                self.extensions.clone(),
                self.projector.clone(),
                self.process_adapter.clone(),
            )?;
            registry.session_extension = self.session_extension;
            let registry = Arc::new(registry);
            registry.recover_host_questions()?;
            self.maintenance.bind(&registry);
            self.registry.set(registry).map_err(|_| reject("busy"))
        }
        async fn bind_host_services(&self, host: HostServices) -> Result<()> {
            if let Some(subscriptions) = &host.subscriptions {
                subscriptions
                    .activate_host(host.request.runtime.clone())
                    .await;
            }
            let registry = self.reg();
            if let Some(setup) = &host.setup {
                let weak = Arc::downgrade(registry);
                setup.bind_model_availability(Arc::new(move |signal| {
                    let weak = weak.clone();
                    Box::pin(async move {
                        let registry = weak.upgrade().ok_or_else(|| reject("unavailable"))?;
                        registry.refresh_model_availability(signal).await
                    })
                }));
                let weak = Arc::downgrade(registry);
                setup.bind_dependency_approval(Arc::new(move |request, signal| {
                    let weak = weak.clone();
                    Box::pin(
                        async move { weak.upgrade()?.approve_dependency(request, signal).await },
                    )
                }));
                let _ = registry
                    .input
                    .providers
                    .maintenance
                    .model_setup
                    .set(setup.clone());
            }
            registry.host.set(host).map_err(|_| reject("busy"))
        }
        async fn start_remote(&self, admission: OrderedAdmission) {
            let Some(secrets) = &self.remote_secrets else {
                return;
            };
            if let Ok(remote) = crate::remote::Remote::start(
                self.reg(),
                admission,
                secrets.clone(),
                self.remote_http.as_deref(),
            )
            .await
            {
                let _ = self.reg().remote.set(remote);
            } else {
                let _ = self.reg().input.logs.lock().unwrap().write(
                    crate::supervisor::LogStream::Stderr,
                    "Remote connector storage is unavailable; local sessions remain available.",
                );
            }
        }
        async fn stop_remote(&self) {
            if let Some(remote) = self.reg().remote.get() {
                remote.stop().await;
            }
        }
        async fn connection(
            &self,
            c: LocalConnection,
            lc: HostLifecycle,
            admission: OrderedAdmission,
        ) {
            let (mut reader, writer) = tokio::io::split(c);
            let out = if self.reg().session_threads.is_some() {
                self.schedule.threaded_connection(writer)
            } else {
                self.schedule.connection(writer)
            };
            let mut client = Client {
                id: uuid::Uuid::new_v4().to_string(),
                kind: None,
                native: false,
                ui_actions: false,
                header: None,
                response_queued: false,
                kinds: vec![],
                attachments: HashMap::new(),
                out,
            };
            let mut decoder = JsonLineDecoder::new();
            let mut voices = FuturesUnordered::new();
            let mut voice_bytes = 0;
            let mut buf = [0; 16384];
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            'read: loop {
                let inputs = {
                    let read = async {
                        loop {
                            tokio::select! {
                                n = reader.read(&mut buf) => break n,
                                _ = client.out.closed.cancelled() => break Ok(0),
                                Some(size) = voices.next(), if !voices.is_empty() => {
                                    voice_bytes -= size;
                                }
                            }
                        }
                    };
                    let n = if client.kind.is_none() {
                        match tokio::time::timeout_at(deadline, read).await {
                            Ok(v) => v,
                            Err(_) => break,
                        }
                    } else {
                        read.await
                    };
                    let Ok(n) = n else { break };
                    if n == 0 {
                        break;
                    }
                    let Ok(inputs) = decoder.push(&buf[..n]) else {
                        break;
                    };
                    inputs
                };
                for raw in inputs {
                    if felan_protocol::parse_named("IdSchema", &raw["id"]).is_err() {
                        break 'read;
                    }
                    let (done, gate) = oneshot::channel();
                    let mut done = Some(done);
                    let response = if self.sealed.load(Ordering::Acquire)
                        && lc.state() != "blocked"
                        && !(raw.get("control").is_some() && raw["op"] == "host.status")
                    {
                        Err(reject("busy"))
                    } else if client.kind.is_some()
                        && wire::parse_client_envelope(&raw).is_ok()
                        && {
                            let safety = matches!(
                                raw["op"].as_str(),
                                Some(
                                    "cancel"
                                        | "executions.cancel"
                                        | "close"
                                        | "interaction.answer"
                                        | "processes.stop"
                                        | "host.stop"
                                        | "host.restart"
                                        | "host.setup.cancel"
                                )
                            );
                            voices.len() >= limits::INFLIGHT_REQUESTS - usize::from(!safety)
                                || voice_bytes + felan_json::to_string(&raw).len()
                                    > limits::UNSENT_BYTES
                                        - if safety {
                                            0
                                        } else {
                                            crate::admission::SAFETY_BYTES
                                        }
                        }
                    {
                        Err(reject("request_capacity"))
                    } else if raw["op"]
                        .as_str()
                        .is_some_and(|op| op.starts_with("host.voice."))
                    {
                        let size = felan_json::to_string(&raw).len();
                        voice_bytes += size;
                        let mut voice_client = Client {
                            id: client.id.clone(),
                            kind: client.kind.clone(),
                            native: client.native,
                            ui_actions: client.ui_actions,
                            header: None,
                            response_queued: false,
                            kinds: vec![],
                            attachments: HashMap::new(),
                            out: client.out.clone(),
                        };
                        let lc = &lc;
                        let admission = &admission;
                        voices.push(async move {
                            let result = self
                                .reg()
                                .receive(&raw, &mut voice_client, lc, admission, gate, &mut done)
                                .await;
                            let response = result.unwrap_or_else(|error| {
                                crate::admission::failure(raw["id"].as_str().unwrap(), &error)
                            });
                            let _ = voice_client.out.send(&response);
                            size
                        });
                        continue;
                    } else {
                        let receive =
                            self.reg()
                                .receive(&raw, &mut client, &lc, &admission, gate, &mut done);
                        tokio::pin!(receive);
                        loop {
                            tokio::select! {
                                result = &mut receive => break result,
                                Some(size) = voices.next(), if !voices.is_empty() => {
                                    voice_bytes -= size;
                                }
                            }
                        }
                    };
                    let v = response.unwrap_or_else(|e| {
                        crate::admission::failure(raw["id"].as_str().unwrap(), &e)
                    });
                    let sent = if std::mem::take(&mut client.response_queued) {
                        if client.out.closed.is_cancelled() {
                            Err(reject("unavailable"))
                        } else {
                            Ok(())
                        }
                    } else if matches!(raw["op"].as_str(), Some("host.stop" | "host.restart")) {
                        let sent = client.out.send_and_flush(&v).await;
                        lc.after_response(raw["id"].as_str().unwrap(), v["outcome"] == "accepted");
                        sent
                    } else if raw["op"] == "session.entry.label" {
                        client.out.send_and_flush(&v).await
                    } else {
                        client.out.send(&v)
                    };
                    if sent.is_err() {
                        break 'read;
                    }
                    if raw["op"] == "hello"
                        && v["outcome"] == "accepted"
                        && self
                            .reg()
                            .console_connected(
                                client.id.clone(),
                                client.kinds.clone(),
                                client.out.clone(),
                            )
                            .is_err()
                    {
                        break 'read;
                    }
                    if let Some(h) = client.header.take()
                        && client.out.send(&h).is_err()
                    {
                        break 'read;
                    }
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                }
            }
            client.out.closed.cancel();
            drop(voices);
            if let Some(setup) = self.reg().setup() {
                setup.disconnected(&client.id);
            }
            if let Err(error) = self.reg().console_disconnected(&client.id) {
                self.reg().fenced.store(true, Ordering::Release);
                eprintln!("Interaction disconnect failed: {error}");
            }
            let mut last = false;
            for (sid, id) in client.attachments {
                if self.reg().session_threads.is_some() {
                    match self.reg().detach_on_owner(&sid, &id).await {
                        Ok(detached) => last |= detached,
                        Err(error) => {
                            self.reg().fenced.store(true, Ordering::Release);
                            eprintln!("Interaction detach failed: {error}");
                        }
                    }
                } else {
                    last |= self.reg().entry(&sid).is_ok_and(|e| e.detach(&id));
                    if let Err(error) = self.reg().detached(&id) {
                        self.reg().fenced.store(true, Ordering::Release);
                        eprintln!("Interaction detach failed: {error}");
                    }
                }
            }
            if last && let Err(error) = self.reg().evict_excess_detached().await {
                self.reg().fenced.store(true, Ordering::Release);
                eprintln!("Detached session eviction failed: {error}");
            }
        }
        fn begin_drain(&self) -> Result<()> {
            if self.reg().session_threads.is_some() {
                self.schedule.set_main_only(true);
            }
            self.hold_admission()
        }
        fn end_drain(&self) -> Result<()> {
            self.reg().release_steps()?;
            self.reg().draining.store(false, Ordering::Release);
            for (_, entry) in self.reg().residents() {
                entry.engine.suspend_cache_warming(false);
            }
            self.reg().stopping.store(false, Ordering::Release);
            if let Some(remote) = self.reg().remote.get() {
                remote.drain(false);
            }
            if let Some(setup) = self.reg().setup() {
                setup.set_draining(false);
            }
            if self.reg().session_threads.is_some() {
                self.schedule.set_main_only(false);
            }
            Ok(())
        }
        fn hold_admission(&self) -> Result<()> {
            self.reg().draining.store(true, Ordering::Release);
            for (_, entry) in self.reg().residents() {
                entry.engine.suspend_cache_warming(true);
            }
            if let Some(remote) = self.reg().remote.get() {
                remote.drain(true);
            }
            self.reg().host_workers.interrupt();
            if let Some(setup) = self.reg().setup() {
                setup.set_draining(true);
            }
            Ok(())
        }
        async fn hold_runs(&self, signal: CancellationToken) -> Result<u64> {
            self.reg().hold_steps(signal).await
        }
        fn restoring(&self) -> bool {
            self.reg().restoring.load(Ordering::Acquire)
        }
        fn holds_runs(&self) -> bool {
            true
        }
        fn fenced(&self) -> bool {
            self.reg().fenced.load(Ordering::Acquire)
        }
        async fn activity(&self) -> Result<Activity> {
            let n = self
                .reg()
                .residents()
                .iter()
                .filter(|(_, e)| e.busy.load(Ordering::Acquire))
                .count() as u64;
            let processes = self.reg().processes.live_count() as u64;
            let (questions, interactions) = self.reg().question_counts()?;
            Ok(Activity {
                runs: n,
                work: n + processes + interactions as u64,
                questions: questions as u64,
                processes,
            })
        }
        async fn drain_setup(&self) -> Result<()> {
            if let Some(setup) = self.reg().setup() {
                setup.drain().await?;
            }
            Ok(())
        }
        async fn drain_broker(&self, interrupt: bool) -> Result<()> {
            self.reg().drain_questions(interrupt)
        }
        async fn wait_for_drain(&self, signal: CancellationToken) -> Result<()> {
            async fn settle(
                e: Arc<crate::registry::Entry>,
                signal: CancellationToken,
            ) -> Result<()> {
                if e.held.load(Ordering::Acquire) {
                    return Ok(());
                }
                e.cancel_views().await?;
                let mut done = e.run_done.subscribe();
                let settled = async {
                    let _ = done.wait_for(|idle| *idle).await;
                    e.engine.wait_for_idle().await;
                    e.wait_shells().await;
                };
                tokio::select! {_=signal.cancelled()=>return Err(reject("busy")),_=settled=>{}}
                Ok(())
            }
            for (id, e) in self.reg().residents() {
                if self.reg().session_threads.is_some() {
                    self.reg()
                        .on_owner(&id, |_, _| settle(e, signal.clone()))
                        .await?;
                } else {
                    settle(e, signal.clone()).await?;
                }
            }
            Ok(())
        }
        async fn shutdown_registry(&self, interrupt: bool) -> Result<()> {
            if self.fenced() {
                return Err(reject("unavailable"));
            }
            self.reg().stopping.store(true, Ordering::Release);
            for (id, e) in self.reg().residents() {
                if e.held.load(Ordering::Acquire) {
                    if self.reg().session_threads.is_some() {
                        self.reg()
                            .on_owner(&id, |_, _| async move {
                                e.engine.abort().await;
                                Ok(())
                            })
                            .await?;
                    } else {
                        e.engine.abort().await;
                    }
                }
            }
            if interrupt {
                let rows = self.reg().input.store.lock().unwrap().session_metadatas()?;
                self.interruptions
                    .lock()
                    .unwrap()
                    .extend(rows.iter().filter_map(|row| {
                        (row["state"] == "open"
                            && !row["id"].as_str().is_some_and(|id| {
                                self.reg()
                                    .entry(id)
                                    .is_ok_and(|e| e.held.load(Ordering::Acquire))
                            })
                            && matches!(
                                row["run"]["state"].as_str(),
                                Some("running" | "waiting" | "cancelling")
                            ))
                        .then(|| {
                            Some((
                                row["id"].as_str()?.into(),
                                row["run"]["id"].as_str()?.into(),
                            ))
                        })?
                    }));
                async fn abort(e: Arc<crate::registry::Entry>) -> Result<()> {
                    e.context_ui.cancel_dialogs();
                    let _ = e.cancel_views().await;
                    e.cancel_shells();
                    e.engine.abort().await;
                    Ok(())
                }
                futures::future::try_join_all(self.reg().residents().into_iter().map(
                    |(id, e)| async move {
                        if self.reg().session_threads.is_some() {
                            self.reg()
                                .on_owner(&id, |registry, sid| async move {
                                    registry.drain_session_questions(&sid)?;
                                    e.engine.request_abort();
                                    abort(e).await
                                })
                                .await
                        } else {
                            abort(e).await
                        }
                    },
                ))
                .await?;
            }
            Ok(())
        }
        fn seal_commands(&self) {
            self.sealed.store(true, Ordering::Release)
        }
        async fn settle_commands(&self) -> Result<()> {
            self.wait_for_drain(CancellationToken::new()).await
        }
        async fn dispose_sessions(&self) -> Result<()> {
            let registry = self.reg();
            let threaded = registry.session_threads.is_some();
            let _deferred = if threaded {
                let hold = self.schedule.defer_final_writes().await;
                registry.agent_logs.begin();
                Some(hold)
            } else {
                None
            };
            let mut final_outputs = indexmap::IndexMap::new();
            let mut providers_waited = false;
            for (id, e) in registry.residents() {
                if threaded {
                    providers_waited |= registry.close_during_shutdown(&id).await?;
                    for (out, _) in e.attachments.clients().values() {
                        final_outputs
                            .entry(Arc::as_ptr(out).addr())
                            .or_insert_with(|| out.clone());
                    }
                } else {
                    e.projection.with_state(|p, v, s| {
                        p.settle_run(s, v, s.session_metadata(&id)?["run"]["id"].as_str())
                    })?;
                    registry.close(&id, false).await?;
                }
            }
            if let Some(subscriptions) = registry.subscriptions() {
                subscriptions.drain().await?;
            }
            let logs_waited = registry.agent_logs.close().await;
            // The original can write during external cleanup, but the owner handoff and
            // projection acknowledgement alone should not send frames before disconnect.
            if providers_waited || logs_waited {
                for out in final_outputs.into_values() {
                    out.flush_ready(None).await;
                }
            }
            let mut store = registry.input.store.lock().unwrap();
            for (id, run) in self.interruptions.lock().unwrap().drain(..) {
                if store.session_metadata(&id)?["state"] == "open" {
                    store.interrupt_session_run(&id, &run)?;
                }
            }
            Ok(())
        }
        async fn stop_session_threads(&self) -> Result<()> {
            if let Some(threads) = &self.reg().session_threads {
                threads.stop().await?;
            }
            Ok(())
        }
        async fn evict_idle(&self) -> Result<()> {
            self.reg().evict_idle().await
        }
        async fn settle_early_evictions(&self) -> Result<()> {
            self.reg()
                .settle_early_evictions(crate::lifecycle::now())
                .await
        }
        async fn warm_legacy(&self, signal: CancellationToken) -> Result<()> {
            self.reg().clone().warm_legacy(signal).await
        }
        async fn restore_recovered(&self) -> Result<()> {
            let result = self.reg().restore_runs().await;
            self.reg().restoring.store(false, Ordering::Release);
            result
        }
        async fn ownership_lost(&self) {
            self.stop_remote().await;
            self.reg().fenced.store(true, Ordering::Release);
            for (id, e) in self.reg().residents() {
                if self.reg().session_threads.is_some() {
                    let _ = self
                        .reg()
                        .on_owner(&id, |_, _| async move {
                            e.engine.abort().await;
                            Ok(())
                        })
                        .await;
                } else {
                    e.engine.abort().await;
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        include!("../tests/voice/server.rs");
        use crate::{
            lifecycle::{ServiceOptions, start_service},
            provider::local::local_installation,
            target::LaunchArgs,
            test_support::isolated,
        };
        use felan_extension::services::{SESSIONS_SERVICE, SessionsEvent};
        use tokio::{sync::mpsc, time::timeout};

        #[tokio::test]
        async fn sessions_subscription_notifies_only_its_session_after_commit() {
            let Some(fixture) = isolated(
                "server::local::tests::sessions_subscription_notifies_only_its_session_after_commit",
            ) else {
                return;
            };
            let limit = Duration::from_secs(5);
            let target = fixture.input();
            let host = fixture.0.join("host.json");
            let services = [
                ("runtime", "runtime"),
                ("session-runtime", "session-runtime"),
                ("models", "models"),
                ("sessions", "sessions"),
                ("sessions.history", "sessions"),
                ("host.workers", "sessions"),
                ("runtime.lifetime", "sessions"),
            ];
            let services = services.map(|(id, name)| json!({"id":format!("felan.{id}"),"major":1,"use":format!("@felan-ai/felan/providers/{name}")}));
            std::fs::write(
                &host,
                felan_json::to_string(&json!({"version":1,"services":services,"extensions":[]})),
            )
            .unwrap();
            let agent = target.directory.join("agent");
            std::fs::create_dir_all(&agent).unwrap();
            std::fs::write(agent.join("models.json"), br#"{"providers":{"fixture":{"baseUrl":"http://127.0.0.1:1/v1","api":"openai-completions","apiKey":"fixture","models":[{"id":"fixture"}]}}}"#).unwrap();
            let (manager, factories) = local_installation([], Default::default()).unwrap();
            let server = Arc::new(SessionServer::new(Arc::new(|_| None)));
            let daemon = start_service(
                LaunchArgs {
                    target,
                    foreground: true,
                    host_config: Some(host),
                    replacing: None,
                    provider_digest: None,
                    config_digest: None,
                },
                ServiceOptions::new(manager, factories, fixture.coord()),
                server.clone(),
            )
            .await
            .unwrap();
            let registry = server.reg();
            let params = json!({"cwd":fixture.0});
            let sid = registry.create_with_id(&params, None).await.unwrap();
            let entry = registry.entry(&sid).unwrap();
            let sessions = entry.services.get(&SESSIONS_SERVICE).unwrap().unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let store = registry.input.store.clone();
            let release = sessions.subscribe(Arc::new(move |event| {
                if let SessionsEvent::History(id) = event {
                    let row = store.lock().unwrap().session_metadata(&id).unwrap();
                    let _ = tx.send((id, row["title"].clone()));
                }
            }));

            let other = registry.create_with_id(&params, None).await.unwrap();
            let stream = |id: &str| json!({"v":1,"session":id,"stream":{"id":"test","message":"msg","kind":"assistant","offset":0},"text":"text"});
            registry.entry(&other).unwrap().publish(stream(&other));
            entry.projection.with_state(|p, _, s| {
                p.publish(s, json!({"type":"metadata.updated","title":"Changed","state":"open","residency":"warm"}), Some(json!({"title":"Changed"})))
            }).unwrap();
            entry.flush().await.unwrap();
            assert_eq!(
                timeout(limit, rx.recv()).await.unwrap(),
                Some((sid.clone(), json!("Changed")))
            );
            entry.publish(stream(&sid));
            assert_eq!(
                timeout(limit, rx.recv()).await.unwrap(),
                Some((sid.clone(), json!("Changed")))
            );
            assert!(rx.try_recv().is_err());

            release();
            release();
            entry.publish(stream(&sid));
            assert_eq!(timeout(limit, rx.recv()).await.unwrap(), None);
            assert_eq!(daemon.request_stop().await.unwrap()["outcome"], "accepted");
            timeout(limit, daemon.lifecycle.stopped()).await.unwrap();
        }
    }
}
#[cfg(unix)]
pub use local::SessionServer;

#[cfg(all(test, unix))]
#[path = "../tests/executions/worker_affinity.rs"]
mod thread_tests;
