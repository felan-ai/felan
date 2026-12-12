use crate::transcript::{current_system, initial_system, system_prompt};
use crate::*;
use async_trait::async_trait;
use felan_models::{Model, Usage};
use futures::FutureExt;
use indexmap::IndexSet;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    ops::Bound::{Excluded, Unbounded},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::watch;

#[derive(Clone)]
pub struct AgentState {
    pub model: Model,
    pub thinking_level: String,
    pub context: AgentContext,
    pub is_streaming: bool,
    pub streaming_message: Option<AgentMessage>,
    pub pending_tool_calls: IndexSet<String>,
    pub error_message: Option<String>,
}
impl AgentState {
    pub fn system_prompt(&self) -> String {
        system_prompt(&self.context.messages)
    }
}
pub struct AgentOptions {
    pub config: AgentLoopConfig,
    pub context: AgentContext,
    pub system_prompt: Option<String>,
    pub steering_mode: QueueMode,
    pub follow_up_mode: QueueMode,
}
impl AgentOptions {
    pub fn new(config: AgentLoopConfig) -> Self {
        Self {
            config,
            context: Default::default(),
            system_prompt: None,
            steering_mode: QueueMode::OneAtATime,
            follow_up_mode: QueueMode::OneAtATime,
        }
    }
}
impl Default for AgentOptions {
    fn default() -> Self {
        Self::new(AgentLoopConfig::new(Model {
            rank: None,
            label: None,
            id: "unknown".into(),
            name: "unknown".into(),
            api: "unknown".into(),
            provider: "unknown".into(),
            base_url: String::new(),
            reasoning: false,
            thinking_level_map: None,
            input: vec![],
            input_limits: None,
            cost: Default::default(),
            prompt_cache: None,
            context_window: 0.,
            max_tokens: 0.,
            sampling_params: None,
            sampling_params_by_thinking_level: None,
            headers: None,
            compat: None,
            r#type: None,
        }))
    }
}
struct Queue {
    mode: QueueMode,
    messages: VecDeque<AgentMessage>,
}
impl Queue {
    fn new(mode: QueueMode) -> Self {
        Self {
            mode,
            messages: VecDeque::new(),
        }
    }
    fn count(&self) -> usize {
        match self.mode {
            QueueMode::OneAtATime => self.messages.len().min(1),
            QueueMode::All => self.messages.len(),
        }
    }
    fn drain(&mut self) -> Vec<AgentMessage> {
        self.messages.drain(..self.count()).collect()
    }
    fn peek(&self) -> Vec<AgentMessage> {
        self.messages.iter().take(self.count()).cloned().collect()
    }
}
struct RunState {
    signal: CancellationToken,
    idle: watch::Sender<bool>,
}
struct Inner {
    state: AgentState,
    streaming_snapshot: Option<Arc<felan_models::AssistantMessageSnapshot>>,
    config: AgentLoopConfig,
    steering: Queue,
    follow_up: Queue,
    active: Option<RunState>,
    listeners: BTreeMap<u64, AgentListener>,
    next_id: u64,
}
#[derive(Clone)]
pub struct Agent(Arc<Mutex<Inner>>);
struct Queues {
    agent: Agent,
    skip: AtomicBool,
}
#[async_trait]
impl QueueSource for Queues {
    async fn steering(&self) -> Result<Vec<AgentMessage>, String> {
        Ok(if self.skip.swap(false, Ordering::Relaxed) {
            Vec::new()
        } else {
            self.agent.inner().steering.drain()
        })
    }
    async fn follow_up(&self) -> Result<Vec<AgentMessage>, String> {
        Ok(self.agent.inner().follow_up.drain())
    }
}
struct RunGuard(Agent);
impl Drop for RunGuard {
    fn drop(&mut self) {
        let mut i = self.0.inner();
        i.state.is_streaming = false;
        i.state.streaming_message = None;
        i.streaming_snapshot = None;
        i.state.pending_tool_calls.clear();
        if let Some(run) = i.active.take() {
            run.idle.send_replace(true);
        }
    }
}
impl Agent {
    pub fn new(mut options: AgentOptions) -> Result<Self, String> {
        if options.config.stream_fn.is_none() {
            options.config.stream_fn = Some(get_default_stream_fn()?);
        }
        if options
            .context
            .messages
            .first()
            .is_none_or(|m| m["role"] != "system")
            && let Some(m) =
                initial_system(options.system_prompt.as_deref(), &options.context.tools)
        {
            options.context.messages.insert(0, m);
        }
        let state = AgentState {
            model: options.config.model.clone(),
            thinking_level: options
                .config
                .options
                .reasoning
                .clone()
                .unwrap_or_else(|| "off".into()),
            context: options.context,
            is_streaming: false,
            streaming_message: None,
            pending_tool_calls: IndexSet::new(),
            error_message: None,
        };
        Ok(Self(Arc::new(Mutex::new(Inner {
            state,
            streaming_snapshot: None,
            config: options.config,
            steering: Queue::new(options.steering_mode),
            follow_up: Queue::new(options.follow_up_mode),
            active: None,
            listeners: BTreeMap::new(),
            next_id: 1,
        }))))
    }
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn tool_execution(&self) -> ToolExecutionMode {
        self.inner().config.tool_execution
    }
    pub fn state(&self) -> AgentState {
        let (mut state, snapshot) = {
            let inner = self.inner();
            (inner.state.clone(), inner.streaming_snapshot.clone())
        };
        if let Some(snapshot) = snapshot {
            state.streaming_message = Some(json!(snapshot));
        }
        state
    }
    pub fn read_messages<T>(&self, read: impl FnOnce(&[AgentMessage]) -> T) -> T {
        read(&self.inner().state.context.messages)
    }
    pub fn request_config(&self) -> (Model, String, Vec<Arc<dyn AgentTool>>) {
        let inner = self.inner();
        (
            inner.state.model.clone(),
            inner.state.thinking_level.clone(),
            inner.state.context.tools.clone(),
        )
    }
    pub fn selection(&self) -> (Model, String) {
        let inner = self.inner();
        (
            inner.state.model.clone(),
            inner.state.thinking_level.clone(),
        )
    }
    pub fn set_messages(&self, messages: Vec<AgentMessage>) {
        self.inner().state.context.messages = messages;
    }
    pub fn set_tools(&self, tools: Vec<Arc<dyn AgentTool>>) {
        self.inner().state.context.tools = tools;
    }
    pub fn set_model(&self, model: Model) {
        self.inner().state.model = model;
    }
    pub fn set_thinking_level(&self, level: String) {
        self.inner().state.thinking_level = level;
    }
    pub fn set_stream_options(&self, options: felan_models::StreamOptions) {
        self.inner().config.options = options;
    }
    pub fn set_tool_execution(&self, mode: ToolExecutionMode) {
        self.inner().config.tool_execution = mode;
    }
    pub fn subscribe(&self, listener: AgentListener) -> u64 {
        let mut i = self.inner();
        if let Some((&id, _)) = i.listeners.iter().find(|(_, l)| Arc::ptr_eq(l, &listener)) {
            return id;
        }
        let id = i.next_id;
        i.next_id += 1;
        i.listeners.insert(id, listener);
        id
    }
    pub fn unsubscribe(&self, id: u64) {
        self.inner().listeners.remove(&id);
    }
    pub fn steering_mode(&self) -> QueueMode {
        self.inner().steering.mode
    }
    pub fn follow_up_mode(&self) -> QueueMode {
        self.inner().follow_up.mode
    }
    pub fn set_steering_mode(&self, mode: QueueMode) {
        self.inner().steering.mode = mode;
    }
    pub fn set_follow_up_mode(&self, mode: QueueMode) {
        self.inner().follow_up.mode = mode;
    }
    pub fn steer(&self, message: AgentMessage) {
        self.inner().steering.messages.push_back(message);
    }
    pub fn follow_up(&self, message: AgentMessage) {
        self.inner().follow_up.messages.push_back(message);
    }
    pub fn clear_steering_queue(&self) {
        self.inner().steering.messages.clear();
    }
    pub fn clear_follow_up_queue(&self) {
        self.inner().follow_up.messages.clear();
    }
    pub fn clear_all_queues(&self) {
        let mut i = self.inner();
        i.steering.messages.clear();
        i.follow_up.messages.clear();
    }
    pub fn peek_queued_messages(&self) -> Vec<AgentMessage> {
        let i = self.inner();
        if i.steering.messages.is_empty() {
            i.follow_up.peek()
        } else {
            i.steering.peek()
        }
    }
    pub fn has_queued_messages(&self) -> bool {
        let i = self.inner();
        !i.steering.messages.is_empty() || !i.follow_up.messages.is_empty()
    }
    pub fn signal(&self) -> Option<CancellationToken> {
        self.inner().active.as_ref().map(|r| r.signal.clone())
    }
    pub fn abort(&self) {
        if let Some(s) = self.signal() {
            s.cancel();
        }
    }
    pub fn wait_for_idle(&self) -> impl Future<Output = ()> + Send + 'static {
        let rx = self.inner().active.as_ref().map(|r| r.idle.subscribe());
        async move {
            if let Some(mut rx) = rx {
                let _ = rx.wait_for(|b| *b).await;
            }
        }
    }
    pub fn reset(&self) -> Result<(), String> {
        let mut i = self.inner();
        if i.active.is_some() {
            return Err(
                "Agent is already processing. Wait for completion before resetting.".into(),
            );
        }
        i.state.context.messages = current_system(&i.state.context.messages)
            .into_iter()
            .collect();
        i.state.streaming_message = None;
        i.streaming_snapshot = None;
        i.state.error_message = None;
        i.state.pending_tool_calls.clear();
        i.steering.messages.clear();
        i.follow_up.messages.clear();
        Ok(())
    }
    pub async fn prompt(&self, text: &str, images: Vec<Value>) -> Result<(), String> {
        let mut content = vec![json!({"type":"text","text":text})];
        content.extend(images);
        let timestamp = self.inner().config.clock.timestamp();
        self.prompt_messages(vec![
            json!({"role":"user","content":content,"timestamp":timestamp}),
        ])
        .await
    }
    pub async fn prompt_messages(&self, messages: Vec<AgentMessage>) -> Result<(), String> {
        self.start(Some(messages)).await
    }
    pub async fn continue_run(&self) -> Result<(), String> {
        self.start(None).await
    }
    async fn start(&self, mut prompts: Option<Vec<AgentMessage>>) -> Result<(), String> {
        let (mut context, mut config, signal, skip) = {
            let mut i = self.inner();
            let mut skip = false;
            if i.active.is_some() {
                let message = if prompts.is_some() {
                    "Agent is already processing a prompt. Use steer() or followUp() to queue messages, or wait for completion."
                } else {
                    "Agent is already processing. Wait for completion before continuing."
                };
                return Err(message.into());
            }
            if prompts.is_none() {
                if i.state
                    .context
                    .messages
                    .iter()
                    .all(|m| m["role"] == "system")
                {
                    return Err("No messages to continue from".into());
                }
                if i.state
                    .context
                    .messages
                    .last()
                    .is_some_and(|m| m["role"] == "assistant")
                {
                    if !i.steering.messages.is_empty() {
                        prompts = Some(i.steering.drain());
                        skip = true;
                    } else if !i.follow_up.messages.is_empty() {
                        prompts = Some(i.follow_up.drain());
                    } else {
                        return Err("Cannot continue from message role: assistant".into());
                    }
                }
            }
            let signal = CancellationToken::new();
            i.active = Some(RunState {
                signal: signal.clone(),
                idle: watch::channel(false).0,
            });
            i.state.is_streaming = true;
            i.state.streaming_message = None;
            i.streaming_snapshot = None;
            i.state.error_message = None;
            let mut config = i.config.clone();
            config.model = i.state.model.clone();
            config.options.reasoning =
                (i.state.thinking_level != "off").then(|| i.state.thinking_level.clone());
            (i.state.context.clone(), config, signal, skip)
        };
        let _guard = RunGuard(self.clone());
        config.queues = Arc::new(Queues {
            agent: self.clone(),
            skip: AtomicBool::new(skip),
        });
        let agent = self.clone();
        let emit: EventSink = Arc::new(move |e| {
            let a = agent.clone();
            async move { a.process(e).await }.boxed()
        });
        let r = match prompts {
            Some(p) => run_agent_loop(p, context, config, emit, signal.clone()).await,
            None => run_agent_loop_continue(&mut context, config, emit, signal.clone()).await,
        };
        if let Err(e) = r {
            let m = {
                let i = self.inner();
                json!({"role":"assistant","content":[{"type":"text","text":""}],"api":i.state.model.api,"provider":i.state.model.provider,"model":i.state.model.id,"usage":Usage::default(),"stopReason":if signal.is_cancelled(){"aborted"}else{"error"},"errorMessage":e,"timestamp":i.config.clock.timestamp()})
            };
            for e in [
                AgentEvent::MessageStart { message: m.clone() },
                AgentEvent::MessageEnd { message: m.clone() },
                AgentEvent::TurnEnd {
                    message: m.clone(),
                    tool_results: Vec::new(),
                },
                AgentEvent::AgentEnd { messages: vec![m] },
            ] {
                self.process(e).await?;
            }
        }
        Ok(())
    }
    async fn process(&self, event: AgentEvent) -> Result<(), String> {
        let signal = {
            let mut i = self.inner();
            let s = &mut i.state;
            match &event {
                AgentEvent::MessageStart { message } => {
                    s.streaming_message = Some(message.clone());
                    i.streaming_snapshot = None;
                }
                AgentEvent::MessageUpdate { message, .. } => {
                    i.streaming_snapshot = Some(message.clone());
                }
                AgentEvent::MessageEnd { message } => {
                    s.streaming_message = None;
                    s.context.messages.push(message.clone());
                    i.streaming_snapshot = None;
                }
                AgentEvent::ToolExecutionStart { tool_call_id, .. } => {
                    s.pending_tool_calls.insert(tool_call_id.clone());
                }
                AgentEvent::ToolExecutionEnd { tool_call_id, .. } => {
                    s.pending_tool_calls.shift_remove(tool_call_id);
                }
                AgentEvent::TurnEnd { message, .. } if message["role"] == "assistant" => {
                    if let Some(error) = message["errorMessage"].as_str().filter(|s| !s.is_empty())
                    {
                        s.error_message = Some(error.into());
                    }
                }
                AgentEvent::AgentEnd { .. } => {
                    s.streaming_message = None;
                    i.streaming_snapshot = None;
                }
                _ => {}
            }
            i.active
                .as_ref()
                .ok_or("Agent listener invoked outside active run")?
                .signal
                .clone()
        };
        let mut last = 0;
        loop {
            let next = self
                .inner()
                .listeners
                .range((Excluded(last), Unbounded))
                .next()
                .map(|(id, l)| (*id, l.clone()));
            let Some((id, l)) = next else {
                break;
            };
            last = id;
            l(event.clone(), signal.clone()).await?;
        }
        Ok(())
    }
}
