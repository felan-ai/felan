use std::{
    cell::RefCell, collections::HashSet, future::Future, path::Path, pin::Pin, rc::Rc, sync::Arc,
};

use felan_client::{
    AttachOptions, ConnectionStatus, SessionClient, SessionClientOptions,
    application::client_daemon_target,
    reducer::SessionStatus,
    ui::{GENERIC_UI_CAPABILITIES, presentation_text, ui_capability},
};
use felan_protocol::{ClientKind, InteractionKind, Operation, UiCapability};
use indexmap::IndexMap;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    ServeOptions,
    daemon::{
        accepted, client_error, completed_history, internal, older_history, request, run_finished,
        stop_reason, wait_snapshot,
    },
    interactions::{Driver, Editor},
    prompt,
    rpc::{RpcError, items, text, validate},
    updates::{Updates, resolve, sanitize_error},
};

pub(crate) type Shared = Rc<RefCell<Registry>>;
pub(crate) type Job = Pin<Box<dyn Future<Output = ()>>>;

pub(crate) struct Registry {
    pub(crate) options: ServeOptions,
    pub(crate) editor: Editor,
    pub(crate) client: Option<SessionClient>,
    forms: bool,
    sessions: IndexMap<String, Active>,
    reserved: HashSet<String>,
}

struct Active {
    cwd: String,
    updates: Updates,
    lifetime: CancellationToken,
    ready: bool,
    forms: bool,
    prompt: Option<Running>,
    cancel_requested: bool,
    interactions: IndexMap<String, Pending>,
    presentations: IndexMap<String, Presentation>,
}

struct Running {
    run_id: Option<String>,
}
struct Pending {
    cancel: CancellationToken,
    submitting: bool,
}
struct Presentation {
    value: Arc<Value>,
    cancel: CancellationToken,
    displayed: Option<String>,
}

impl Registry {
    pub(crate) fn new(options: ServeOptions, editor: Editor) -> Self {
        Self {
            options,
            editor,
            client: None,
            forms: false,
            sessions: IndexMap::new(),
            reserved: HashSet::new(),
        }
    }

    pub(crate) fn initialize(&mut self, params: &Value) -> Result<Value, RpcError> {
        validate(params, &[("protocolVersion", "number")])?;
        let capabilities = &params["clientCapabilities"];
        self.forms = !capabilities["elicitation"]["form"].is_null();
        let mut result = json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"close": {}}}});
        if capabilities["auth"]["terminal"] == true
            || capabilities["_meta"]["terminal-auth"] == true
        {
            result["authMethods"] = json!([{"id": "felan-terminal-login", "name": "Log in to Felan Code",
                "description": "Configure a model provider for Felan Code in an interactive terminal.", "type": "terminal", "args": ["login"]}]);
        }
        result["agentInfo"] =
            json!({"name": "felan", "title": "Felan Code", "version": self.options.client_version});
        Ok(result)
    }

    fn prepare_client(&mut self) -> Result<SessionClient, RpcError> {
        if let Some(client) = &self.client {
            return Ok(client.clone());
        }
        let target = client_daemon_target(&self.options.runtime).map_err(client_error)?;
        let mut options =
            SessionClientOptions::new(target, &self.options.client_version, ClientKind::Acp);
        options.expected_daemon_version = self.options.expected_daemon_version.clone();
        options.expected_composition = self.options.expected_composition.clone();
        options.launch = self.options.launch.clone();
        options.interaction_kinds = vec![InteractionKind::ToolApproval];
        if self.forms {
            options.interaction_kinds.extend([
                InteractionKind::Select,
                InteractionKind::Confirm,
                InteractionKind::Input,
                InteractionKind::Editor,
                InteractionKind::Form,
                InteractionKind::Dependency,
            ]);
        }
        options.capabilities = GENERIC_UI_CAPABILITIES
            .iter()
            .copied()
            .filter(|cap| self.forms || *cap != UiCapability::UiAction)
            .collect();
        let client = SessionClient::new(options).map_err(client_error)?;
        self.client = Some(client.clone());
        Ok(client)
    }

    pub(crate) fn report(&self, message: &str) {
        if let Some(write) = &self.options.write_diagnostic {
            write(message);
        }
    }

    pub(crate) fn observe(shared: &Shared) -> Vec<Job> {
        let mut registry = shared.borrow_mut();
        let Some(client) = registry.client.clone() else {
            return Vec::new();
        };
        let editor = registry.editor.clone();
        let host_handler = registry
            .sessions
            .iter()
            .find(|(_, active)| active.ready)
            .map(|(id, _)| id.clone());
        let capabilities = client.capabilities();
        let interactions = if capabilities.is_some() && !registry.sessions.is_empty() {
            client.get_interactions(true)
        } else {
            Vec::new()
        };
        let mut jobs: Vec<Job> = Vec::new();
        let mut diagnostic = None;
        let mut updates = Vec::new();
        for (session, active) in &mut registry.sessions {
            if !active.ready {
                continue;
            }
            let forms = active.forms;
            let driver = || Driver {
                editor: editor.clone(),
                session: session.clone(),
            };
            let live = client.status() == ConnectionStatus::Ready
                && client.with_attachment(session, |attachment| {
                    let Some(attachment) =
                        attachment.filter(|a| a.state.status == SessionStatus::Live)
                    else {
                        return false;
                    };
                    let Some(snapshot) = &attachment.state.snapshot else {
                        return false;
                    };
                    if let Err(error) =
                        active
                            .updates
                            .observe(snapshot, &active.cwd, &mut |update| {
                                updates.push((session.as_str(), update))
                            })
                    {
                        diagnostic = Some(error.message_ref().to_string());
                    }
                    let values = items(&snapshot["presentation"]);
                    active.presentations.retain(|id, previous| {
                        let exists = values.iter().any(|value| value["id"] == id.as_str());
                        if !exists {
                            previous.cancel.cancel();
                        }
                        exists
                    });
                    for value in values {
                        let kind = text(&value["kind"]);
                        let Some(cap) = ui_capability(kind) else {
                            continue;
                        };
                        let id = text(&value["id"]);
                        let previous = active.presentations.get(id);
                        if previous.is_some_and(|previous| previous.value.as_ref() == value) {
                            continue;
                        }
                        let passive = if kind == "status" || items(&value["actions"]).is_empty() {
                            presentation_text(value).ok()
                        } else {
                            None
                        };
                        let displayed = previous.and_then(|previous| previous.displayed.as_deref());
                        let same = passive.is_some() && displayed == passive.as_deref();
                        if let Some(previous) = previous {
                            previous.cancel.cancel();
                        }
                        let value = Arc::new(value.clone());
                        let cancel = active.lifetime.child_token();
                        active.presentations.insert(
                            id.into(),
                            Presentation {
                                value: Arc::clone(&value),
                                cancel: cancel.clone(),
                                displayed: passive,
                            },
                        );
                        if same {
                            continue;
                        }
                        let interactive = forms
                            && capabilities.as_ref().is_some_and(|hello| {
                                hello.capabilities.as_ref().is_some_and(|caps| {
                                    caps.contains(&cap) && caps.contains(&UiCapability::UiAction)
                                }) && hello.operations.iter().any(|op| op == "ui.action")
                            });
                        let driver = driver();
                        let client = client.clone();
                        let state = Rc::clone(shared);
                        jobs.push(Box::pin(async move {
                            match driver.presentation(&value, interactive, &cancel).await {
                                Ok(Some(action))
                                    if !cancel.is_cancelled()
                                        && client.status() == ConnectionStatus::Ready =>
                                {
                                    if let Err(error) = request(
                                        &client,
                                        Operation::UiAction,
                                        action,
                                        Some(&driver.session),
                                    )
                                    .await
                                    .and_then(|result| accepted(&result).map(|_| ()))
                                    {
                                        state.borrow().report(error.message_ref());
                                    }
                                }
                                Err(error) if !cancel.is_cancelled() => {
                                    state.borrow().report(&sanitize_error(&error.message))
                                }
                                _ => {}
                            }
                        }));
                    }
                    true
                });
            if !live {
                active.interactions.retain(|_, pending| {
                    if !pending.submitting {
                        pending.cancel.cancel();
                    }
                    pending.submitting
                });
                for (_, previous) in active.presentations.drain(..) {
                    previous.cancel.cancel();
                }
                continue;
            }
            let waiting = |item: &&Value| {
                let scope = &item["scope"];
                let handled = if scope["kind"] == "host" {
                    host_handler.as_ref() == Some(session)
                } else {
                    scope["session"] == session.as_str()
                };
                handled
                    && capabilities.as_ref().is_some_and(|hello| {
                        hello
                            .interaction_kinds
                            .iter()
                            .any(|kind| kind.as_str() == text(&item["request"]["kind"]))
                    })
            };
            active.interactions.retain(|id, pending| {
                let exists = interactions
                    .iter()
                    .filter(waiting)
                    .any(|item| item["id"] == id.as_str());
                if !exists && !pending.submitting {
                    pending.cancel.cancel();
                }
                exists || pending.submitting
            });
            for interaction in interactions.iter().filter(waiting) {
                let id = text(&interaction["id"]);
                if active.interactions.contains_key(id) || active.interactions.len() >= 32 {
                    continue;
                }
                let tool_id = if interaction["request"]["kind"] == "tool_approval" {
                    match active
                        .updates
                        .tool_id(text(&interaction["request"]["toolCallId"]))
                    {
                        Ok(id) => Some(id.to_owned()),
                        Err(error) => {
                            diagnostic = Some(error.message_ref().to_string());
                            continue;
                        }
                    }
                } else {
                    None
                };
                let cancel = active.lifetime.child_token();
                active.interactions.insert(
                    id.into(),
                    Pending {
                        cancel: cancel.clone(),
                        submitting: false,
                    },
                );
                let driver = driver();
                let client = client.clone();
                let state = Rc::clone(shared);
                let interaction = interaction.clone();
                jobs.push(Box::pin(async move {
                    answer(&state, &client, driver, interaction, tool_id, forms, cancel).await;
                }));
            }
        }
        editor.cancel_ready();
        for (session, update) in updates {
            editor.update(session, update);
        }
        if let Some(diagnostic) = &diagnostic {
            registry.report(diagnostic);
        }
        jobs
    }

    pub(crate) fn shutdown(&mut self) -> Option<SessionClient> {
        for (_, active) in self.sessions.drain(..) {
            active.lifetime.cancel();
        }
        self.client.take()
    }
}

async fn answer(
    state: &Shared,
    client: &SessionClient,
    driver: Driver,
    interaction: Value,
    tool_id: Option<String>,
    forms: bool,
    cancel: CancellationToken,
) {
    let answer = match driver
        .answer(&interaction, tool_id.as_deref(), forms, &cancel)
        .await
    {
        Ok(Some(answer)) => answer,
        Err(error) if !cancel.is_cancelled() => {
            state.borrow().report(&sanitize_error(&error.message));
            return;
        }
        _ => return,
    };
    if cancel.is_cancelled() || client.status() != ConnectionStatus::Ready {
        return;
    }
    let id = text(&interaction["id"]);
    if !client.get_interactions(true).iter().any(|current| {
        current["id"] == id
            && ["request", "scope", "authority"]
                .iter()
                .all(|field| current[field] == interaction[field])
    }) {
        return;
    }
    if let Some(pending) = state
        .borrow_mut()
        .sessions
        .get_mut(&driver.session)
        .and_then(|a| a.interactions.get_mut(id))
    {
        pending.submitting = true;
    }
    let scope = &interaction["scope"];
    let session = (scope["kind"] == "session").then(|| text(&scope["session"]));
    let result = request(
        client,
        Operation::InteractionAnswer,
        json!({"interactionId": id, "answer": answer}),
        session,
    )
    .await;
    let mut registry = state.borrow_mut();
    if let Some(pending) = registry
        .sessions
        .get_mut(&driver.session)
        .and_then(|a| a.interactions.get_mut(id))
    {
        pending.submitting = false;
    }
    if let Err(error) = result.and_then(|result| accepted(&result).map(|_| ()))
        && !cancel.is_cancelled()
    {
        registry.report(error.message_ref());
    }
}

pub(crate) async fn dispatch(
    state: &Shared,
    method: &str,
    params: &Value,
) -> Result<Value, RpcError> {
    match method {
        "initialize" => state.borrow_mut().initialize(params),
        "session/new" => {
            validate(params, &[("cwd", "string"), ("mcpServers", "array")])?;
            let cwd = check_cwd(params)?;
            let client = connect(state).await?;
            let response = request(
                &client,
                Operation::SessionsCreate,
                json!({"cwd": cwd, "requirePolicy": "acp-strict"}),
                None,
            )
            .await?;
            let id = text(&accepted(&response)?["sessionId"]);
            attach(state, &client, id, cwd).await?;
            Ok(json!({"sessionId": id}))
        }
        "session/load" => {
            validate(
                params,
                &[
                    ("cwd", "string"),
                    ("sessionId", "string"),
                    ("mcpServers", "array"),
                ],
            )?;
            let id = text(&params["sessionId"]);
            {
                let mut registry = state.borrow_mut();
                if registry.sessions.contains_key(id) || !registry.reserved.insert(id.into()) {
                    return Err(RpcError::invalid_params(
                        "Session is already active or loading",
                        Some(json!({"sessionId": id})),
                    ));
                }
            }
            let result = async {
                let client = connect(state).await?;
                attach(state, &client, id, check_cwd(params)?).await?;
                Ok(json!({}))
            }
            .await;
            state.borrow_mut().reserved.remove(id);
            result
        }
        "session/close" | "session/prompt" | "session/cancel" => {
            validate(params, &[("sessionId", "string")])?;
            let id = text(&params["sessionId"]);
            match method {
                "session/close" => {
                    let (client, active) = {
                        let mut registry = state.borrow_mut();
                        let active = registry
                            .sessions
                            .shift_remove(id)
                            .ok_or_else(|| RpcError::resource(id))?;
                        (registry.client.clone(), active)
                    };
                    active.lifetime.cancel();
                    let client =
                        client.ok_or_else(|| internal("Session connection is unavailable"))?;
                    accepted(client.detach(id).await.map_err(client_error)?.as_ref())?;
                    Ok(json!({}))
                }
                "session/prompt" => {
                    validate(params, &[("prompt", "array")])?;
                    run_prompt(state, id, &params["prompt"]).await
                }
                _ => {
                    cancel_prompt(state, id).await?;
                    Ok(json!({}))
                }
            }
        }
        _ => Err(RpcError::missing(method)),
    }
}

async fn connect(state: &Shared) -> Result<SessionClient, RpcError> {
    let client = state.borrow_mut().prepare_client()?;
    if client.status() != ConnectionStatus::Ready {
        client.connect().await.map_err(client_error)?;
    }
    Ok(client)
}

fn check_cwd(params: &Value) -> Result<String, RpcError> {
    let cwd = text(&params["cwd"]);
    if !Path::new(cwd).is_absolute() {
        return Err(RpcError::invalid_params(
            "cwd must be an absolute path",
            Some(json!({"cwd": cwd})),
        ));
    }
    if !items(&params["additionalDirectories"]).is_empty() {
        return Err(RpcError::invalid_params(
            "Additional directories are not supported",
            None,
        ));
    }
    Ok(resolve(cwd, ""))
}

async fn attach(
    state: &Shared,
    client: &SessionClient,
    id: &str,
    cwd: String,
) -> Result<(), RpcError> {
    let lifetime = CancellationToken::new();
    let result = async {
        let response = client
            .attach(
                id,
                AttachOptions {
                    require_acp_strict: true,
                    session_dir: None,
                },
            )
            .await
            .map_err(client_error)?;
        let snapshot = &accepted(&response)?["snapshot"];
        let snapshot_cwd = text(&snapshot["cwd"]);
        let same = if cfg!(windows) {
            resolve(snapshot_cwd, "").to_lowercase() == cwd.to_lowercase()
        } else {
            resolve(snapshot_cwd, "") == cwd
        };
        if !same {
            return Err(RpcError::invalid_params(
                "Session cwd does not match the persisted session",
                Some(json!({"sessionId": id, "cwd": cwd})),
            ));
        }
        let forms = state.borrow().forms;
        state.borrow_mut().sessions.insert(
            id.into(),
            Active {
                cwd,
                updates: Updates::default(),
                lifetime: lifetime.clone(),
                ready: false,
                forms,
                prompt: None,
                cancel_requested: false,
                interactions: IndexMap::new(),
                presentations: IndexMap::new(),
            },
        );
        let older = older_history(client, id, &snapshot["history"]).await?;
        let mut registry = state.borrow_mut();
        let editor = registry.editor.clone();
        let active = registry
            .sessions
            .get_mut(id)
            .ok_or_else(|| internal("Session detached while loading"))?;
        if lifetime.is_cancelled() {
            return Err(internal("Session detached while loading"));
        }
        let mut send = |update| editor.update(id, update);
        for history in older
            .iter()
            .rev()
            .map(|response| &response["result"])
            .chain(std::iter::once(&snapshot["history"]))
        {
            for message in items(&history["entries"]) {
                active.updates.message(message, &active.cwd, &mut send)?;
            }
        }
        active.ready = true;
        client.with_attachment(id, |attachment| {
            if let Some(snapshot) = attachment
                .filter(|item| item.state.status == SessionStatus::Live)
                .and_then(|item| item.state.snapshot.as_ref())
            {
                active.updates.observe(snapshot, &active.cwd, &mut send)?;
            }
            Ok(())
        })
    }
    .await;
    if result.is_err() {
        lifetime.cancel();
        state.borrow_mut().sessions.shift_remove(id);
        if client.with_attachment(id, |item| item.is_some()) {
            let _ = client.detach(id).await;
        }
    }
    result
}

async fn run_prompt(state: &Shared, id: &str, blocks: &Value) -> Result<Value, RpcError> {
    let (client, lifetime, prompt) = {
        let mut registry = state.borrow_mut();
        let client = registry.client.clone();
        let active = registry
            .sessions
            .get_mut(id)
            .ok_or_else(|| RpcError::resource(id))?;
        let data = || Some(json!({"sessionId": id}));
        if !active.ready {
            return Err(RpcError::invalid_request(
                "Session is still loading",
                data(),
            ));
        }
        if active.prompt.is_some() {
            return Err(RpcError::invalid_request(
                "Only one prompt may run per session",
                data(),
            ));
        }
        let prompt = prompt::prepare(blocks)?;
        active.cancel_requested = false;
        active.prompt = Some(Running { run_id: None });
        (
            client.ok_or_else(|| internal("Session connection is unavailable"))?,
            active.lifetime.clone(),
            prompt,
        )
    };
    let result = async {
        let response = request(
            &client,
            Operation::Prompt,
            json!({"text": prompt}),
            Some(id),
        )
        .await?;
        let run_id = text(&accepted(&response)?["runId"]);
        let cancelled = {
            let mut registry = state.borrow_mut();
            let active = registry.sessions.get_mut(id).ok_or_else(|| {
                internal("Client detached; daemon execution may still be running")
            })?;
            if let Some(prompt) = &mut active.prompt {
                prompt.run_id = Some(run_id.into());
            }
            active.cancel_requested
        };
        if cancelled {
            cancel_run(&client, id, run_id).await?;
        }
        let interrupted = wait_snapshot(&client, id, &lifetime, Some(run_id), |snapshot| {
            run_finished(snapshot, run_id).then(|| snapshot["run"]["state"] == "interrupted")
        })
        .await?;
        let history = completed_history(&client, id, &lifetime).await?;
        let mut registry = state.borrow_mut();
        let editor = registry.editor.clone();
        let active = registry
            .sessions
            .get_mut(id)
            .ok_or_else(|| internal("Client detached while waiting for session recovery"))?;
        for message in items(&history["result"]["entries"]) {
            active
                .updates
                .message(message, &active.cwd, &mut |update| {
                    editor.update(id, update)
                })?;
        }
        let reason = if interrupted || active.cancel_requested {
            "cancelled"
        } else {
            stop_reason(&history["result"])?
        };
        Ok(json!({"stopReason": reason}))
    }
    .await;
    if let Some(active) = state.borrow_mut().sessions.get_mut(id)
        && !lifetime.is_cancelled()
    {
        active.prompt = None;
    }
    result
}

async fn cancel_prompt(state: &Shared, id: &str) -> Result<(), RpcError> {
    let (client, run) = {
        let mut registry = state.borrow_mut();
        let Some(client) = registry.client.clone() else {
            return Ok(());
        };
        let Some(active) = registry.sessions.get_mut(id) else {
            return Ok(());
        };
        active.cancel_requested = true;
        let run = active
            .prompt
            .as_ref()
            .and_then(|prompt| prompt.run_id.clone())
            .or_else(|| {
                client.with_attachment(id, |item| {
                    item.and_then(|a| a.state.snapshot.as_ref())
                        .and_then(|snapshot| snapshot["run"]["id"].as_str())
                        .map(str::to_owned)
                })
            });
        (client, run)
    };
    if let Some(run) = run {
        cancel_run(&client, id, &run).await?;
    }
    Ok(())
}

async fn cancel_run(client: &SessionClient, id: &str, run: &str) -> Result<(), RpcError> {
    accepted(
        request(client, Operation::Cancel, json!({"runId": run}), Some(id))
            .await?
            .as_ref(),
    )?;
    Ok(())
}
