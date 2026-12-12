mod records;
#[cfg(test)]
#[path = "../tests/executions/residency.rs"]
pub(crate) mod residency_tests;

use crate::{
    Error, Result,
    commands::reject,
    registry::{Entry, Registry},
    session_lifecycle::OpenTarget,
};
use felan_extension::{
    Delivery, MessageOptions,
    hooks::CustomMessage,
    services::{
        Execution, ExecutionInput, ExecutionState, Page, PageOptions, SessionError,
        SessionErrorCode as Code, SessionRef, SessionResult, SessionsEvent,
    },
};
use felan_models::CancellationToken;
use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, Weak, atomic::Ordering},
    time::Duration,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::{Mutex as AsyncMutex, watch};
use uuid::Uuid;

const COMPLETION: &str = "felan-execution-completion";
const COMPLETION_RETRY: Duration = Duration::from_millis(100);
const SYNTHESIS: &str = "Stop using tools. Summarize the work completed, findings, and any remaining uncertainty in a concise final response.";
const PROMPT_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    concurrency: usize,
    depth: usize,
}
impl Limits {
    pub(crate) fn from_settings(settings: &Value) -> Self {
        let limits = &settings["felanSubagents"];
        let bounded = |key: &str, fallback, max: f64| {
            limits[key]
                .as_f64()
                .filter(|n| n.fract() == 0.)
                .map_or(fallback, |n| n.clamp(1., max) as usize)
        };
        Self {
            concurrency: bounded("concurrency", 10, 32.),
            depth: bounded("maxDepth", 3, 10.),
        }
    }
}
impl Default for Limits {
    fn default() -> Self {
        Self::from_settings(&Value::Null)
    }
}

type Listener = Arc<dyn Fn(SessionsEvent) + Send + Sync>;
struct Job {
    root: String,
    stop: CancellationToken,
    done: watch::Receiver<bool>,
    turns: u64,
}

struct QueuedDelivery {
    id: String,
    binding: Weak<Entry>,
}

#[derive(Clone, Copy)]
enum ExecutionStart {
    Queued { concurrency: usize },
    Held { turns: u64 },
}

pub(crate) struct Executions {
    control: AsyncMutex<()>,
    jobs: Mutex<IndexMap<String, Job>>,
    listeners: Arc<Mutex<IndexMap<Uuid, (String, Listener)>>>,
    deliveries: Mutex<IndexMap<String, QueuedDelivery>>,
    summaries: records::Summaries,
    pub(crate) previews: Mutex<HashMap<String, String>>,
    key: [u8; 32],
}
impl Default for Executions {
    fn default() -> Self {
        Self {
            control: Default::default(),
            jobs: Default::default(),
            listeners: Default::default(),
            deliveries: Default::default(),
            summaries: Default::default(),
            previews: Default::default(),
            key: rand::random(),
        }
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn stamp() -> String {
    let t = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    )
}
fn error(code: Code) -> SessionError {
    SessionError::new(code, None)
}
fn failure(code: Code, name: &str, message: &str) -> SessionError {
    SessionError::new(code, Some(format!("{name}: {message}")))
}
fn unavailable(e: impl ToString) -> SessionError {
    SessionError::new(Code::Unavailable, Some(e.to_string()))
}
pub(crate) fn command_error(e: SessionError) -> Error {
    reject(match e.code {
        Code::Stale => "resync_required",
        Code::Inaccessible => "forbidden",
        Code::Unavailable | Code::Unsupported => "unavailable",
        Code::Invalid | Code::Oversize => "invalid_request",
    })
}
pub(super) fn check_signal(signal: Option<&CancellationToken>) -> SessionResult<()> {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(unavailable("Session request aborted."));
    }
    Ok(())
}

impl Registry {
    fn execution_rows(&self, parent: &str, nested: bool) -> Result<Vec<Value>> {
        let store = self.input.store.lock().unwrap();
        let session = store.session_metadata(parent)?;
        let all: Vec<_> = store
            .session_metadatas_for_root(text(&session["root"]))?
            .into_iter()
            .filter(|r| r.get("execution").is_some() && r.get("deletedAt").is_none())
            .collect();
        let mut ids = std::collections::HashSet::from([parent.to_owned()]);
        if nested {
            loop {
                let size = ids.len();
                for r in &all {
                    let id = text(&r["id"]);
                    if ids.contains(text(&r["parent"])) && !ids.contains(id) {
                        ids.insert(id.to_owned());
                    }
                }
                if ids.len() == size {
                    break;
                }
            }
        }
        let mut rows: Vec<_> = all
            .into_iter()
            .filter(|row| ids.contains(text(&row["parent"])))
            .collect();
        rows.sort_by(|a, b| {
            text(&a["execution"]["createdAt"]).cmp(text(&b["execution"]["createdAt"]))
        });
        Ok(rows)
    }

    fn direct_execution(&self, parent: &str, id: &str) -> SessionResult<Value> {
        self.input
            .store
            .lock()
            .unwrap()
            .find_session_metadata(id)
            .map_err(unavailable)?
            .filter(|r| {
                r["parent"] == parent
                    && r.get("execution").is_some()
                    && r.get("deletedAt").is_none()
            })
            .ok_or_else(|| error(Code::Inaccessible))
    }

    fn execution_entry(&self, id: &str) -> SessionResult<Arc<Entry>> {
        self.check().map_err(unavailable)?;
        self.entry(id).map_err(unavailable)
    }

    pub(crate) fn execution_read(
        &self,
        parent: &str,
        id: &str,
        acknowledge: bool,
    ) -> SessionResult<Execution> {
        self.execution_entry(parent)?;
        let row = self.direct_execution(parent, id)?;
        let result = records::view(self, &row);
        if acknowledge && row["execution"]["completionPending"] == true {
            self.acknowledge_execution_completion(&row)
                .map_err(unavailable)?;
        }
        Ok(result)
    }

    pub(crate) fn execution_list(
        &self,
        parent: &str,
        nested: bool,
        opts: PageOptions,
    ) -> SessionResult<Page<Execution>> {
        check_signal(opts.signal.as_ref())?;
        self.execution_entry(parent)?;
        let rows = self.execution_rows(parent, nested).map_err(unavailable)?;
        records::page(parent, &self.executions.key, nested, &rows, opts, |row| {
            records::view(self, row)
        })
    }

    pub(crate) fn execution_query(&self, req: &Value) -> Result<Value> {
        let parent = text(&req["session"]);
        let params = &req["params"];
        if req["op"] == "executions.read" {
            let item = self
                .execution_read(parent, text(&params["executionId"]), false)
                .map_err(command_error)?;
            return Ok(records::wire(&item));
        }
        let page = self
            .execution_list(
                parent,
                params["includeDescendants"] == true,
                PageOptions {
                    cursor: params["cursor"].as_str().map(str::to_owned),
                    limit: params["limit"].as_u64().map(|v| v as u32),
                    signal: None,
                },
            )
            .map_err(command_error)?;
        let mut result = json!({"items":page.items.iter().map(records::wire).collect::<Vec<_>>()});
        if let Some(cursor) = page.next_cursor {
            result["nextCursor"] = cursor.into();
        }
        Ok(result)
    }

    pub(crate) fn subscribe_executions(
        &self,
        parent: &str,
        listener: Listener,
    ) -> Box<dyn Fn() + Send + Sync> {
        let id = Uuid::new_v4();
        let listeners = self.executions.listeners.clone();
        listeners
            .lock()
            .unwrap()
            .insert(id, (parent.into(), listener));
        Box::new(move || {
            listeners.lock().unwrap().shift_remove(&id);
        })
    }

    fn publish_executions(&self, root: &str, id: &str) -> Result<()> {
        for (sid, entry) in self.residents() {
            entry.projection.with_state(|p, _, store| {
                if store.session_metadata(&sid)?["root"] == root {
                    let generation = hex::encode(Sha256::digest(Uuid::new_v4().as_bytes()));
                    p.set_executions_generation(store, &generation)?;
                }
                Ok(())
            })?;
        }
        let mut parents = Vec::new();
        let store = self.input.store.lock().unwrap();
        let mut row = store.session_metadata(id)?;
        while let Some(parent) = row["parent"].as_str() {
            parents.push(parent.to_owned());
            row = store.session_metadata(parent)?;
        }
        drop(store);
        let listeners = self
            .executions
            .listeners
            .lock()
            .unwrap()
            .values()
            .filter(|(parent, _)| parents.contains(parent))
            .map(|(_, f)| f.clone())
            .collect::<Vec<_>>();
        for listener in listeners {
            listener(SessionsEvent::Execution(id.into()));
        }
        Ok(())
    }

    fn update_execution(&self, row: &Value, execution: Value) -> Result<()> {
        let id = text(&row["id"]);
        self.with_revision_store(id, |store, entry| {
            let commit = store.update_session(id, json!({"execution":execution}))?;
            if let Some(e) = entry {
                self.publish_revisioned(e, json!({"v":1,"session":id,"rev":commit.value["revision"],"change":{"type":"run.updated","run":commit.value["run"]}}))?;
            }
            Ok(())
        })?;
        self.publish_executions(text(&row["root"]), id)
    }

    pub(crate) async fn create_execution(
        self: &Arc<Self>,
        parent: &str,
        input: ExecutionInput,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        let owner = self.session_owner(parent).map_err(unavailable)?;
        match owner {
            Some(owner) if owner.is_remote() => {
                let registry = self.clone();
                let parent = parent.to_owned();
                let signal = signal.cloned();
                let runtime = owner.runtime();
                runtime
                    .spawn(async move {
                        let _owner = owner;
                        registry
                            .create_execution_here(&parent, input, signal.as_ref())
                            .await
                    })
                    .await
                    .map_err(unavailable)?
            }
            _owner => self.create_execution_here(parent, input, signal).await,
        }
    }

    async fn create_execution_here(
        self: &Arc<Self>,
        parent: &str,
        input: ExecutionInput,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        check_signal(signal)?;
        records::validate(&input)?;
        let _lane = self.executions.control.lock().await;
        let _opening = self.opening.lock().await;
        check_signal(signal)?;
        let entry = self.execution_entry(parent)?;
        if self.draining.load(Ordering::Acquire)
            || entry.cancelling.load(Ordering::Acquire)
            || entry.closing.load(Ordering::Acquire)
        {
            return Err(error(Code::Unavailable));
        }
        let (root, owner) = {
            let store = self.input.store.lock().unwrap();
            let owner = store.session_metadata(parent).map_err(unavailable)?;
            if owner["execution"].get("completedAt").is_some() {
                return Err(failure(
                    Code::Inaccessible,
                    "parent_unavailable",
                    "Parent execution is no longer active",
                ));
            }
            if owner["execution"]["request"]["allowChildren"] == false {
                return Err(failure(
                    Code::Invalid,
                    "depth_exceeded",
                    "Parent does not allow child executions",
                ));
            }
            let mut row = owner.clone();
            let mut depth = 0;
            while let Some(parent) = row["parent"].as_str() {
                depth += 1;
                if depth >= entry.execution_limits.depth {
                    return Err(failure(
                        Code::Invalid,
                        "depth_exceeded",
                        "Maximum execution depth reached",
                    ));
                }
                row = store.session_metadata(parent).map_err(unavailable)?;
            }
            (row, owner)
        };
        let ctx = entry.engine.context();
        let models = ctx.model_registry.ok_or_else(|| error(Code::Unavailable))?;
        let model = if let Some(m) = &input.model {
            let found = models.find(&m.provider, &m.id);
            if found.is_none()
                || !models
                    .has_configured_auth(&m.provider)
                    .await
                    .map_err(unavailable)?
            {
                return Err(failure(
                    Code::Invalid,
                    "unsupported_model",
                    "The requested model is unavailable or unauthenticated",
                ));
            }
            found
        } else {
            None
        };
        if let Some(t) = input.thinking.as_deref().filter(|t| *t != "off")
            && model
                .as_ref()
                .is_none_or(|m| !m.reasoning || felan_models::clamp_thinking_level(m, t) != t)
        {
            return Err(failure(
                Code::Invalid,
                "unsupported_thinking",
                "The resolved model does not support the requested thinking level",
            ));
        }
        let request = records::request(&input);
        let child = json!({"root":root["id"],"parent":parent,"execution":{"request":request,"createdAt":stamp(),"deliveryId":Uuid::new_v4().to_string(),"completionPending":false}});
        let path = Path::new(text(&root["piPath"]));
        let mut params = json!({"cwd":root["cwd"],"sessionDir":path.parent()});
        if let Some(config) = root["profile"].get("extensionConfigOverrides") {
            params["profile"] = json!({"extensionConfigOverrides":config});
        }
        if let Some(m) = input.model {
            params["model"] = json!(m);
        }
        if let Some(t) = input.thinking {
            params["thinking"] = t.into();
        }
        let id = self
            .open(&params, OpenTarget::Child(&child))
            .await
            .map_err(unavailable)?;
        let row = self.direct_execution(parent, &id)?;
        if check_signal(signal).is_err()
            || owner["state"] != "open"
            || entry.cancelling.load(Ordering::Acquire)
            || entry.closing.load(Ordering::Acquire)
        {
            self.finish_execution(
                &row,
                "cancelled",
                Some(("host_shutdown", "Execution startup was interrupted")),
            )
            .map_err(unavailable)?;
            return Err(failure(
                Code::Invalid,
                "invalid_request",
                "Execution startup was aborted",
            ));
        }
        let result = records::view(self, &row);
        entry
            .projection
            .with_state(|p, v, s| p.refresh(v, s))
            .map_err(unavailable)?;
        if owner.get("parent").is_some() {
            entry.flush().await.map_err(unavailable)?;
            let outputs = entry
                .attachments
                .clients()
                .values()
                .map(|(out, _)| out.clone())
                .collect::<Vec<_>>();
            for output in outputs {
                output.flush_ready(None).await;
            }
        }
        self.publish_executions(text(&root["id"]), &id)
            .map_err(unavailable)?;
        self.start_queued(text(&root["id"])).map_err(unavailable)?;
        Ok(result)
    }

    fn start_queued(self: &Arc<Self>, root: &str) -> Result<()> {
        if self.draining.load(Ordering::Acquire) {
            return Ok(());
        }
        let concurrency = self
            .entry(root)
            .map_or_else(|_| Limits::default(), |entry| entry.execution_limits)
            .concurrency;
        let rows = self.execution_rows(root, true)?;
        for row in rows {
            let id = text(&row["id"]);
            let execution = &row["execution"];
            if execution.get("startedAt").is_some() || execution.get("completedAt").is_some() {
                continue;
            }
            let Ok(parent) = self.entry(text(&row["parent"])) else {
                continue;
            };
            if parent.cancelling.load(Ordering::Acquire) || parent.closing.load(Ordering::Acquire) {
                continue;
            }
            let Ok(entry) = self.entry(id) else { continue };
            self.spawn_execution(&row, entry, ExecutionStart::Queued { concurrency })?;
        }
        Ok(())
    }

    pub(crate) fn held_execution_turns(&self, id: &str) -> Option<u64> {
        self.executions
            .jobs
            .lock()
            .unwrap()
            .get(id)
            .map(|job| job.turns + 1)
    }

    pub(crate) fn resume_held_execution(
        self: &Arc<Self>,
        id: &str,
        entry: Arc<Entry>,
        turns: u64,
    ) -> Result<()> {
        let row = self.input.store.lock().unwrap().session_metadata(id)?;
        self.spawn_execution(&row, entry, ExecutionStart::Held { turns })
    }

    pub(crate) fn abandon_held_execution(self: &Arc<Self>, id: &str) -> Result<()> {
        let row = self.input.store.lock().unwrap().session_metadata(id)?;
        if row
            .get("execution")
            .is_some_and(|e| e.get("completedAt").is_none())
            && !self.executions.jobs.lock().unwrap().contains_key(id)
        {
            self.finish_execution(
                &row,
                "cancelled",
                Some((
                    "host_shutdown",
                    "Execution was interrupted by daemon restart.",
                )),
            )?;
        }
        Ok(())
    }

    fn spawn_execution(
        self: &Arc<Self>,
        row: &Value,
        entry: Arc<Entry>,
        start: ExecutionStart,
    ) -> Result<()> {
        let id = text(&row["id"]);
        let root = text(&row["root"]);
        let held_turns = match start {
            ExecutionStart::Held { turns } => Some(turns),
            ExecutionStart::Queued { .. } => None,
        };
        let stop = CancellationToken::new();
        let (done, receiver) = watch::channel(false);
        {
            let mut jobs = self.executions.jobs.lock().unwrap();
            if jobs.contains_key(id) {
                return if held_turns.is_some() {
                    Err(Error::new("busy", "Execution is already running."))
                } else {
                    Ok(())
                };
            }
            if let ExecutionStart::Queued { concurrency } = start
                && jobs.values().filter(|job| job.root == root).count() >= concurrency
            {
                return Ok(());
            }
            jobs.insert(
                id.into(),
                Job {
                    root: root.into(),
                    stop: stop.clone(),
                    done: receiver,
                    turns: held_turns.unwrap_or(0),
                },
            );
        }
        let mut execution = row["execution"].clone();
        if held_turns.is_none() {
            execution["startedAt"] = stamp().into();
            if let Err(e) = self.update_execution(row, execution.clone()) {
                self.executions.jobs.lock().unwrap().shift_remove(id);
                return Err(e);
            }
        }
        let registry = self.clone();
        let id = id.to_owned();
        let root = root.to_owned();
        entry.busy.store(true, Ordering::Release);
        entry.run_done.send_replace(false);
        tokio::spawn(async move {
            let result = registry
                .run_execution(&id, &entry, &execution, stop, held_turns)
                .await;
            registry.executions.jobs.lock().unwrap().shift_remove(&id);
            done.send_replace(true);
            entry.run_done.send_replace(true);
            if let Err(e) = result.and_then(|()| registry.start_queued(&root)) {
                registry.fenced.store(true, Ordering::Release);
                eprintln!(
                    "Execution failed to settle: {}",
                    crate::admission::diagnostic_message(&e.message)
                );
            }
        });
        Ok(())
    }

    async fn run_execution(
        self: &Arc<Self>,
        id: &str,
        entry: &Arc<Entry>,
        execution: &Value,
        stop: CancellationToken,
        held_turns: Option<u64>,
    ) -> Result<()> {
        let engine = &entry.engine;
        let request = &execution["request"];
        let mut prompt = execution["message"]
            .as_str()
            .unwrap_or_else(|| text(&request["prompt"]))
            .to_owned();
        let old_tools = engine.active_tools();
        let max_turns = request["maxTurns"].as_u64();
        let reached_limit = held_turns
            .zip(max_turns)
            .is_some_and(|(turns, max)| turns >= max);
        let last_turn = held_turns
            .zip(max_turns)
            .is_some_and(|(turns, max)| turns == max.saturating_sub(1) && turns < max);
        if last_turn || held_turns.is_none() && max_turns == Some(1) {
            engine.apply_tools(&[]);
            if last_turn {
                let message = json!({"role":"user","content":[{"type":"text","text":SYNTHESIS}],"timestamp":crate::lifecycle::now()});
                entry.projection.with_state(|p, _, _| {
                    p.observe_enqueue(&message, "steer", None);
                    Ok(())
                })?;
                engine.restore_queued_message(false, message);
            } else {
                prompt.push_str("\n\n");
                prompt.push_str(SYNTHESIS);
            }
        } else if let Some(excluded) = request["excludedTools"].as_array() {
            engine.apply_tools(
                &old_tools
                    .iter()
                    .filter(|name| !excluded.iter().any(|e| e == *name))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        }
        let start = engine.read_transcript(|t| t.entries().count());
        entry.projection.with_state(|p, _, _| {
            p.set_origin(json!({"kind":"automation","source":"execution"}));
            Ok(())
        })?;
        let timer = async {
            match request["timeoutMs"].as_u64() {
                Some(ms) => {
                    let elapsed = held_turns
                        .and_then(|_| {
                            OffsetDateTime::parse(text(&execution["startedAt"]), &Rfc3339).ok()
                        })
                        .map_or(0, |started| {
                            (OffsetDateTime::now_utc() - started)
                                .whole_milliseconds()
                                .clamp(0, i128::from(ms)) as u64
                        });
                    tokio::time::sleep(Duration::from_millis(ms.saturating_sub(elapsed).max(1)))
                        .await;
                }
                None => std::future::pending().await,
            }
        };
        let mut run = std::pin::pin!(async {
            if held_turns.is_some() {
                engine
                    .continue_held_run()
                    .await
                    .map(|()| felan_engine::Submission::Handled)
            } else {
                engine.prompt(&prompt).await
            }
        });
        let result = if reached_limit || stop.is_cancelled() {
            Ok(felan_engine::Submission::Handled)
        } else {
            tokio::select! { biased;
                result = &mut run => result,
                () = stop.cancelled() => { engine.request_abort(); run.await }
                () = timer => {
                    let message = format!("Execution timed out after {} milliseconds", request["timeoutMs"]);
                    self.cancel_execution_tree(id, "timed_out", "timed_out", &message, false).await?;
                    engine.request_abort();
                    run.await
                }
            }
        };
        entry.busy.store(false, Ordering::Release);
        engine.apply_tools(&old_tools);
        if stop.is_cancelled() {
            engine.clear_queue();
        }
        if held_turns.is_some() && result.is_err() {
            let mut store = self.input.store.lock().unwrap();
            let row = store.session_metadata(id)?;
            if let Some(run) = row["run"]["id"].as_str() {
                store.interrupt_session_run(id, run)?;
            }
        }
        entry.projection.with_state(|p, v, s| {
            if !entry.held.load(Ordering::Acquire) {
                p.settle_run(s, v, s.session_metadata(id)?["run"]["id"].as_str())?;
            }
            Ok(())
        })?;
        let row = self.input.store.lock().unwrap().session_metadata(id)?;
        let finishes =
            !entry.held.load(Ordering::Acquire) && row["execution"].get("completedAt").is_none();
        if finishes {
            let response = engine.read_transcript(|t| {
                t.entries()
                    .skip(start)
                    .filter(|r| r["type"] == "message" && r["message"]["role"] == "assistant")
                    .last()
                    .map(|r| r["message"].clone())
            });
            match response.as_ref() {
                _ if reached_limit => {
                    let message =
                        format!("Execution reached its {} turn limit", request["maxTurns"]);
                    self.record_execution_outcome(
                        &row,
                        "cancelled",
                        Some(("turn_limit_reached", &message)),
                    )?;
                }
                _ if result.is_err() => self.record_execution_outcome(
                    &row,
                    "failed",
                    Some(("internal_error", "Execution failed unexpectedly")),
                )?,
                None => self.record_execution_outcome(
                    &row,
                    "failed",
                    Some((
                        "internal_error",
                        "Execution completed without an assistant response",
                    )),
                )?,
                Some(m) if m["stopReason"] == "error" => {
                    let error = crate::admission::diagnostic_message(
                        m["errorMessage"]
                            .as_str()
                            .unwrap_or("unknown provider error"),
                    );
                    let message = format!(
                        "Model request failed: {}",
                        error.chars().take(300).collect::<String>().trim()
                    );
                    self.record_execution_outcome(
                        &row,
                        "failed",
                        Some(("model_request_failed", &message)),
                    )?;
                }
                Some(m) if m["stopReason"] != "stop" => {
                    let message = format!(
                        "Execution ended without a final response ({})",
                        text(&m["stopReason"])
                    );
                    self.record_execution_outcome(
                        &row,
                        "failed",
                        Some(("internal_error", &message)),
                    )?;
                }
                Some(m) if records::result_text(m).trim().is_empty() => self
                    .record_execution_outcome(
                        &row,
                        "failed",
                        Some((
                            "internal_error",
                            "Execution completed without a final result",
                        )),
                    )?,
                Some(_) => self.record_execution_outcome(&row, "completed", None)?,
            }
        }
        entry.projection.with_state(|p, v, s| p.refresh(v, s))?;
        if finishes {
            self.deliver_completions(text(&row["parent"]), false)?;
        }
        Ok(())
    }

    fn finish_execution(
        self: &Arc<Self>,
        row: &Value,
        outcome: &str,
        failure: Option<(&str, &str)>,
    ) -> Result<()> {
        self.record_execution_outcome(row, outcome, failure)?;
        self.deliver_completions(text(&row["parent"]), false)
    }

    fn record_execution_outcome(
        &self,
        row: &Value,
        outcome: &str,
        failure: Option<(&str, &str)>,
    ) -> Result<()> {
        let mut e = row["execution"].clone();
        e.as_object_mut()
            .expect("validated execution row")
            .shift_remove("message");
        e["completedAt"] = stamp().into();
        e["outcome"] = outcome.into();
        if let Some((code, message)) = failure {
            e["error"] = json!({"code":code,"message":message});
        }
        e["completionPending"] = json!(e["request"]["notifyOnCompletion"] == true);
        self.update_execution(row, e)
    }

    pub(crate) async fn steer_execution(
        self: &Arc<Self>,
        parent: &str,
        id: &str,
        message: &str,
    ) -> SessionResult<()> {
        if message.trim().is_empty() || message.len() > 32 * 1024 {
            return Err(error(Code::Invalid));
        }
        let _lane = self.executions.control.lock().await;
        self.execution_entry(parent)?;
        let row = self.direct_execution(parent, id)?;
        let mut e = row["execution"].clone();
        if e.get("completedAt").is_some() {
            if e["outcome"] != "completed"
                && !matches!(
                    text(&e["error"]["code"]),
                    "model_request_failed" | "turn_limit_reached" | "host_shutdown"
                )
            {
                return Err(failure(
                    Code::Stale,
                    "not_steerable",
                    "Only retained completed or recoverable executions can be continued",
                ));
            }
            self.restore_execution(id).await.map_err(|_| {
                failure(
                    Code::Stale,
                    "not_steerable",
                    "The retained execution session is unavailable",
                )
            })?;
            e = json!({"request":e["request"],"createdAt":e["createdAt"],"deliveryId":Uuid::new_v4().to_string(),"completionPending":false,"message":message});
        } else if self.executions.jobs.lock().unwrap().contains_key(id)
            && self.entry(id).is_ok_and(|e| e.engine.is_streaming())
        {
            let entry = self.entry(id).map_err(unavailable)?;
            entry
                .engine
                .queue_input(
                    message,
                    felan_engine::PromptInput {
                        streaming_behavior: Some(felan_extension::hooks::StreamingBehavior::Steer),
                        ..Default::default()
                    },
                    &|message| {
                        entry
                            .projection
                            .with_state(|p, _, _| {
                                p.observe_enqueue(message, "steer", None);
                                Ok(())
                            })
                            .map_err(|e| e.message)
                    },
                )
                .await
                .map_err(unavailable)?;
            return Ok(());
        } else {
            let prompt = e["message"]
                .as_str()
                .unwrap_or_else(|| text(&e["request"]["prompt"]));
            let queued = format!("{prompt}\n\n{message}");
            if queued.len() > PROMPT_BYTES {
                return Err(failure(
                    Code::Invalid,
                    "invalid_request",
                    "Queued execution input exceeds the prompt limit",
                ));
            }
            e["message"] = queued.into();
        }
        self.update_execution(&row, e).map_err(unavailable)?;
        self.start_queued(text(&row["root"])).map_err(unavailable)
    }

    pub(crate) async fn cancel_execution(
        self: &Arc<Self>,
        parent: &str,
        id: &str,
        reason: Option<&str>,
    ) -> SessionResult<()> {
        if reason.is_some_and(|s| s.len() > 4096) {
            return Err(error(Code::Invalid));
        }
        self.execution_entry(parent)?;
        let row = self.direct_execution(parent, id)?;
        if row["execution"].get("completedAt").is_none() {
            self.cancel_execution_tree(
                id,
                "cancelled",
                "cancelled_by_parent",
                reason.unwrap_or("Cancelled by parent"),
                true,
            )
            .await
            .map_err(unavailable)?;
            self.start_queued(text(&row["root"])).map_err(unavailable)?;
        }
        Ok(())
    }

    pub(crate) async fn cancel_execution_tree(
        self: &Arc<Self>,
        id: &str,
        outcome: &str,
        code: &str,
        reason: &str,
        wait: bool,
    ) -> Result<()> {
        let mut rows = self.execution_rows(id, true)?;
        let row = self.input.store.lock().unwrap().session_metadata(id)?;
        if row.get("execution").is_some() {
            rows.insert(0, row);
        }
        let mut cancelled = Vec::new();
        for row in rows {
            let id = text(&row["id"]);
            if row["execution"].get("completedAt").is_some()
                || self.entry(id).is_ok_and(|e| e.held.load(Ordering::Acquire))
            {
                continue;
            }
            self.finish_execution(&row, outcome, Some((code, reason)))?;
            cancelled.push(id.to_owned());
        }
        for id in cancelled.iter().rev() {
            let done = self.executions.jobs.lock().unwrap().get(id).map(|job| {
                job.stop.cancel();
                job.done.clone()
            });
            if let Ok(e) = self.entry(id) {
                e.context_ui.cancel_dialogs();
            }
            if wait && let Some(mut job) = done {
                let _ = job.wait_for(|done| *done).await;
            }
        }
        Ok(())
    }

    pub(crate) async fn close_tree(self: &Arc<Self>, id: &str) -> Result<()> {
        let descendants = {
            let _opening = self.opening.lock().await;
            let children = self.execution_rows(id, true)?;
            for sid in std::iter::once(id).chain(children.iter().map(|r| text(&r["id"]))) {
                if let Ok(e) = self.entry(sid) {
                    e.closing.store(true, Ordering::Release);
                }
            }
            children
        };
        // A cancelled question must not resume the parent while child runs are still closing.
        let questions = self.cancel_session_questions(id)?;
        let cancelled = self
            .cancel_execution_tree(
                id,
                "cancelled",
                "host_shutdown",
                "Daemon execution host stopped",
                true,
            )
            .await;
        if let Ok(entry) = self.entry(id) {
            entry.engine.request_close();
        }
        self.release_cancelled_questions(questions);
        cancelled?;
        for row in descendants.iter().rev() {
            let sid = text(&row["id"]);
            if self.entry(sid).is_ok() {
                self.dispose_child_processes(sid, text(&row["root"]))
                    .await?;
                self.close(sid, true).await?;
            }
        }
        if let Ok(entry) = self.entry(id) {
            let root = entry.process_runtime.root_session();
            if root != id {
                self.dispose_child_processes(id, root).await?;
            }
        }
        self.close(id, true).await
    }

    pub(crate) fn execution_mutation_preflight(&self, parent: &str, req: &Value) -> Result<()> {
        self.execution_read(parent, text(&req["params"]["executionId"]), false)
            .map_err(command_error)?;
        Ok(())
    }

    pub(crate) async fn execution_mutation(
        self: &Arc<Self>,
        parent: &str,
        req: &Value,
    ) -> Result<Value> {
        let args = &req["params"];
        let id = text(&args["executionId"]);
        if req["op"] == "executions.steer" {
            self.steer_execution(parent, id, text(&args["message"]))
                .await
                .map_err(command_error)?;
        } else {
            self.cancel_execution(parent, id, args["reason"].as_str())
                .await
                .map_err(command_error)?;
        }
        Ok(records::wire(
            &self
                .execution_read(parent, id, false)
                .map_err(command_error)?,
        ))
    }

    pub(crate) fn bind_execution_events(self: &Arc<Self>, identity: &SessionRef, entry: &Entry) {
        let registry = Arc::downgrade(self);
        let parent = &identity.id;
        let identity = identity.clone();
        entry.engine.subscribe_events(Arc::new(move |event| {
            let felan_engine::SessionEvent::Json(event) = event else {
                return;
            };
            let turn = event["type"] == "turn_end";
            let settled = event["type"] == "agent_settled";
            if !turn && !settled {
                return;
            }
            let aborted = event["message"]["stopReason"] == "aborted";
            let work = move |r: &Arc<Registry>, identity: &SessionRef| -> Result<()> {
                if turn
                    && identity.parent.is_some()
                    && r.entry(&identity.id)
                        .is_ok_and(|e| !e.held.load(Ordering::Acquire))
                {
                    let is_execution_turn = r
                        .executions
                        .jobs
                        .lock()
                        .unwrap()
                        .get_mut(&identity.id)
                        .map(|job| job.turns += 1)
                        .is_some();
                    if is_execution_turn {
                        r.publish_executions(&identity.root, &identity.id)?;
                    }
                }
                if settled {
                    r.start_queued(&identity.root)?;
                }
                r.deliver_completions_at(&identity.id, turn, aborted)
            };
            let run = move |r: &Arc<Registry>, identity: &SessionRef| {
                if let Err(e) = work(r, identity) {
                    eprintln!(
                        "Execution event failed: {}",
                        crate::admission::diagnostic_message(&e.message)
                    );
                }
            };
            if turn {
                if let Some(r) = registry.upgrade() {
                    run(&r, &identity);
                }
            } else {
                let registry = registry.clone();
                let identity = identity.clone();
                tokio::spawn(async move {
                    if let Some(r) = registry.upgrade() {
                        run(&r, &identity);
                    }
                });
            }
        }));
        if let Err(err) = self.deliver_completions(parent, false) {
            eprintln!(
                "Execution completion restore failed: {}",
                crate::admission::diagnostic_message(&err.message)
            );
        }
    }

    pub(crate) fn delivering_execution_completion(&self, parent: &str) -> Result<bool> {
        let rows = self.execution_rows(parent, false)?;
        let deliveries = self.executions.deliveries.lock().unwrap();
        Ok(rows.iter().any(|row| {
            deliveries
                .get(text(&row["id"]))
                .is_some_and(|delivery| row["execution"]["deliveryId"] == delivery.id)
        }))
    }

    fn deliver_completions(self: &Arc<Self>, parent: &str, at_turn_end: bool) -> Result<()> {
        self.deliver_completions_at(parent, at_turn_end, false)
    }

    fn deliver_completions_at(
        self: &Arc<Self>,
        parent: &str,
        at_turn_end: bool,
        aborted: bool,
    ) -> Result<()> {
        let Ok(entry) = self.entry(parent) else {
            return Ok(());
        };
        let active = entry.engine.is_streaming();
        let closing = entry.closing.load(Ordering::Acquire);
        let rows = self.execution_rows(parent, false)?;
        if rows.is_empty() {
            return Ok(());
        }
        let parent_row = self.input.store.lock().unwrap().session_metadata(parent)?;
        let execution = &parent_row["execution"];
        if !aborted
            && matches!(
                execution["outcome"].as_str(),
                Some("cancelled" | "timed_out")
            )
            && execution["error"]["code"] != "host_shutdown"
        {
            return Ok(());
        }
        let mut notices = Vec::new();
        let binding = Arc::downgrade(&entry);
        for row in rows
            .iter()
            .filter(|r| r["execution"]["completionPending"] == true)
        {
            let e = &row["execution"];
            let id = text(&row["id"]);
            let delivery = text(&e["deliveryId"]);
            if self
                .executions
                .deliveries
                .lock()
                .unwrap()
                .get(id)
                .is_some_and(|queued| queued.id == delivery && queued.binding.ptr_eq(&binding))
            {
                continue;
            }
            if completion_persisted(&entry, delivery) {
                if !closing {
                    self.acknowledge_execution_completion(row)?;
                }
            } else if (at_turn_end || !active && !closing)
                && !(closing && e["error"]["code"] == "host_shutdown")
            {
                self.executions.deliveries.lock().unwrap().insert(
                    id.into(),
                    QueuedDelivery {
                        id: delivery.into(),
                        binding: binding.clone(),
                    },
                );
                let view = records::view(self, row);
                let mut notice = json!({"deliveryId":delivery,"executionId":id,"parentSessionId":parent,"label":view.label,"status":e["outcome"]});
                if matches!(view.state, ExecutionState::Completed)
                    && let Some(result) = view.result
                {
                    let mut size = 0;
                    let summary: String = result
                        .text
                        .chars()
                        .take_while(|c| {
                            size += c.len_utf16();
                            size <= 4000
                        })
                        .collect();
                    notice["summary"] = summary.into();
                }
                if let Some(error) = e.get("error") {
                    notice["error"] = error.clone();
                }
                notices.push(notice);
            }
        }
        if !notices.is_empty() {
            let format = |n: &Value| {
                format!(
                    "Execution completion: {} {}: {} — {}",
                    text(&n["label"]),
                    text(&n["executionId"]),
                    text(&n["status"]),
                    n["summary"]
                        .as_str()
                        .or(n["error"]["message"].as_str())
                        .unwrap_or_else(|| text(&n["status"]))
                )
            };
            let (content, details) = if notices.len() == 1 {
                (format(&notices[0]), json!({"notice":notices[0]}))
            } else {
                (
                    format!(
                        "Execution completions:\n{}",
                        notices
                            .iter()
                            .map(|n| format!("- {}", format(n)))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ),
                    json!({"notices":notices}),
                )
            };
            entry
                .send_projected_message(
                    CustomMessage {
                        custom_type: COMPLETION.into(),
                        content: felan_models::InputContent::Text(content),
                        display: true,
                        details: Some(details),
                    },
                    MessageOptions {
                        trigger_turn: Some(true),
                        deliver_as: Some(Delivery::Steer),
                    },
                )
                .map_err(|e| Error::new("unavailable", e))?;
            self.retry_completion_receipts(parent, &entry, &notices);
            if aborted {
                entry.projection.with_state(|p, v, s| p.refresh(v, s))?;
            }
        }
        Ok(())
    }

    fn acknowledge_execution_completion(&self, row: &Value) -> Result<()> {
        self.executions
            .deliveries
            .lock()
            .unwrap()
            .shift_remove(text(&row["id"]));
        let mut updated = row["execution"].clone();
        updated["completionPending"] = false.into();
        self.update_execution(row, updated)
    }

    fn retry_completion_receipts(
        self: &Arc<Self>,
        parent: &str,
        entry: &Arc<Entry>,
        notices: &[Value],
    ) {
        // A queued notice is acknowledged by the next delivery attempt, not by the event that writes it.
        let registry = Arc::downgrade(self);
        let binding = Arc::downgrade(entry);
        let parent = parent.to_owned();
        let mut pending = notices
            .iter()
            .map(|n| {
                (
                    text(&n["executionId"]).to_owned(),
                    text(&n["deliveryId"]).to_owned(),
                )
            })
            .collect::<Vec<_>>();
        tokio::spawn(async move {
            while !pending.is_empty() {
                tokio::time::sleep(COMPLETION_RETRY).await;
                let (Some(r), Some(entry)) = (registry.upgrade(), binding.upgrade()) else {
                    break;
                };
                if entry.closing.load(Ordering::Acquire)
                    || !r.entry(&parent).is_ok_and(|e| Arc::ptr_eq(&e, &entry))
                {
                    break;
                }
                pending.retain(|(id, delivery)| {
                    let Ok(row) = r.direct_execution(&parent, id) else {
                        return false;
                    };
                    if row["execution"]["completionPending"] != true
                        || row["execution"]["deliveryId"] != *delivery
                    {
                        return false;
                    }
                    if !completion_persisted(&entry, delivery) {
                        return true;
                    }
                    if let Err(error) = r.acknowledge_execution_completion(&row) {
                        eprintln!(
                            "Execution receipt failed: {}",
                            crate::admission::diagnostic_message(&error.message)
                        );
                    }
                    false
                });
            }
            if let Some(r) = registry.upgrade() {
                let mut deliveries = r.executions.deliveries.lock().unwrap();
                for (id, delivery) in pending {
                    if deliveries
                        .get(&id)
                        .is_some_and(|d| d.id == delivery && d.binding.ptr_eq(&binding))
                    {
                        deliveries.shift_remove(&id);
                    }
                }
            }
        });
    }
}

fn completion_persisted(entry: &Entry, delivery: &str) -> bool {
    entry.engine.read_transcript(|t| {
        t.entries().any(|m| {
            if m["type"] != "custom_message" || m["customType"] != COMPLETION {
                return false;
            }
            let details = &m["details"];
            details["notice"]["deliveryId"] == delivery
                || details["notices"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|n| n["deliveryId"] == delivery))
        })
    })
}
