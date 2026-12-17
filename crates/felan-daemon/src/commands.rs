use crate::{
    Error, Result,
    admission::{Command, Handler, Outcome},
    projection::prompt_input,
    registry::{Entry, Registry},
};
use felan_engine::PromptInput;
use felan_extension::hooks::InputSource;
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, atomic::Ordering},
};
use tokio::sync::oneshot;

async fn poll_prompt_start<T>(
    effect: Pin<&mut impl Future<Output = T>>,
    mut started: oneshot::Receiver<()>,
) -> (Option<T>, bool) {
    let outcome = match futures::poll!(effect) {
        std::task::Poll::Ready(result) => Some(result),
        std::task::Poll::Pending => None,
    };
    (outcome, started.try_recv().is_ok())
}

pub(crate) const OPERATIONS: &[&str] = &[
    "hello",
    "host.status",
    "attach",
    "detach",
    "sessions.list",
    "sessions.create",
    "close",
    "prompt",
    "steer",
    "follow_up",
    "cancel",
    "set_model",
    "set_thinking",
    "compact",
    "fork",
    "command.invoke",
    "session.rename",
    "session.tree",
    "session.branch.select",
    "session.entry.label",
    "session.history",
    "session.clone",
    "shell.execute",
    "config.get",
    "config.set",
    "processes.list",
    "processes.read",
    "processes.write",
    "processes.stop",
    "executions.list",
    "executions.read",
    "executions.steer",
    "executions.cancel",
    "session.delete",
    "session.reload",
    "session.import",
    "session.export",
    "queue.clear",
    "ui.action",
    "host.setup.catalog",
    "host.setup.status",
    "host.setup.start",
    "host.setup.read",
    "host.setup.answer",
    "host.setup.cancel",
    "host.setup.open_link",
    "host.open_interaction",
    "host.subscriptions",
    "host.voice.models",
    "host.voice.connect",
    "host.voice.route",
    "session.remote",
    "remote.status",
    "remote.configure",
    "host.stop",
    "host.restart",
    "host.logs",
    "interaction.answer",
];
pub(crate) fn reject(code: &'static str) -> Error {
    Error::new(code, "Operation unavailable or rejected.")
}
pub(crate) fn accepted(req: &Value, result: Value) -> Value {
    json!({"v":1,"re":req["id"],"outcome":"accepted","result":result})
}
pub(crate) struct RemoteRequest {
    pub session_id: Option<String>,
}
impl Registry {
    pub(crate) async fn setup_model_ready(&self) -> bool {
        if let Some(setup) = self.host.get().and_then(|host| host.setup.as_ref()) {
            setup
                .call("modelProviderReady", json!({}), Default::default())
                .await
                .is_ok_and(|ready| ready == true)
        } else {
            false
        }
    }
    pub(crate) fn commit(&self, cmd: &Command, session: &str) -> Result<()> {
        let _policy = self
            .session_threads
            .as_ref()
            .map(|_| self.policy_lane.lock().unwrap());
        cmd.dispatch(|| ())?;
        let meta = self.input.store.lock().unwrap().session_metadata(session)?;
        let entry = self.entry(session)?;
        self.publish_revisioned(&entry, json!({"v":1,"session":session,"rev":meta["revision"],"change":{"type":"run.updated","run":meta["run"]}}))
    }
    pub(crate) async fn start_run(
        &self,
        cmd: &Command,
        e: &Entry,
        session: &str,
        origin: &Value,
        join: bool,
    ) -> Result<(String, bool)> {
        if e.busy.load(Ordering::Acquire) {
            if !join {
                return Err(Error::new("busy", "Wait for the current run to finish."));
            }
            let row = self.input.store.lock().unwrap().session_metadata(session)?;
            let id = row["run"]["id"]
                .as_str()
                .ok_or_else(|| reject("busy"))?
                .to_owned();
            self.commit(cmd, session)?;
            return Ok((id, false));
        }
        e.projection.with_state(|p, v, s| {
            p.set_origin(origin.clone());
            p.sync_cursor(v, s)
        })?;
        self.commit(cmd, session)?;
        let id = uuid::Uuid::new_v4().to_string();
        let run = json!({"state":"running","id":id,"origin":origin});
        e.projection.with_state(|p, _, s| {
            if cmd.request["op"] == "command.invoke" {
                p.set_command_run(Some(&id));
            }
            p.publish(
                s,
                json!({"type":"run.updated","run":run}),
                Some(json!({"run":run})),
            )
        })?;
        e.flush().await?;
        e.busy.store(true, Ordering::Release);
        e.run_done.send_replace(false);
        Ok((id, true))
    }
    pub(crate) fn finish_run(&self, e: &Entry, id: &str) {
        self.finish_run_with_catalog(e, id, None);
    }
    fn finish_run_with_catalog(&self, e: &Entry, id: &str, updated_catalog: Option<Vec<Value>>) {
        if e.held.load(Ordering::Acquire) {
            e.run_done.send_replace(true);
            return;
        }
        e.busy.store(false, Ordering::Release);
        if e.projection
            .with_state(|p, v, s| {
                p.set_command_run(None);
                if !e.cancelling.load(Ordering::Acquire) {
                    p.settle_run(s, v, Some(id))?;
                }
                p.refresh(v, s)?;
                if let Some(models) = updated_catalog {
                    e.stage_llama_catalog(p, models);
                }
                Ok(())
            })
            .is_err()
        {
            self.fenced.store(true, Ordering::Release);
        }
        e.run_done.send_replace(true);
    }
    pub(crate) fn handler(
        self: &Arc<Self>,
        origin: Value,
        client: String,
        kinds: Vec<&'static str>,
        signal: felan_models::CancellationToken,
        response_sent: oneshot::Receiver<()>,
        remote: Option<RemoteRequest>,
    ) -> Handler {
        self.session_handler(origin, client, kinds, signal, response_sent, remote, None)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The handler owns the connection and request context."
    )]
    pub(crate) fn session_handler(
        self: &Arc<Self>,
        origin: Value,
        client: String,
        kinds: Vec<&'static str>,
        signal: felan_models::CancellationToken,
        response_sent: oneshot::Receiver<()>,
        remote: Option<RemoteRequest>,
        new_session: Option<String>,
    ) -> Handler {
        let r = self.clone();
        Box::new(move |cmd| {
            Box::pin(async move {
                r.check()?;
                if remote.is_some() && r.draining.load(Ordering::Acquire) {
                    return Err(crate::admission::HandlerError::Withdrawn(reject("busy")));
                }
                let req = &cmd.request;
                let session = req["session"].as_str().unwrap_or_default();
                let params = &req["params"];
                let result = match req["op"].as_str() {
                    Some("sessions.create") => {
                        if params.get("extensions").is_some() {
                            return Err(reject("unavailable").into());
                        }
                        let models = r.host_models();
                        let available = models
                            .available_models(None)
                            .await
                            .map_err(crate::provider::fail)?;
                        let model = params.get("model");
                        if available.is_empty() && (model.is_some() || !r.setup_model_ready().await)
                        {
                            return Err(Error::new("authentication_required","No model is available. Log in with /login or configure a provider API key.").into());
                        }
                        if let Some(model) = model {
                            let provider = model["provider"].as_str().unwrap_or_default();
                            let id = model["id"].as_str().unwrap_or_default();
                            if !available
                                .iter()
                                .any(|m| m.provider == provider && m.id == id)
                            {
                                return Err(Error::new(
                                    "not_found",
                                    format!("Model {provider}/{id} is not available."),
                                )
                                .into());
                            }
                        }
                        let requested = remote
                            .as_ref()
                            .and_then(|remote| remote.session_id.as_deref());
                        if let Some(id) = requested
                            && r.input
                                .store
                                .lock()
                                .unwrap()
                                .find_session_metadata(id)
                                .map_err(Error::from)?
                                .is_some()
                        {
                            return Err(Error::new(
                                "request_conflict",
                                "Session identity is already registered.",
                            )
                            .into());
                        }
                        let mut creation = params.clone();
                        if let Some(config) = params.get("config") {
                            let overrides = r.session_overrides(config, vec![]).await?;
                            if !overrides.is_empty() {
                                creation["profile"] = json!({"extensionConfigOverrides":overrides});
                            }
                        }
                        cmd.dispatch(|| ())?;
                        let session_id = r
                            .create_with_id(&creation, requested.or(new_session.as_deref()))
                            .await?;
                        json!({"sessionId":session_id})
                    }
                    Some("compact") => {
                        if params["method"].as_str().is_some_and(|m| m != "summary") {
                            return Err(reject("unavailable").into());
                        }
                        let e = r.entry(session)?;
                        if e.busy.load(Ordering::Acquire) || !e.engine.is_idle() {
                            return Err(
                                Error::new("busy", "Wait for the current run to finish.").into()
                            );
                        }
                        if let Some(message) = e
                            .engine
                            .compaction_unavailable()
                            .map_err(|s| Error::new("unavailable", s))?
                        {
                            return Err(Error::new("unavailable", message).into());
                        }
                        let (id, _) = r.start_run(cmd, &e, session, &origin, false).await?;
                        e.projection.with_state(|p, _, _| {
                            p.set_manual_compaction(true);
                            Ok(())
                        })?;
                        let run_id = id.clone();
                        let instructions = params["instructions"].as_str().map(str::to_owned);
                        tokio::spawn(async move {
                            let _ = response_sent.await;
                            r.compact_run(&e, &run_id, instructions.as_deref()).await;
                        });
                        json!({"runId":id})
                    }
                    Some("prompt" | "command.invoke") => {
                        let e = r.entry(session)?;
                        let command = req["op"] == "command.invoke";
                        let mut extension = false;
                        let (text, images) = if command {
                            let name = params["name"].as_str().unwrap();
                            let skill = e.projection.with_state(|_, view, _| {
                                let commands = view.catalog["commands"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter(|item| remote.is_none() || item["kind"] == "skill");
                                commands
                                    .clone()
                                    .find(|item| item["name"] == name)
                                    .map(|item| item["kind"] == "skill")
                                    .ok_or_else(|| {
                                        Error::new(
                                            "unavailable",
                                            crate::session_actions::unknown_command(
                                                name,
                                                commands.filter_map(|item| item["name"].as_str()),
                                            ),
                                        )
                                    })
                            })?;
                            let args = params["arguments"].as_str().unwrap();
                            if skill {
                                let skill_name = name.strip_prefix("skill:").unwrap_or(name);
                                let text = e.engine.expand_skill_command(skill_name, args).await;
                                cmd.assert_dispatch()?;
                                let text = text.ok_or_else(|| {
                                    Error::new(
                                        "unavailable",
                                        format!(
                                            "Skill {} could not be read.",
                                            felan_json::to_string(&json!(skill_name))
                                        ),
                                    )
                                })?;
                                let mut prompt = json!({"text":text});
                                if let Some(attachments) = params.get("attachments") {
                                    prompt["attachments"] = attachments.clone();
                                }
                                if let Some(delivery) = params["delivery"].as_str() {
                                    let remote_idle_follow_up = delivery == "follow_up"
                                        && remote.is_some()
                                        && e.engine.is_idle()
                                        && !e
                                            .projection
                                            .with_state(|p, _, _| Ok(p.holds_compaction_input()))?;
                                    if !remote_idle_follow_up {
                                        let result = r
                                            .queue_session_input(
                                                cmd, &e, session, delivery, &prompt, &origin,
                                            )
                                            .await?;
                                        let result = match result.get("itemId") {
                                            Some(id) => json!({"status":"queued","itemId":id}),
                                            None => json!({"status":"completed"}),
                                        };
                                        return Ok(Outcome::ready(accepted(req, result)));
                                    }
                                    let context = e.engine.context();
                                    let model = context.model.ok_or_else(|| {
                                        Error::new(
                                            "authentication_required",
                                            "No model is selected. Choose one with /model.",
                                        )
                                    })?;
                                    let registry = context
                                        .model_registry
                                        .ok_or_else(|| reject("unavailable"))?;
                                    if !registry
                                        .get_available()
                                        .await
                                        .map_err(crate::provider::fail)?
                                        .iter()
                                        .any(|candidate| {
                                            candidate.provider == model.provider
                                                && candidate.id == model.id
                                        })
                                    {
                                        return Err(Error::new("authentication_required", format!("Model {}/{} is not available. Log in with /login or choose another model.", model.provider, model.id)).into());
                                    }
                                    cmd.assert_dispatch()?;
                                }
                                let mut p = prompt_input(&prompt);
                                (
                                    p["text"].as_str().unwrap().to_owned(),
                                    Some(
                                        serde_json::from_value(p["images"].take())
                                            .map_err(Error::from)?,
                                    ),
                                )
                            } else {
                                if params["attachments"]
                                    .as_array()
                                    .is_some_and(|a| !a.is_empty())
                                    || params.get("delivery").is_some()
                                {
                                    return Err(Error::new(
                                        "invalid_request",
                                        "Extension commands do not accept attachments or delivery.",
                                    )
                                    .into());
                                }
                                extension = true;
                                (
                                    if args.is_empty() {
                                        format!("/{name}")
                                    } else {
                                        format!("/{name} {args}")
                                    },
                                    None,
                                )
                            }
                        } else {
                            let mut p = prompt_input(params);
                            (
                                p["text"].as_str().unwrap().to_owned(),
                                Some(
                                    serde_json::from_value(p["images"].take())
                                        .map_err(Error::from)?,
                                ),
                            )
                        };
                        let (id, started) =
                            r.start_run(cmd, &e, session, &origin, extension).await?;
                        let run_id = id.clone();
                        let llama = command && params["name"] == "llama" && e.llama.is_some();
                        if llama && let Some(ui) = &e.llama {
                            ui.command_running.store(true, Ordering::Release);
                        }
                        let text_prompt = !command && images.as_ref().is_none_or(Vec::is_empty);
                        let start_before_reply = text_prompt && !e.engine.has_prompt_hooks();
                        // Pi's codemode prompt hook is synchronous. Do not wait for other hooks
                        // that suspend, or the prompt reply could wait on an interaction.
                        let try_start = text_prompt
                            && !start_before_reply
                            && e.engine
                                .active_tools()
                                .iter()
                                .any(|name| name == "codemode");
                        let (release, reply_barrier, agent_started) =
                            if start_before_reply || try_start {
                                let (tx, rx) = oneshot::channel();
                                let (release, accepted) = oneshot::channel();
                                (Some(release), Some((tx, accepted)), Some(rx))
                            } else {
                                (None, None, None)
                            };
                        let engine = e.engine.clone();
                        let mut effect = Box::pin(async move {
                            let input = PromptInput {
                                source: Some(InputSource::Rpc),
                                images,
                                expand: Some(extension),
                                ..Default::default()
                            };
                            if let Some((started, accepted)) = reply_barrier {
                                engine
                                    .prompt_before_reply(&text, input, started, accepted)
                                    .await
                            } else {
                                engine.prompt_with(&text, input).await
                            }
                        });
                        let mut outcome = None;
                        let mut flush_before_reply = start_before_reply || extension && !llama;
                        if let Some(agent_started) = agent_started {
                            if try_start {
                                (outcome, flush_before_reply) =
                                    poll_prompt_start(effect.as_mut(), agent_started).await;
                            } else {
                                tokio::select! {
                                    biased;
                                    _ = agent_started => {},
                                    result = effect.as_mut() => outcome = Some(result),
                                }
                            }
                        } else if extension
                            && !llama
                            && let std::task::Poll::Ready(result) = futures::poll!(effect.as_mut())
                        {
                            outcome = Some(result);
                        }
                        if flush_before_reply && let Err(error) = e.flush().await {
                            if started {
                                r.finish_run(&e, &run_id);
                            }
                            return Err(error.into());
                        }
                        tokio::spawn(async move {
                            let _ = response_sent.await;
                            if let Some(release) = release {
                                let _ = release.send(());
                            }
                            let outcome = match outcome {
                                Some(result) => result,
                                None => effect.await,
                            };
                            let updated_catalog = if llama && let Some(ui) = &e.llama {
                                ui.command_running.store(false, Ordering::Release);
                                // The final dialog can publish a status removal before its answer reply.
                                // The command itself settles only after that reply is queued.
                                let ack = ui.answer_ack.lock().unwrap().take();
                                if let Some(ack) = ack {
                                    let _ = ack.await;
                                }
                                match e.llama_catalog().await {
                                    Ok(catalog) => Some(catalog),
                                    Err(error) => {
                                        eprintln!(
                                            "Model catalog refresh failed: {}",
                                            crate::admission::diagnostic_message(&error.message)
                                        );
                                        None
                                    }
                                }
                            } else {
                                None
                            };
                            if started {
                                if extension && let Err(error) = e.flush().await {
                                    eprintln!("Command presentation failed: {error}");
                                }
                                r.finish_run_with_catalog(&e, &run_id, updated_catalog);
                            } else if let Some(models) = updated_catalog {
                                let _ = e.projection.with_state(|p, _, _| {
                                    e.stage_llama_catalog(p, models);
                                    Ok(())
                                });
                            }
                            if let Err(message) = outcome {
                                eprintln!(
                                    "Session prompt failed: {}",
                                    crate::admission::diagnostic_message(&message)
                                );
                            }
                        });
                        if command {
                            json!({"runId":id,"status":"started"})
                        } else {
                            json!({"runId":id})
                        }
                    }
                    Some(
                        "steer" | "follow_up" | "queue.clear" | "session.rename" | "set_model"
                        | "set_thinking",
                    ) => r.session_action(cmd, session, &origin).await?,
                    Some("executions.steer" | "executions.cancel") => {
                        r.execution_mutation_preflight(session, req)?;
                        r.commit(cmd, session)?;
                        let parent = session.to_owned();
                        let request = req.clone();
                        return Ok(Outcome::pending(async move {
                            let result = r.execution_mutation(&parent, &request).await?;
                            Ok(accepted(&request, result))
                        }));
                    }
                    Some("processes.write" | "processes.stop") => {
                        r.process_mutation(cmd, session).await?
                    }
                    Some("shell.execute") => {
                        let result = r.shell(cmd, session, &origin, response_sent).await;
                        // The shell queues its initial presentation before the reply. Its output
                        // task still waits for the reply gate before publishing anything else.
                        if r.session_threads.is_some()
                            && remote.is_none()
                            && let Ok(entry) = r.entry(session)
                            && entry.publish_queued().is_err()
                        {
                            r.fenced.store(true, Ordering::Release);
                        }
                        result?
                    }
                    Some("config.set") => {
                        r.configure(cmd).await?;
                        json!({})
                    }
                    Some("ui.action") => {
                        let action = r.entry(session)?.ui.prepare_action(params)?;
                        let request = req.clone();
                        let ctx = felan_extension::ui::ActionContext {
                            request_id: req["id"].as_str().unwrap().into(),
                            signal,
                        };
                        r.commit(cmd, session)?;
                        return Ok(Outcome::pending(async move {
                            r.input.store.lock().unwrap().assert_current()?;
                            action.invoke(ctx).await?;
                            r.input.store.lock().unwrap().assert_current()?;
                            Ok(accepted(&request, json!({})))
                        }));
                    }
                    Some("interaction.answer") => {
                        cmd.assert_dispatch()?;
                        r.answer(req, &client, &kinds, response_sent, remote.is_some())
                            .await?;
                        json!({})
                    }
                    Some("cancel") => {
                        let e = r.entry(session)?;
                        let m = r
                            .input
                            .store
                            .lock()
                            .unwrap()
                            .session_metadata(session)
                            .map_err(Error::from)?;
                        if params.get("runId").is_some_and(|id| id != &m["run"]["id"]) {
                            return Err(Error::new("not_found", "Run not found.").into());
                        }
                        r.commit(cmd, session)?;
                        if e.busy.load(Ordering::Acquire) {
                            e.cancelling.store(true, Ordering::Release);
                            let run = m["run"]["id"].as_str();
                            e.projection.with_state(|p, _, s| {
                                p.transition_for_safety(s, "cancelling", run)
                            })?;
                            let mut done = e.run_done.subscribe();
                            let questions = r.cancel_session_questions(session)?;
                            e.cancel_shells();
                            e.cancel_views().await?;
                            e.engine.request_abort();
                            r.release_cancelled_questions(questions);
                            e.engine.wait_for_idle().await;
                            done.wait_for(|done| *done)
                                .await
                                .map_err(|_| reject("unavailable"))?;
                            e.projection.with_state(|p, v, s| {
                                p.transition_for_safety(s, "idle", run)?;
                                p.refresh(v, s)
                            })?;
                            e.flush().await?;
                            e.cancelling.store(false, Ordering::Release);
                        }
                        json!({})
                    }
                    Some("fork" | "session.clone") => {
                        json!({"sessionId":r.copy_session(cmd,session).await?})
                    }
                    Some("session.import") => {
                        json!({"sessionId":r.import_session(cmd,params).await?})
                    }
                    Some("session.export") => {
                        let path = r.export_destination(params["destination"].as_str().unwrap())?;
                        r.commit(cmd, session)?;
                        r.publish_export(session, &path, params["format"].as_str().unwrap())?;
                        json!({"destination":path})
                    }
                    Some("session.branch.select" | "session.entry.label") => {
                        r.change_tree(cmd, session, response_sent).await?;
                        json!({})
                    }
                    Some("session.remote") => {
                        let remote = r.remote.get().ok_or_else(|| reject("unavailable"))?;
                        r.entry(session)?;
                        r.commit(cmd, session)?;
                        remote.share(session, params["shared"] == true).await?;
                        json!({})
                    }
                    Some("session.delete") => {
                        let deleted = r.delete(cmd, session).await;
                        r.forget_deleted_previews(session);
                        deleted?;
                        json!({})
                    }
                    Some("session.reload") => {
                        r.reload(cmd, session).await?;
                        json!({})
                    }
                    Some("close") => {
                        r.commit(cmd, session)?;
                        r.close_tree(session).await?;
                        json!({})
                    }
                    _ => return Err(reject("unavailable").into()),
                };
                Ok(Outcome::ready(accepted(req, result)))
            })
        })
    }
    pub(crate) fn history(&self, req: &Value) -> Result<Value> {
        let id = req["session"].as_str().unwrap();
        let args = &req["params"];
        self.entry(id)?.projection.with_state(|p, v, s| {
            p.refresh(v, s)?;
            let m = s.session_metadata(id)?;
            let cursor = args["cursor"].as_str();
            if cursor.is_none()
                && (args["revision"] != m["revision"]
                    || args["branch"] != v.leaf.as_deref().unwrap_or(id))
            {
                return Err(reject("resync_required"));
            }
            p.history(
                v,
                m["revision"].as_i64().unwrap(),
                cursor,
                args["limit"]
                    .as_u64()
                    .map_or(felan_protocol::limits::PAGE_ENTRIES, |n| n as usize),
            )
        })
    }
}

pub(crate) fn preview<'a>(rows: impl Iterator<Item = &'a Value>) -> String {
    let Some(text) = rows
        .filter(|r| r["type"] == "message" && r["message"]["role"] == "user")
        .map(|r| {
            let c = &r["message"]["content"];
            c.as_str().map(str::to_owned).unwrap_or_else(|| {
                c.as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| {
                        p["text"]
                            .as_str()
                            .filter(|_| p["type"] == "text")
                            .unwrap_or("")
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        })
        .find(|s| !s.trim().is_empty())
    else {
        return String::new();
    };
    snippet(&text)
}
pub(crate) fn snippet(text: &str) -> String {
    static SPACES: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"[\p{Cc}\p{Cf}\s]+").unwrap());
    let flat = SPACES.replace_all(text, " ");
    let flat = flat.trim();
    if flat.chars().count() > 120 {
        format!("{}…", flat.chars().take(119).collect::<String>().trim_end())
    } else {
        flat.into()
    }
}
impl Registry {
    fn forget_deleted_previews(&self, id: &str) {
        if self.executions.previews.lock().unwrap().is_empty() {
            return;
        }
        let rows = {
            let store = self.input.store.lock().unwrap();
            let Ok(row) = store.session_metadata(id) else {
                return;
            };
            if row.get("deletedAt").is_none() {
                return;
            }
            store.session_metadatas_for_root(row["root"].as_str().unwrap())
        };
        if let Ok(rows) = rows {
            let mut previews = self.executions.previews.lock().unwrap();
            for row in rows.iter().filter(|row| row.get("deletedAt").is_some()) {
                previews.remove(row["id"].as_str().unwrap());
            }
        }
    }

    fn list_preview(&self, row: &Value, id: &str, item: &mut Value) -> Result<String> {
        let legacy = row["legacy"] == true;
        if !legacy && let Some(text) = self.executions.previews.lock().unwrap().get(id) {
            return Ok(text.clone());
        }
        let text = if let Ok(e) = self.entry(id) {
            e.engine.read_transcript(|t| preview(t.entries()))
        } else {
            let path = self
                .input
                .owner
                .assert_owns_path(std::path::Path::new(row["piPath"].as_str().unwrap()))?;
            if legacy {
                let (title, text) = self.legacy_summary(&path, id).unwrap_or_default();
                item["title"] = json!(title);
                text
            } else {
                crate::legacy::summary(&path, id, self.input.owner.target().uid(), false)
                    .map_or_else(String::new, |(_, text)| text)
            }
        };
        if !legacy && !text.is_empty() {
            self.executions
                .previews
                .lock()
                .unwrap()
                .insert(id.into(), text.clone());
        }
        Ok(text)
    }

    pub(crate) fn list(&self, params: &Value) -> Result<Value> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let scope = felan_json::to_string(&json!(["sessions", params["cwd"], params["root"]]));
        let cursor = params["cursor"]
            .as_str()
            .map(|t| {
                URL_SAFE_NO_PAD
                    .decode(t)
                    .ok()
                    .and_then(|b| felan_json::parse(std::str::from_utf8(&b).ok()?).ok())
                    .filter(|v| v[0] == scope && v[1].as_i64().is_some() && v[2].is_string())
                    .ok_or_else(|| reject("resync_required"))
            })
            .transpose()?;
        let mut rows = {
            let store = self.input.store.lock().unwrap();
            if let Some(root) = params["root"].as_str() {
                store.session_metadatas_for_root(root)?
            } else {
                store.session_metadatas()?
            }
        };
        if params.get("root").is_none() {
            rows.extend(self.legacy_rows(&rows, None)?);
        }
        let cwd = params["cwd"].as_str().map(|p| {
            self.input
                .owner
                .target()
                .canonical(std::path::Path::new(p))
                .unwrap_or_else(|_| p.into())
        });
        rows.retain(|r| {
            r.get("deletedAt").is_none()
                && r["draft"] != true
                && cwd
                    .as_deref()
                    .is_none_or(|p| p.to_str() == r["cwd"].as_str())
                && params.get("root").is_none_or(|v| v == &r["root"])
        });
        let activity = |r: &Value| {
            r["activityAt"]
                .as_i64()
                .or(r["updatedAt"].as_i64())
                .unwrap_or_default()
        };
        rows.sort_by(|a, b| {
            activity(b)
                .cmp(&activity(a))
                .then(a["id"].as_str().cmp(&b["id"].as_str()))
        });
        let mut entries = vec![];
        let mut next = None;
        let mut size = 0;
        let limit = params["limit"]
            .as_u64()
            .unwrap_or(felan_protocol::limits::PAGE_ENTRIES as u64);
        for r in rows {
            let id = r["id"].as_str().unwrap();
            let at = activity(&r);
            if cursor.as_ref().is_some_and(|c| {
                at > c[1].as_i64().unwrap()
                    || at == c[1].as_i64().unwrap() && id <= c[2].as_str().unwrap()
            }) {
                continue;
            }
            let mut item = json!({"session":id,"root":r["root"]});
            for k in [
                "parent",
                "cwd",
                "revision",
                "state",
                "residency",
                "title",
                "model",
            ] {
                if let Some(v) = r.get(k) {
                    item[k] = v.clone()
                }
            }
            item["lastActivity"] = json!(at);
            item["run"] = r["run"].clone();
            item["policy"] = r["policy"].clone();
            size += felan_json::to_string(&item).len();
            if entries.len() as u64 >= limit || size > felan_protocol::limits::PAGE_BYTES / 2 {
                let last: &Value = entries.last().ok_or_else(|| reject("unavailable"))?;
                next = Some(URL_SAFE_NO_PAD.encode(felan_json::to_string(&json!([
                    scope,
                    last["lastActivity"],
                    last["session"]
                ]))));
                break;
            }
            let text = self.list_preview(&r, id, &mut item)?;
            if !text.is_empty() {
                item["preview"] = json!(text);
            }
            entries.push(item);
        }
        let mut result = json!({"entries":entries});
        if let Some(token) = next {
            result["cursor"] = json!(token)
        }
        Ok(result)
    }
}

#[cfg(test)]
mod prompt_order_tests {
    use super::*;

    #[tokio::test]
    async fn codemode_prompt_reply_order_matches_pi() {
        let recorded = felan_json::parse(include_str!("../tests/prompt-order.json")).unwrap();
        for (case, suspend) in [("immediate", false), ("gated", true)] {
            let trace = std::cell::RefCell::new(Vec::new());
            let (resume, gate) = oneshot::channel();
            let (started, worker) = oneshot::channel();
            let (reply, accepted) = oneshot::channel();
            let mut effect = std::pin::pin!(async {
                if suspend {
                    gate.await.unwrap();
                }
                trace.borrow_mut().push("worker");
                let _ = started.send(());
                accepted.await.unwrap();
            });
            let (outcome, flush) = poll_prompt_start(effect.as_mut(), worker).await;
            assert!(outcome.is_none());
            assert_eq!(flush, !trace.borrow().is_empty());
            trace.borrow_mut().push("reply");
            reply.send(()).unwrap();
            if suspend {
                resume.send(()).unwrap();
            }
            effect.await;
            assert_eq!(json!(*trace.borrow()), recorded[case]);
        }
    }
}
