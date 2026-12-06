use crate::{
    PROVIDER_ID, cli,
    contracts::{AGENT_NAME, MCP_TOOL_PREFIX, js_space},
    events::Output,
    models::{self, Entry},
    process::{Agy, Event},
    prompt::{self, Change},
    session_files,
    tool_bridge::{Bridge, Call},
};
use felan_extension::{Init, Result, hooks};
use felan_models::{
    AssistantMessageEventStream, Context, Message, Model, StopReason, StreamFn, StreamOptions,
};
use felan_runtime::{AgentRuntime, CancellationToken};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    future::pending,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, sleep_until},
};
use uuid::Uuid;

const INIT: Duration = Duration::from_secs(60);
const IDLE: Duration = Duration::from_secs(600);
const SILENCE: Duration = Duration::from_secs(900);
const STEP_GRACE: Duration = Duration::from_millis(500);

pub(crate) struct Provider {
    runtime: Arc<dyn AgentRuntime>,
    executable: String,
    entries: Arc<Vec<Entry>>,
    root: PathBuf,
    state: Mutex<Registry>,
}

#[derive(Default)]
struct Registry {
    live: HashSet<String>,
    sessions: HashMap<String, mpsc::UnboundedSender<Command>>,
}

enum Command {
    Request(Box<Request>),
    Invalidate,
    Interrupt(&'static str, oneshot::Sender<()>),
    Retire(oneshot::Sender<()>),
}
struct Request {
    options: StreamOptions,
    context: Context,
    model: String,
    output: Output,
}
struct Session {
    runtime: Arc<dyn AgentRuntime>,
    executable: String,
    entries: Arc<Vec<Entry>>,
    dir: PathBuf,
    isolated: bool,
    running: Option<Running>,
    writing: Option<tokio::task::JoinHandle<Result<WrittenFiles>>>,
    bridge: Option<Bridge>,
    parked: Option<Parked>,
    conversation: Option<Conversation>,
    rebuild: bool,
    policy_failure: Option<String>,
    idle: Option<Instant>,
}
struct WrittenFiles {
    settings: String,
    catalog: Vec<session_files::ToolSpec>,
}
struct Running {
    child: Agy,
    model: String,
    tool_hash: String,
    allowed: HashSet<String>,
    id: Option<String>,
}
struct Parked {
    id: String,
    count: usize,
    system: String,
    abort: CancellationToken,
}
struct Conversation {
    id: String,
    count: usize,
    fingerprint: String,
    system: String,
}

impl Provider {
    pub(crate) fn new(
        runtime: Arc<dyn AgentRuntime>,
        executable: String,
        entries: Arc<Vec<Entry>>,
        root: PathBuf,
    ) -> Self {
        Self {
            runtime,
            executable,
            entries,
            root: root.join(PROVIDER_ID),
            state: Mutex::default(),
        }
    }
    pub(crate) fn owns_runtime(&self, rt: &Arc<dyn AgentRuntime>) -> bool {
        Arc::ptr_eq(&self.runtime, rt)
    }
    fn spawn(&self, key: &str, isolated: bool) -> mpsc::UnboundedSender<Command> {
        let (send, receive) = mpsc::unbounded_channel();
        let session = Session {
            runtime: self.runtime.clone(),
            executable: self.executable.clone(),
            entries: self.entries.clone(),
            dir: self
                .root
                .join(if isolated { "ephemeral" } else { "sessions" })
                .join(session_files::session_name(key)),
            isolated,
            running: None,
            writing: None,
            bridge: None,
            parked: None,
            conversation: None,
            rebuild: false,
            policy_failure: None,
            idle: None,
        };
        tokio::spawn(session.actor(receive));
        send
    }
    fn session_started(
        &self,
        id: &str,
        reason: hooks::StartReason,
    ) -> Option<oneshot::Receiver<()>> {
        if id.is_empty() || id.starts_with("felan-models:") {
            return None;
        }
        let mut registry = self.state.lock().unwrap();
        registry.live.insert(id.into());
        let tx = registry.sessions.get(id)?;
        if matches!(
            reason,
            hooks::StartReason::New | hooks::StartReason::Resume | hooks::StartReason::Fork
        ) {
            let (done, wait) = oneshot::channel();
            let _ = tx.send(Command::Interrupt(
                "The Antigravity session restarted.",
                done,
            ));
            Some(wait)
        } else {
            None
        }
    }
    fn invalidate(&self, id: &str) {
        if let Some(tx) = self.state.lock().unwrap().sessions.get(id) {
            let _ = tx.send(Command::Invalidate);
        }
    }
    async fn shutdown(&self, id: &str) {
        let tx = {
            let mut registry = self.state.lock().unwrap();
            registry.live.remove(id);
            registry.sessions.get(id).cloned()
        };
        if let Some(tx) = tx {
            let (done, wait) = oneshot::channel();
            if tx.send(Command::Retire(done)).is_ok() {
                let _ = wait.await;
            }
            let mut registry = self.state.lock().unwrap();
            if registry
                .sessions
                .get(id)
                .is_some_and(|registered| registered.same_channel(&tx))
            {
                registry.sessions.remove(id);
            }
        }
    }
    async fn switched_away(&self, id: &str) {
        let tx = self.state.lock().unwrap().sessions.get(id).cloned();
        if let Some(tx) = tx {
            let (done, wait) = oneshot::channel();
            if tx
                .send(Command::Interrupt(
                    "The session switched away from Antigravity.",
                    done,
                ))
                .is_ok()
            {
                let _ = wait.await;
            }
        }
    }
    pub(crate) fn hooks(self: &Arc<Self>, init: &Init<'_>) -> Result<()> {
        let reg = &init.api.registration;
        let this = self.clone();
        reg.on::<hooks::SessionStart>(move |event, ctx| {
            let wait = this.session_started(&ctx.session_id, event.reason);
            Box::pin(async move {
                if let Some(wait) = wait {
                    let _ = wait.await;
                }
                Ok(None)
            })
        })?;
        let this = self.clone();
        reg.on::<hooks::SessionShutdown>(move |_, ctx| {
            let this = this.clone();
            Box::pin(async move {
                this.shutdown(&ctx.session_id).await;
                Ok(None)
            })
        })?;
        let this = self.clone();
        reg.on::<hooks::SessionCompact>(move |_, ctx| {
            this.invalidate(&ctx.session_id);
            Box::pin(async { Ok(None) })
        })?;
        let this = self.clone();
        reg.on::<hooks::SessionTree>(move |_, ctx| {
            this.invalidate(&ctx.session_id);
            Box::pin(async { Ok(None) })
        })?;
        let this = self.clone();
        reg.on::<hooks::ModelSelect>(move |event, ctx| {
            let this = this.clone();
            Box::pin(async move {
                if event.model.provider != PROVIDER_ID {
                    this.switched_away(&ctx.session_id).await;
                }
                Ok(None)
            })
        })?;
        Ok(())
    }
}

impl StreamFn for Provider {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        let (out, stream) = AssistantMessageEventStream::channel();
        let mut context = context.clone();
        prompt::transcript(&mut context);
        let id = options.session_id.as_deref().unwrap_or_default();
        let mut registry = self.state.lock().unwrap();
        let isolated = options.cache_retention.as_deref() == Some("none")
            || id.is_empty()
            || id.starts_with("felan-models:")
            || (!registry.live.contains(id)
                && context.tools.as_ref().is_none_or(Vec::is_empty)
                && matches!(context.messages.as_slice(), [Message::User(_)]));
        let tx = if isolated {
            self.spawn(&Uuid::new_v4().to_string(), true)
        } else {
            registry
                .sessions
                .entry(id.into())
                .or_insert_with(|| self.spawn(id, false))
                .clone()
        };
        drop(registry);
        let output = Output::new(out, model.id.clone());
        let request = Box::new(Request {
            options,
            context,
            model: model.id.clone(),
            output,
        });
        if let Err(mpsc::error::SendError(Command::Request(request))) =
            tx.send(Command::Request(request))
        {
            request.output.finish(
                StopReason::Error,
                Some("The Antigravity session is shutting down.".into()),
                None,
            );
        }
        Ok(stream)
    }
}

struct Failure {
    reason: StopReason,
    text: String,
}
impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self {
            reason: StopReason::Error,
            text,
        }
    }
}
fn fail(text: impl Into<String>) -> Failure {
    text.into().into()
}
fn abort() -> Failure {
    Failure {
        reason: StopReason::Aborted,
        text: "Operation aborted".into(),
    }
}
fn exit_error(code: Option<i32>, signal: Option<&str>, stderr: &str) -> Failure {
    if cli::auth_error(stderr) {
        return fail("Antigravity is not signed in. Run `agy` and sign in, then retry.");
    }
    let code = code.map_or_else(|| "null".into(), |code| code.to_string());
    let signal = signal.map_or_else(String::new, |s| format!(" ({s})"));
    let text = head(stderr.trim_matches(js_space), 300);
    let detail = if text.is_empty() {
        String::new()
    } else {
        format!(": {text}")
    };
    fail(format!(
        "Antigravity exited with code {code}{signal}{detail}."
    ))
}
fn head(text: &str, limit: usize) -> String {
    String::from_utf16_lossy(&text.encode_utf16().take(limit).collect::<Vec<_>>())
}
fn policy_failure(step: &Value, running: &Running) -> Option<String> {
    let name = step["tool_name"].as_str().unwrap_or("(unknown tool)");
    (step["step_type"] == "tool" && step["state"] == "DONE" && !running.allowed.contains(name))
        .then(|| format!("Antigravity completed a tool Felan does not own: {name}."))
}
async fn next_event(running: &mut Option<Running>) -> Result<Event> {
    if let Some(running) = running {
        running.child.next().await
    } else {
        pending().await
    }
}
async fn next_call(bridge: &mut Option<Bridge>) -> Call {
    if let Some(bridge) = bridge {
        bridge.next().await
    } else {
        pending().await
    }
}
async fn timer(deadline: Option<Instant>) {
    if let Some(time) = deadline {
        sleep_until(time).await;
    } else {
        pending().await
    }
}
async fn parked_abort(parked: &Option<Parked>) {
    if let Some(parked) = parked {
        parked.abort.cancelled().await;
    } else {
        pending().await
    }
}

impl Session {
    async fn stop(&mut self) {
        if let Some(writing) = self.writing.as_mut() {
            let _ = writing.await;
        }
        self.writing = None;
        self.idle = None;
        self.parked = None;
        if let Some(mut running) = self.running.take() {
            running.child.dispose().await;
        }
    }
    async fn retire(&mut self) -> Result<()> {
        self.stop().await;
        let bridge = match self.bridge.take() {
            Some(bridge) => bridge.close().await,
            None => Ok(()),
        };
        let files = session_files::remove(self.runtime.as_ref(), &self.dir).await;
        bridge.and(files)
    }
    async fn actor(mut self, mut rx: mpsc::UnboundedReceiver<Command>) {
        let mut command = None;
        let mut acknowledgements = Vec::new();
        loop {
            let next = if command.is_some() {
                command.take()
            } else {
                tokio::select! {
                    biased;
                    cmd = rx.recv() => cmd,
                    event = next_event(&mut self.running) => {
                        match event {
                            Ok(Event::Step { step }) => if let Some(detail) = self.running.as_ref().and_then(|r| policy_failure(&step, r)) {
                                if self.parked.is_some() { self.policy_failure = Some(detail); }
                                self.rebuild = true;
                                self.stop().await;
                            },
                            Ok(Event::Exit { .. }) | Err(_) => {
                                self.rebuild |= self.parked.is_some();
                                self.stop().await;
                            }
                            _ => {}
                        }
                        continue;
                    }
                    call = next_call(&mut self.bridge) => {
                        if self.running.is_some() { self.rebuild = true; self.stop().await; }
                        else if let Some(bridge) = self.bridge.as_ref() { bridge.reply(&call.id, "Antigravity has no active turn.", true); }
                        continue;
                    }
                    () = parked_abort(&self.parked) => { self.rebuild = true; self.stop().await; continue; }
                    () = timer(self.idle) => { self.stop().await; continue; }
                }
            };
            match next {
                Some(Command::Request(mut request)) => {
                    let signal = request.options.signal.clone();
                    let mut invalidate = false;
                    let listen = !self.isolated;
                    let result = {
                        let run = self.run(&mut request);
                        tokio::pin!(run);
                        loop {
                            tokio::select! {
                                biased;
                                () = signal.cancelled() => break Err(abort()),
                                cmd = rx.recv(), if listen => {
                                    match cmd {
                                        Some(Command::Invalidate) => { invalidate = true; continue; }
                                        Some(Command::Interrupt(detail, done)) => {
                                            command = Some(Command::Interrupt(detail, done));
                                            break Err(fail(detail));
                                        }
                                        Some(Command::Retire(done)) => {
                                            command = Some(Command::Retire(done));
                                            break Err(fail("The Antigravity session shut down."));
                                        }
                                        Some(Command::Request(next)) => {
                                            command = Some(Command::Request(next));
                                            break Err(fail("Another Antigravity call replaced the running phase."));
                                        }
                                        None => break Err(fail("The Antigravity provider shut down.")),
                                    }
                                }
                                result = &mut run => break result,
                            }
                        }
                    };
                    if invalidate {
                        self.rebuild = true;
                    }
                    let failed = result.is_err();
                    let result = if self.isolated && self.retire().await.is_err() {
                        self.runtime.logger().warn(
                            Default::default(),
                            Some("Could not clean up an isolated Antigravity session."),
                        );
                        result.and(Err(fail(
                            "Could not clean up the isolated Antigravity session.",
                        )))
                    } else {
                        result
                    };
                    match result {
                        Ok(Some(call)) => {
                            request.output.finish(StopReason::ToolUse, None, Some(call))
                        }
                        Ok(None) => request.output.finish(StopReason::Stop, None, None),
                        Err(error) => request.output.finish(error.reason, Some(error.text), None),
                    }
                    if self.isolated {
                        return;
                    }
                    if failed {
                        self.rebuild = true;
                        self.stop().await;
                    }
                }
                Some(Command::Invalidate) => self.rebuild = true,
                Some(Command::Interrupt(detail, done)) => {
                    if self.parked.is_some() || detail == "The Antigravity session restarted." {
                        self.rebuild = true;
                    }
                    if detail == "The Antigravity session restarted." {
                        self.conversation = None;
                        self.policy_failure = None;
                    }
                    self.stop().await;
                    let _ = done.send(());
                }
                Some(Command::Retire(done)) => {
                    acknowledgements.push(done);
                    break;
                }
                None => break,
            }
        }
        rx.close();
        while let Some(cmd) = rx.recv().await {
            match cmd {
                Command::Request(request) => request.output.finish(
                    StopReason::Error,
                    Some("The Antigravity session is shutting down.".into()),
                    None,
                ),
                Command::Interrupt(_, done) | Command::Retire(done) => acknowledgements.push(done),
                Command::Invalidate => {}
            }
        }
        if let Err(error) = self.retire().await {
            self.runtime.logger().warn(Default::default(), Some(&error));
        }
        for done in acknowledgements {
            let _ = done.send(());
        }
    }

    async fn run(&mut self, req: &mut Request) -> std::result::Result<Option<Call>, Failure> {
        self.idle = None;
        if let Some(detail) = self.policy_failure.take() {
            return Err(fail(detail));
        }
        let entry = self
            .entries
            .iter()
            .rev()
            .find(|m| m.id == req.model)
            .ok_or_else(|| fail(format!("Unknown Antigravity model: {}.", req.model)))?;
        let model = models::agy_model_id(entry, req.options.reasoning.as_deref()).to_owned();
        let context = &mut req.context;
        let mut system = context.system_prompt.take().unwrap_or_default();
        let catalog = session_files::catalog(if self.isolated {
            vec![]
        } else {
            context.tools.take().unwrap_or_default()
        })?;
        let tool_hash = session_files::tools_hash(&catalog);
        let messages = &context.messages;
        let resumed = if let (Some(parked), Some(bridge), Some(Message::ToolResult(result))) =
            (self.parked.as_ref(), self.bridge.as_ref(), messages.last())
        {
            !self.rebuild
                && !parked.abort.is_cancelled()
                && self.running.is_some()
                && parked.id == result.tool_call_id
                && messages.len() == parked.count + 2
                && bridge.reply(&parked.id, &prompt::tool_result(result), result.is_error)
        } else {
            false
        };
        if resumed {
            if let Some(parked) = self.parked.take() {
                system = parked.system;
            }
            req.output.start();
        } else {
            self.rebuild |= self.parked.is_some();
            let change = self
                .conversation
                .as_ref()
                .filter(|c| {
                    !self.rebuild
                        && matches!(messages.get(c.count), Some(Message::Assistant(_)))
                        && prompt::fingerprint(&messages[..c.count]) == c.fingerprint
                })
                .map_or(Change::Rebuild, |c| {
                    prompt::system_change(&c.system, &system)
                });
            let mut conversation_id = None;
            let prompt = if !matches!(change, Change::Rebuild)
                && let Some(c) = &self.conversation
            {
                conversation_id = Some(c.id.clone());
                let prompt = prompt::render(&messages[c.count + 1..], false);
                match change {
                    Change::Update { text } => format!("{text}\n\n{prompt}"),
                    _ => prompt,
                }
            } else {
                self.conversation = None;
                self.rebuild = false;
                prompt::render(messages, true)
            };
            if let Some(running) = &mut self.running
                && conversation_id.is_some()
                && running.id == conversation_id
                && running.model == model
                && running.tool_hash == tool_hash
            {
                req.output.start();
                running.child.send(&prompt).await;
            } else {
                self.stop().await;
                if self.bridge.is_none() {
                    let bridge = Bridge::start(self.runtime.as_ref())?;
                    bridge.listen();
                    self.bridge = Some(bridge);
                }
                let bridge = self
                    .bridge
                    .as_ref()
                    .ok_or_else(|| fail("Antigravity tool bridge is unavailable."))?;
                let allowed = catalog
                    .iter()
                    .map(|tool| format!("{MCP_TOOL_PREFIX}{}", tool.mcp_name))
                    .collect();
                let (rt, dir, socket, instructions, isolated) = (
                    self.runtime.clone(),
                    self.dir.clone(),
                    bridge.socket().to_owned(),
                    system.clone(),
                    self.isolated,
                );
                // The actor must finish pending file writes before it can remove the directory.
                let writing = self.writing.insert(tokio::spawn(async move {
                    let settings = session_files::write(
                        rt.as_ref(),
                        &dir,
                        &socket,
                        &catalog,
                        &instructions,
                        isolated,
                    )
                    .await?;
                    Ok(WrittenFiles { settings, catalog })
                }));
                let written = writing.await;
                self.writing = None;
                let WrittenFiles { settings, catalog } = written.map_err(|e| e.to_string())??;
                bridge.set_tools(catalog);
                let child = Agy::start(
                    self.runtime.as_ref(),
                    &self.executable,
                    &self.dir,
                    &model,
                    &settings,
                    conversation_id.as_deref(),
                )
                .await?;
                self.running = Some(Running {
                    child,
                    model,
                    tool_hash,
                    allowed,
                    id: conversation_id,
                });
                let running = self.running.as_mut().expect("the child just started");
                let deadline = Instant::now() + INIT;
                loop {
                    let event = tokio::select! {
                        () = sleep_until(deadline) => return Err(fail("Antigravity did not initialize before the startup timeout.")),
                        call = next_call(&mut self.bridge) => {
                            drop(call);
                            return Err(fail("Unexpected Antigravity MCP tool call."));
                        }
                        event = running.child.next() => event?,
                    };
                    match event {
                        Event::Init {
                            conversation_id,
                            agent,
                            ..
                        } => {
                            if agent.as_deref() != Some(AGENT_NAME) {
                                return Err(fail("Antigravity did not select the felan agent."));
                            }
                            if conversation_id.is_some() {
                                running.id = conversation_id;
                            }
                            req.output.start();
                            running.child.send(&prompt).await;
                            break;
                        }
                        Event::Exit {
                            code,
                            signal,
                            stderr,
                        } => return Err(exit_error(code, signal, &stderr)),
                        Event::Step { step } => {
                            if let Some(detail) = policy_failure(&step, running) {
                                return Err(fail(detail));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let running = self
            .running
            .as_mut()
            .ok_or_else(|| fail("Antigravity process is unavailable."))?;
        let mut deadline = Instant::now() + SILENCE;
        let mut grace = None;
        let mut active = HashSet::new();
        let mut call = None;
        loop {
            tokio::select! {
                biased;
                event = running.child.next() => {
                    match event? {
                        Event::Init { .. } => continue,
                        Event::Exit { code, signal, stderr } => return Err(exit_error(code, signal, &stderr)),
                        Event::Step { step } => {
                            if let Some(detail) = policy_failure(&step, running) { return Err(fail(detail)); }
                            if step["step_type"] == "agent_response" {
                                if step["state"] == "DONE" && let Some(usage) = step.get("usage") { req.output.usage(usage); }
                                if let Some(delta) = step["thinking_delta"].as_str() { req.output.delta(delta, true); }
                                if let Some(delta) = step["text_delta"].as_str() { req.output.delta(delta, false); }
                            } else if step["step_type"] == "tool" && step["state"] == "ACTIVE"
                                && let Some(name) = step["tool_name"].as_str().filter(|name| !name.is_empty()) {
                                if call.as_ref().is_some_and(|c: &Call| c.prefixed_name() == name) { break; }
                                active.insert(name.to_owned());
                            }
                        }
                        Event::Result { result } => {
                            if result["status"] != "SUCCESS" {
                                let status = result["status"].as_str().unwrap_or("unknown");
                                let detail = head(result["error"].as_str().filter(|s| !s.is_empty())
                                    .or_else(|| result["response"].as_str()).unwrap_or_default(), 500);
                                let detail = if detail.is_empty() { String::new() } else { format!(": {detail}") };
                                return Err(fail(format!("Antigravity ended with status {status}{detail}.")));
                            }
                            if call.is_some() { return Err(fail("Antigravity ended the turn while an MCP tool call was parked.")); }
                            if !req.output.has_text() && let Some(text) = result["response"].as_str() { req.output.delta(text, false); }
                            if !self.isolated {
                                if let Some(id) = result["conversation_id"].as_str().filter(|s| !s.is_empty()) { running.id = Some(id.into()); }
                                self.conversation = running.id.as_ref().filter(|id| !id.is_empty()).map(|id| Conversation {
                                    id: id.clone(), count: messages.len(), system, fingerprint: prompt::fingerprint(messages),
                                });
                                self.idle = Some(Instant::now() + IDLE);
                            }
                            return Ok(None);
                        }
                    }
                    deadline = Instant::now() + SILENCE;
                }
                arrived = next_call(&mut self.bridge) => {
                    let name = arrived.prefixed_name();
                    if call.is_some() || self.isolated || !running.allowed.contains(&name) {
                        return Err(fail("Unexpected Antigravity MCP tool call."));
                    }
                    call = Some(arrived);
                    if active.contains(&name) { break; }
                    grace = Some(Instant::now() + STEP_GRACE);
                }
                () = timer(grace) => break,
                () = sleep_until(deadline) => return Err(fail("Antigravity stopped sending events during the turn.")),
            }
        }
        if let Some(call) = &call {
            self.parked = Some(Parked {
                id: call.id.clone(),
                count: messages.len(),
                system,
                abort: req.options.signal.clone(),
            });
        }
        Ok(call)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;
    use felan_models::{AssistantMessageEvent, InputContent, UserMessage};
    use futures::StreamExt;
    use serde_json::json;
    use std::fs;

    fn user(content: &str) -> Message {
        Message::User(UserMessage {
            role: Default::default(),
            timestamp: 0,
            content: InputContent::Text(content.into()),
        })
    }
    fn trace(content: &str) -> Value {
        json!(
            content
                .lines()
                .map(|line| {
                    if let Some(args) = line.strip_prefix("launch\t") {
                        let (model, conversation) = args.split_once('\t').unwrap();
                        if conversation.is_empty() {
                            json!({"model":model})
                        } else {
                            json!({"model":model, "conversationId":conversation})
                        }
                    } else {
                        let event = felan_json::parse(line).unwrap();
                        assert_eq!(event["event"], "user");
                        json!({"prompt":event["message"]["content"]})
                    }
                })
                .collect::<Vec<_>>()
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn original_stream_and_continuation() {
        let root = temp();
        let rt = runtime(root.path());
        for row in cases(include_str!("../cases/provider.json")) {
            let name = row["name"].as_str().unwrap();
            let model: Model = serde_json::from_value(row["model"].clone()).unwrap();
            let dir = root.path().join(name);
            let tracefile = dir.join("trace");
            let exe = fixture(
                &dir,
                &format!(
                    "TRACE='{}'\n{}",
                    tracefile.display(),
                    if name == "badAgent" {
                        "AGENT=other"
                    } else {
                        ""
                    }
                ),
            );
            let provider = Provider::new(
                rt.clone(),
                exe.to_str().unwrap().into(),
                Arc::new(models::group(vec![
                    models::Row {
                        id: "gemini-fixture-low".into(),
                        name: "Fixture (Low)".into(),
                    },
                    models::Row {
                        id: "gemini-fixture-high".into(),
                        name: "Fixture (High)".into(),
                    },
                ])),
                dir.clone(),
            );
            let id = "record-session";
            if name == "continued" {
                provider.session_started(id, hooks::StartReason::New);
            }
            let mut context = Context {
                system_prompt: Some(row["systemPrompt"].as_str().unwrap().into()),
                ..Default::default()
            };
            let mut collected = Vec::new();
            for (i, prompt) in row["prompts"].as_array().unwrap().iter().enumerate() {
                context.messages.push(user(prompt.as_str().unwrap()));
                let options = StreamOptions {
                    session_id: Some(id.into()),
                    reasoning: row["reasons"][i].as_str().map(str::to_owned),
                    ..Default::default()
                };
                let abort = options.signal.clone();
                let mut requested = model.clone();
                if name == "unknown" {
                    requested.id = "unknown".into();
                }
                let mut stream = provider.stream(&requested, &context, options).unwrap();
                let result = tokio::time::timeout(Duration::from_secs(8), async {
                    let mut events = Vec::new();
                    while let Some(event) = stream.next().await {
                        if let AssistantMessageEvent::Start { partial } = &event {
                            assert!(partial.content.is_empty());
                            assert_eq!(partial.stop_reason, StopReason::Pending);
                        }
                        if name == "aborted"
                            && matches!(event, AssistantMessageEvent::TextDelta { .. })
                        {
                            abort.cancel();
                        }
                        let mut event = serde_json::to_value(event).unwrap();
                        event.as_object_mut().unwrap().shift_remove("partial");
                        for key in ["message", "error"] {
                            if let Some(m) = event.get_mut(key).and_then(Value::as_object_mut) {
                                m["timestamp"] = json!(0);
                                assert!(m.shift_remove("durationMs").is_some());
                            }
                        }
                        events.push(event);
                    }
                    (events, stream.result().await.unwrap())
                })
                .await;
                if result.is_err() {
                    provider.shutdown(id).await;
                }
                let (events, message) = result.unwrap();
                collected.push(events);
                context.messages.push(Message::Assistant(Box::new(message)));
            }
            provider.shutdown(id).await;
            let raw = fs::read_to_string(tracefile).unwrap_or_default();
            byte_eq(&trace(&raw), &row["calls"], name);
            let actual = felan_json::parse(&felan_json::to_string(&json!(collected))).unwrap();
            assert_eq!(actual, row["trace"], "{name}");
            let workspace = dir.join(PROVIDER_ID);
            for folder in ["sessions", "ephemeral"] {
                let directory = workspace.join(folder);
                if let Ok(mut entries) = fs::read_dir(directory) {
                    assert!(entries.next().is_none(), "{name}/{folder}");
                }
            }
        }
    }

    #[tokio::test]
    #[cfg_attr(
        not(feature = "migration"),
        ignore = "needs Node.js to run the agy MCP fixture"
    )]
    async fn original_two_session_tool_round_trip() {
        let root = temp();
        let rt = runtime(root.path());
        let exe = node_fixture(
            rt.as_ref(),
            root.path(),
            include_str!("../cases/agy-mcp.mjs"),
        )
        .await;
        let row = cases(include_str!("../cases/round-trip.json"))
            .pop()
            .unwrap();
        let model: Model = serde_json::from_value(row["model"].clone()).unwrap();
        let tools = vec![serde_json::from_value(row["tool"].clone()).unwrap()];
        let mut sessions = row["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|input| {
                let id = input["sessionId"].as_str().unwrap();
                (
                    id,
                    Context {
                        tools: Some(tools.clone()),
                        messages: vec![user(input["label"].as_str().unwrap())],
                        ..Default::default()
                    },
                    input,
                )
            })
            .collect::<Vec<_>>();
        let options = |id: &str| StreamOptions {
            session_id: Some(id.into()),
            ..Default::default()
        };
        let provider = Provider::new(
            rt.clone(),
            exe.to_str().unwrap().into(),
            Arc::new(models::group(vec![models::Row {
                id: model.id.clone(),
                name: model.name.clone(),
            }])),
            root.path().to_owned(),
        );
        let result = tokio::time::timeout(Duration::from_secs(12), async {
            let streams = sessions.iter().map(|(id, ctx, _)| provider.stream(&model, ctx, options(id)).unwrap()).collect::<Vec<_>>();
            let (mut ids, mut calls, mut results) = (Vec::new(), Vec::new(), Vec::new());
            for (stream, (_, ctx, _)) in streams.iter().zip(&mut sessions) {
                let msg = stream.result().await.unwrap();
                let mut content = json!(msg.content);
                let call = content[0].as_object_mut().unwrap();
                ids.push(call.shift_remove("id").unwrap());
                calls.push(json!({"reason":msg.stop_reason, "content":content}));
                ctx.messages.push(Message::Assistant(Box::new(msg)));
            }
            for (index, (id, ctx, input)) in sessions.iter_mut().enumerate().rev() {
                ctx.messages.push(serde_json::from_value(json!({"role":"toolResult", "toolName":"probe", "toolCallId": ids[index],
                    "content":[{"type":"text", "text":input["text"]}], "timestamp":0, "isError":input["isError"]})).unwrap());
                let stream = provider.stream(&model, ctx, options(id)).unwrap();
                let result = stream.result().await.unwrap();
                results.push(json!({"sessionId": id, "content":result.content, "reason":result.stop_reason}));
            }
            (ids[0] != ids[1], calls, results)
        }).await;
        for (id, _, _) in &sessions {
            provider.shutdown(id).await;
        }
        let (unique, calls, results) = result.unwrap();
        assert_eq!(unique, row["unique"]);
        byte_eq(&json!(calls), &row["calls"], "calls");
        byte_eq(&json!(results), &row["results"], "results");
    }
}
