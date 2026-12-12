use crate::*;
use felan_models::ContentBlock;
#[derive(Default)]
pub struct PromptInput {
    pub images: Option<Vec<ContentBlock>>,
    pub source: Option<h::InputSource>,
    pub streaming_behavior: Option<h::StreamingBehavior>,
    pub expand: Option<bool>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Submission {
    Started,
    Deferred,
    Handled,
    Queued,
}
pub(crate) enum Deferred {
    User(String, PromptInput),
    Custom(Value),
}
pub(crate) struct Activity<'a>(&'a watch::Sender<usize>);
impl<'a> Activity<'a> {
    pub(crate) fn new(tx: &'a watch::Sender<usize>) -> Self {
        tx.send_modify(|n| *n += 1);
        Self(tx)
    }
}
impl Drop for Activity<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}
struct Active<'a>(&'a AgentSession);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.reply_barrier.lock().unwrap().take();
        *self.0.run_options.lock().unwrap() = None;
        *self.0.deferred.lock().unwrap() = None;
        self.0.finish_classification();
        if let Some(dynamic) = &self.0.dynamic_thinking {
            dynamic.clear_pending();
        }
        self.0.busy.send_replace(false);
    }
}
const QUEUED_IMAGES: &str = "_felanQueuedImages";

pub(crate) fn take_queued_image_flag(message: &mut Value) -> bool {
    message["role"] == "user"
        && message
            .as_object_mut()
            .and_then(|m| m.shift_remove(QUEUED_IMAGES))
            .is_some()
}

pub type QueueObserver<'a> = dyn Fn(&Value) -> Result<()> + Sync + 'a;

pub(crate) struct ReplyBarrier {
    pub started: tokio::sync::oneshot::Sender<()>,
    pub accepted: tokio::sync::oneshot::Receiver<()>,
}

enum StartSignal {
    Preflight(tokio::sync::oneshot::Sender<()>),
    Reply(ReplyBarrier),
}

impl AgentSession {
    pub fn has_prompt_hooks(&self) -> bool {
        self.runner.has_handlers::<h::Input>()
            || self.runner.has_handlers::<h::BeforeAgentStart>()
            || self.dynamic_thinking.is_some()
    }
    pub async fn prompt(&self, text: &str) -> Result<Submission> {
        self.prompt_with(text, PromptInput::default()).await
    }
    pub async fn prompt_with(&self, text: &str, input: PromptInput) -> Result<Submission> {
        self.input(text, input, false, None, None).await
    }
    pub async fn prompt_before_reply(
        &self,
        text: &str,
        input: PromptInput,
        started: tokio::sync::oneshot::Sender<()>,
        accepted: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<Submission> {
        self.input(
            text,
            input,
            false,
            None,
            Some(StartSignal::Reply(ReplyBarrier { started, accepted })),
        )
        .await
    }
    pub async fn steer(&self, text: &str) -> Result<Submission> {
        self.input(
            text,
            PromptInput {
                streaming_behavior: Some(h::StreamingBehavior::Steer),
                ..Default::default()
            },
            true,
            None,
            None,
        )
        .await
    }
    pub async fn follow_up(&self, text: &str) -> Result<Submission> {
        self.input(
            text,
            PromptInput {
                streaming_behavior: Some(h::StreamingBehavior::FollowUp),
                ..Default::default()
            },
            true,
            None,
            None,
        )
        .await
    }
    pub async fn queue_input(
        &self,
        text: &str,
        input: PromptInput,
        observe: &QueueObserver<'_>,
    ) -> Result<Submission> {
        self.input(text, input, true, Some(observe), None).await
    }
    pub async fn deliver_input(
        &self,
        text: &str,
        input: PromptInput,
        observe: &QueueObserver<'_>,
        started: tokio::sync::oneshot::Sender<()>,
    ) -> Result<Submission> {
        self.input(
            text,
            input,
            false,
            Some(observe),
            Some(StartSignal::Preflight(started)),
        )
        .await
    }
    async fn input(
        &self,
        text: &str,
        input: PromptInput,
        queue: bool,
        observe: Option<&QueueObserver<'_>>,
        started: Option<StartSignal>,
    ) -> Result<Submission> {
        if self.closed.load(Ordering::Acquire) {
            return Err("Session is closed".into());
        }
        if !queue && let Some(actions) = self.deferred.lock().unwrap().as_mut() {
            actions.push(Deferred::User(text.into(), input));
            return Ok(Submission::Deferred);
        }
        let expand = input.expand.unwrap_or(true);
        if (queue || expand)
            && let Some(cmd) = text.strip_prefix('/')
        {
            let (name, args) = cmd.split_once(' ').unwrap_or((cmd, ""));
            if let Some(c) = self
                .runner
                .commands()
                .into_iter()
                .find(|c| c.invocation_name == name)
            {
                if queue {
                    return Err(format!(
                        "Extension command \"/{name}\" cannot be queued. Use prompt() or execute the command when not streaming."
                    ));
                }
                if let Err(message) = (c.command.handler)(args, &self.context()).await {
                    self.diagnostics.lock().unwrap().push(json!({"type":"error","extensionPath":format!("command:{name}"),"event":"command","message":message}));
                }
                return Ok(Submission::Handled);
            }
        }
        let _preflight = Activity::new(&self.activities);
        let mut text = text.to_string();
        let mut images = input.images.map(Arc::new);
        let behavior = input.streaming_behavior;
        let e = h::Input {
            text: text.clone(),
            images: images.clone(),
            source: input.source.unwrap_or(h::InputSource::Interactive),
            streaming_behavior: behavior.filter(|_| self.is_streaming()),
        };
        let preflight = (!queue && !self.is_streaming())
            .then_some(self.turn_classification.as_ref())
            .flatten();
        let abort_generation = preflight.map(|_| self.abort_generation.load(Ordering::Acquire));
        if let Some(registry) = preflight {
            registry.start(self, &text, images.as_ref().map_or(0, |v| v.len()));
        }
        struct Preflight<'a>(Option<&'a Arc<crate::turn_classification::Registry>>);
        impl Drop for Preflight<'_> {
            fn drop(&mut self) {
                if let Some(registry) = self.0 {
                    registry.finish();
                }
            }
        }
        let _preflight_cleanup = Preflight(preflight);
        match self.runner.input(e, &self.context()).await {
            h::InputReply::Handled => return Ok(Submission::Handled),
            h::InputReply::Continue => (),
            h::InputReply::Transform { text: t, images: i } => {
                text = t;
                images = i.or(images);
            }
        }
        if expand {
            let skills = self.base.lock().unwrap().skills.clone();
            text = prompt::expand(&*self.rt, &skills, &text).await;
        }
        let images = images.map(Arc::unwrap_or_clone);
        if queue || self.is_streaming() {
            let behavior=behavior.ok_or("Agent is already processing. Specify streamingBehavior ('steer' or 'followUp') to queue the message.")?;
            let mut m = self.user(&text, images.as_deref());
            if let Some(observe) = observe {
                observe(&m)?;
            }
            if images.as_ref().is_some_and(|images| !images.is_empty()) {
                m[QUEUED_IMAGES] = json!(true);
            }
            {
                let mut p = self.pending.lock().unwrap();
                match behavior {
                    h::StreamingBehavior::Steer => p.steering.push(text),
                    h::StreamingBehavior::FollowUp => p.follow_up.push(text),
                }
            }
            self.queue_update();
            match behavior {
                h::StreamingBehavior::Steer => self.agent.steer(m),
                h::StreamingBehavior::FollowUp => self.agent.follow_up(m),
            }
            return Ok(Submission::Queued);
        }
        if !self.selected.load(Ordering::Acquire) {
            return Err("No model selected.".into());
        }
        let (model, _) = self.agent.selection();
        if !self.models.has_configured_auth(&model.provider).await? {
            return Err(format!("No API key found for {}.", model.provider));
        }
        self.start_notified(
            h::Trigger::User {
                prompt: text,
                images,
            },
            started,
            abort_generation,
        )
        .await?;
        Ok(Submission::Started)
    }
    pub(crate) async fn normalize_images(
        &self,
        prompt: String,
        images: Option<Vec<ContentBlock>>,
    ) -> Result<(String, Option<Vec<ContentBlock>>)> {
        let Some(images) = images.filter(|images| !images.is_empty()) else {
            return Ok((prompt, None));
        };
        let auto_resize = self.settings.lock().unwrap()["images"]["autoResize"] != false;
        let model = self.agent.selection().0;
        tokio::task::spawn_blocking(move || {
            let (prompt, images) =
                felan_tools::normalize_prompt_images(prompt, images, &model, auto_resize);
            (prompt, Some(images))
        })
        .await
        .map_err(|error| error.to_string())
    }
    fn user(&self, text: &str, images: Option<&[ContentBlock]>) -> Value {
        json!({"role":"user","content":self.user_content(text, images),"timestamp":self.clock.timestamp()})
    }
    pub(crate) fn user_content(&self, text: &str, images: Option<&[ContentBlock]>) -> Value {
        let mut content = vec![json!({"type":"text","text":text})];
        content.extend(images.into_iter().flatten().map(|i| json!(i)));
        Value::Array(content)
    }
    pub(crate) fn custom(&self, m: h::CustomMessage) -> Value {
        let mut v = json!({"role":"custom","customType":m.custom_type,"content":m.content,"display":m.display});
        if let Some(d) = m.details {
            v["details"] = d;
        }
        v["timestamp"] = json!(self.clock.timestamp());
        v
    }
    pub(crate) fn queue_update(&self) {
        let event = {
            let p = self.pending.lock().unwrap();
            json!({"type":"queue_update","steering":p.steering,"followUp":p.follow_up})
        };
        self.emit(event);
    }
    pub fn queue_len(&self) -> usize {
        let p = self.pending.lock().unwrap();
        p.steering.len() + p.follow_up.len()
    }
    pub fn queues(&self) -> (Vec<String>, Vec<String>) {
        let p = self.pending.lock().unwrap();
        (p.steering.clone(), p.follow_up.clone())
    }
    pub fn clear_queue(&self) -> (Vec<String>, Vec<String>) {
        let queues = {
            let mut p = self.pending.lock().unwrap();
            (
                std::mem::take(&mut p.steering),
                std::mem::take(&mut p.follow_up),
            )
        };
        self.agent.clear_all_queues();
        self.queue_update();
        queues
    }
    pub(crate) fn persist(&self, m: &Value) -> Result<String> {
        let mut t = self.transcript.lock().unwrap();
        match m["role"].as_str() {
            Some("custom") => t.append_custom_message_entry(
                m["customType"].as_str().ok_or("Missing customType")?,
                m["content"].clone(),
                m["display"] == true,
                m.get("details").cloned(),
            ),
            _ => t.append_message(m.clone()),
        }
        .map_err(err)
    }
    pub fn record_bash_result(
        &self,
        command: &str,
        output: String,
        exit_code: Option<i32>,
        truncated: bool,
        full_output: Option<String>,
        exclude: bool,
    ) -> Result<()> {
        let mut m = json!({"role":"bashExecution","command":command,"output":output});
        if let Some(code) = exit_code {
            m["exitCode"] = code.into();
        }
        m["cancelled"] = exit_code.is_none().into();
        m["truncated"] = truncated.into();
        if let Some(path) = full_output {
            m["fullOutputPath"] = path.into();
        }
        m["timestamp"] = self.clock.timestamp().into();
        m["excludeFromContext"] = exclude.into();
        self.pending.lock().unwrap().bash.push(m);
        if !self.is_streaming() {
            self.flush_bash()?;
        }
        Ok(())
    }
    pub(crate) fn flush_bash(&self) -> Result<()> {
        let messages = std::mem::take(&mut self.pending.lock().unwrap().bash);
        if !messages.is_empty() {
            for m in messages {
                self.persist(&m)?;
            }
            self.agent
                .set_messages(self.read_transcript(|t| t.build_session_context().messages));
        }
        Ok(())
    }
    pub(crate) fn append_custom(&self, m: Value) -> Result<()> {
        self.persist(&m)?;
        self.agent
            .set_messages(self.read_transcript(|t| t.build_session_context().messages));
        self.emit(json!({"type":"message_start","message":m}));
        self.emit(json!({"type":"message_end","message":m}));
        Ok(())
    }
    pub(crate) fn flush_custom(&self) -> Result<()> {
        let pending = std::mem::take(&mut self.pending.lock().unwrap().custom);
        for m in pending {
            self.append_custom(m)?;
        }
        Ok(())
    }
    pub(crate) async fn start(&self, trigger: h::Trigger) -> Result<()> {
        self.start_notified(trigger, None, None).await
    }
    async fn start_notified(
        &self,
        trigger: h::Trigger,
        started: Option<StartSignal>,
        abort_generation: Option<u64>,
    ) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err("Session is closed".into());
        }
        if self.summary.lock().unwrap().is_some() {
            return Err("Agent is already processing.".into());
        }
        let _activity = Activity::new(&self.activities);
        if !self.busy.send_if_modified(|b| {
            if *b {
                false
            } else {
                self.aborted.store(false, Ordering::Release);
                *b = true;
                true
            }
        }) {
            return Err("Agent is already processing.".into());
        }
        let _guard = Active(self);
        if abort_generation
            .is_some_and(|generation| generation != self.abort_generation.load(Ordering::Acquire))
        {
            return Ok(());
        }
        let reply = match started {
            Some(StartSignal::Preflight(started)) => {
                let _ = started.send(());
                None
            }
            Some(StartSignal::Reply(reply)) => Some(reply),
            None => None,
        };
        let previous = self.read_transcript(|t| {
            t.build_session_projection()
                .entries
                .into_iter()
                .rev()
                .find_map(|e| {
                    let m = e
                        .messages
                        .into_iter()
                        .rev()
                        .find(|m| m["role"] == "assistant")?;
                    Some((m, e.source_entry["id"].as_str()?.to_owned()))
                })
        });
        if let Some((m, id)) = previous {
            self.check_compaction(&m, &id, false).await?;
        }
        if self.aborted.load(Ordering::Acquire) {
            return Ok(());
        }

        let request = match (&self.turn_classification, &trigger) {
            (Some(registry), h::Trigger::User { prompt, images }) => {
                let image_count = images.as_ref().map_or(0, Vec::len);
                registry.start(self, prompt, image_count);
                self.dynamic_thinking.as_ref().map(|_| {
                    felan_extension::automation::ClassificationRequest {
                        prompt: prompt.clone(),
                        image_count,
                    }
                })
            }
            _ => None,
        };
        let base = self.base_prompt_options();
        let selected = base.selected_tools.clone();
        let mut e = h::BeforeAgentStart::new(trigger.clone(), base, Arc::new(prompt::render));
        let returned = self
            .runner
            .before_agent_start(&mut e, &self.context())
            .await;
        if let (Some(dynamic), Some(request)) = (&self.dynamic_thinking, &request) {
            dynamic.apply(self, request).await?;
        }
        self.finish_classification();
        if self.aborted.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut opts = e.options();
        if let Some(text) = &self.child_instructions {
            opts.sections
                .insert("child_instructions".into(), text.clone());
        }
        if opts.selected_tools == selected {
            opts.selected_tools = self.active_tools();
        }
        self.apply_tools(&opts.selected_tools);
        opts.selected_tools = self.active_tools();
        opts.hidden_tools = self.base.lock().unwrap().hidden_tools.clone();
        let now = self.clock.timestamp();
        let mut messages = vec![match trigger {
            h::Trigger::User { prompt, images } => {
                let (prompt, images) = self.normalize_images(prompt, images).await?;
                self.user(&prompt, images.as_deref())
            }
            h::Trigger::Custom { message } => message,
        }];
        let (model, thinking) = self.agent.selection();
        opts.model = Some((&model).into());
        let update = self
            .agent
            .read_messages(|history| prompt::patch(&opts, history, now))?;
        if let Some(update) = update {
            messages.insert(0, update);
        }
        messages.append(&mut self.pending.lock().unwrap().next_turn);
        messages.extend(returned.into_iter().map(|m| self.custom(m)));
        *self.run_options.lock().unwrap() = Some(opts);
        self.flush_custom()?;
        {
            let mut t = self.transcript.lock().unwrap();
            if let Some(level) = t.get_branch(None).into_iter().rev().find_map(|e| {
                (e["type"] == "thinking_level_change")
                    .then(|| e["thinkingLevel"].as_str())
                    .flatten()
            }) && clamp_thinking_level(&model, level) != thinking
            {
                t.append_thinking_level_change(&thinking).map_err(err)?;
            }
        }
        let result = async {
            if let Some(reply) = reply {
                *self.reply_barrier.lock().unwrap() = Some(reply);
            }
            self.agent.prompt_messages(messages).await?;
            while !self.aborted.load(Ordering::Acquire) {
                let last = self.last_assistant.lock().unwrap().take();
                let resume = if let Some((message, id)) = last {
                    self.retry(&message, &id).await?
                        || self.check_compaction(&message, &id, true).await?
                } else {
                    false
                };
                if !resume && !self.agent.has_queued_messages() && !self.before_settle().await? {
                    break;
                }
                if self.aborted.load(Ordering::Acquire) {
                    break;
                }
                self.agent.continue_run().await?;
            }
            Ok(())
        }
        .await;
        self.flush_custom()?;
        *self.run_options.lock().unwrap() = None;
        let aborted = self.aborted.load(Ordering::Acquire);
        if aborted {
            self.end_retry(Some(&json!("Retry cancelled")));
        }
        if let Some(dynamic) = &self.dynamic_thinking
            && !aborted
            && result.is_ok()
            && *self.outcome.lock().unwrap() == h::Outcome::Completed
        {
            dynamic.settle(self).await;
        }
        self.cache_warmer.settled(self);
        *self.deferred.lock().unwrap() = Some(vec![]);
        self.runner
            .notify(&mut h::AgentSettled { aborted }, &self.context())
            .await;
        self.emit(json!({"type":"agent_settled","aborted":aborted}));
        let actions = self.deferred.lock().unwrap().take().unwrap_or_default();
        drop(_guard);
        for action in actions {
            match action {
                Deferred::User(text, input) => {
                    Box::pin(self.input(&text, input, false, None, None)).await?;
                }
                Deferred::Custom(message) => {
                    Box::pin(self.start(h::Trigger::Custom { message })).await?
                }
            }
        }
        result
    }
}
