use crate::{
    detect::DetectedClaudeCodeCli,
    events::{self, Turn},
    logging::Logs,
    models,
    pipe::Pipe,
    prompts::{self, Prompts},
    transcript,
};
use felan_extension::{
    Init, Result,
    config::Config,
    hooks::*,
    ui::{ContextUi, PresentationChange, UiStatusSeverity},
};
use felan_models::{
    AssistantMessageEvent as Event, AssistantMessageEventStream, CancellationToken, Context,
    EventSender, Message, Model, StopReason, StreamFn, StreamOptions,
};
use felan_runtime::{AgentRuntime, StorageScope};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const CONTINUE_AFTER_REWRITE: &str = "[Your context was compacted. What precedes this is a summary plus the most recent messages, ending with the tool result you were waiting for. Continue the task from there.]";
const CONTINUE_AFTER_RESUME: &str = "[Your session was interrupted and resumed. What precedes this ends with the tool result you were waiting for. Continue the task from there.]";

struct Live {
    pipe: Pipe,
    number: u64,
    ids: Vec<String>,
    model: String,
    key: Value,
    effort: Option<String>,
    inherited: bool,
    parked_signal: Option<CancellationToken>,
    session_id: Option<String>,
    cursor: usize,
}
#[derive(Default)]
struct Session {
    live: Option<Live>,
    resume: Option<(String, usize)>,
    rewritten: bool,
    rotate: bool,
}
async fn retire(state: &mut Session, live: Live) {
    if live.ids.is_empty() {
        let (stale, rotate) = live.pipe.retire().await;
        state.rewritten |= stale;
        state.rotate |= rotate;
    } else {
        live.pipe.close().await;
    }
}
#[derive(Default)]
struct Slot {
    state: tokio::sync::Mutex<Session>,
    cancel: CancellationToken,
}
#[derive(Default)]
struct Sessions {
    slots: HashMap<String, Arc<Slot>>,
    cwds: HashMap<String, String>,
    ui: HashMap<String, Arc<dyn ContextUi>>,
    summaries: HashMap<String, CancellationToken>,
}
#[derive(Clone)]
pub struct Provider {
    runtime: Arc<dyn AgentRuntime>,
    cli: DetectedClaudeCodeCli,
    config: Arc<Config>,
    prompts: Arc<Prompts>,
    sessions: Arc<Mutex<Sessions>>,
    cwd: Option<PathBuf>,
}
impl Provider {
    pub(crate) fn owns_runtime(&self, rt: &Arc<dyn AgentRuntime>) -> bool {
        Arc::ptr_eq(&self.runtime, rt)
    }
    pub fn new(
        runtime: Arc<dyn AgentRuntime>,
        cli: DetectedClaudeCodeCli,
        config: Arc<Config>,
        cwd: Option<PathBuf>,
    ) -> Self {
        Self {
            runtime,
            cli,
            config,
            cwd,
            prompts: Default::default(),
            sessions: Default::default(),
        }
    }
    async fn clear(&self, id: &str, forget: bool) {
        let slot = {
            let mut s = self.sessions.lock().unwrap();
            if forget {
                s.summaries.remove(id);
                s.cwds.remove(id);
                s.ui.remove(id);
            }
            if forget {
                s.slots.remove(id).inspect(|slot| slot.cancel.cancel())
            } else if id.is_empty() {
                None
            } else {
                Some(s.slots.entry(id.into()).or_default().clone())
            }
        };
        let Some(slot) = slot else { return };
        if forget {
            if let Ok(mut state) = slot.state.try_lock() {
                if let Some(live) = state.live.take() {
                    retire(&mut state, live).await;
                }
            } else {
                tokio::spawn(async move {
                    let mut state = slot.state.lock().await;
                    if let Some(live) = state.live.take() {
                        retire(&mut state, live).await;
                    }
                });
            }
        } else {
            let mut state = slot.state.lock().await;
            state.rewritten = true;
            if state.live.as_ref().is_some_and(|l| l.ids.is_empty())
                && let Some(live) = state.live.take()
            {
                retire(&mut state, live).await;
            }
        }
    }
    pub fn hooks(&self, init: &Init<'_>) -> Result<()> {
        let p = self.clone();
        let reg = &init.api.registration;
        reg.on::<SessionStart>(move |e, ctx| {
            let p = p.clone();
            Box::pin(async move {
                if matches!(
                    e.reason,
                    StartReason::New | StartReason::Resume | StartReason::Fork
                ) {
                    p.clear(&ctx.session_id, true).await;
                }
                let mut s = p.sessions.lock().unwrap();
                s.cwds.insert(ctx.session_id.clone(), ctx.cwd.clone());
                if let Some(ui) = ctx.ui.clone() {
                    s.ui.insert(ctx.session_id.clone(), ui);
                }
                Ok(None)
            })
        })?;
        macro_rules! summary {
            ($t:ty) => {{
                let p = self.clone();
                reg.on::<$t>(move |event, ctx| {
                    let p = p.clone();
                    Box::pin(async move {
                        p.sessions
                            .lock()
                            .unwrap()
                            .summaries
                            .insert(ctx.session_id.clone(), event.signal.clone());
                        Ok(None)
                    })
                })?;
            }};
        }
        summary!(SessionBeforeCompact);
        summary!(SessionBeforeTree);
        self.prompts.register(init)?;
        let p = self.clone();
        reg.on::<SessionShutdown>(move |_, ctx| {
            let p = p.clone();
            Box::pin(async move {
                p.clear(&ctx.session_id, true).await;
                Ok(None)
            })
        })?;
        let p = self.clone();
        reg.on::<ModelSelect>(move |e, ctx| {
            let p = p.clone();
            Box::pin(async move {
                let slot = p
                    .sessions
                    .lock()
                    .unwrap()
                    .slots
                    .get(&ctx.session_id)
                    .cloned();
                if let Some(slot) = slot {
                    let mut s = slot.state.lock().await;
                    if s.live
                        .as_ref()
                        .is_some_and(|l| e.model.provider != "claude-code" || e.model.id != l.model)
                        && let Some(l) = s.live.take()
                    {
                        retire(&mut s, l).await;
                    }
                }
                Ok(None)
            })
        })?;
        macro_rules! rewrite {
            ($t:ty) => {{
                let p = self.clone();
                reg.on::<$t>(move |_, ctx| {
                    let p = p.clone();
                    Box::pin(async move {
                        p.clear(&ctx.session_id, false).await;
                        Ok(None)
                    })
                })?;
            }};
        }
        rewrite!(SessionCompact);
        rewrite!(SessionTree);
        Ok(())
    }
    fn options(
        &self,
        summary: bool,
        cwd: &str,
        m: &Model,
        o: &StreamOptions,
        system: Option<&str>,
    ) -> Value {
        let id = models::cli_id(&m.id, &self.config);
        let effort = models::effort(m, o.reasoning.as_deref());
        let mut options = if summary {
            let mut v = json!({"cwd":cwd,"settings":{"autoMemoryEnabled":false},"tools":[],"strictMcpConfig":true,"settingSources":[],"skills":[],"persistSession":false,"model":id,"maxTurns":1});
            if let Some(sys) = system {
                v["systemPrompt"] = json!(sys);
            }
            v
        } else {
            let mut args = json!({"model":id});
            if self.config.get("strictMcpConfig").and_then(Value::as_bool) != Some(false) {
                args["strict-mcp-config"] = Value::Null;
            }
            if effort.is_some() {
                args["thinking-display"] = json!("summarized");
            }
            let mut sp = json!({"type":"preset","preset":"claude_code"});
            if let Some(sys) = system {
                sp["append"] = json!(sys);
            }
            let mut v = json!({"cwd":cwd,"tools":[],"permissionMode":"bypassPermissions","includePartialMessages":true,"settings":{"autoMemoryEnabled":self.config.get("autoMemoryEnabled").and_then(Value::as_bool).unwrap_or(false),"claudeMdExcludes":["**/CLAUDE.md","**/AGENTS.md","**/.claude/rules/**"],"includeGitInstructions":false},"systemPrompt":sp,"extraArgs":args});
            if o.reasoning.is_none()
                && m.reasoning
                && !m
                    .thinking_level_map
                    .as_ref()
                    .is_some_and(|map| map.get("off") == Some(&None))
            {
                v["thinking"] = json!({"type":"disabled"});
            }
            v
        };
        if let Some(e) = effort {
            options["effort"] = json!(e);
        }
        if let Some(path) = self.config.get("pathToClaudeCodeExecutable") {
            options["pathToClaudeCodeExecutable"] = path.clone();
        }
        options
    }
    async fn run(
        &self,
        m: &Model,
        c: &Context,
        o: &StreamOptions,
        t: &mut Turn,
        out: &EventSender,
    ) -> Result<()> {
        let id = o.session_id.as_deref().unwrap_or_default();
        let tools = c.tools.as_deref().unwrap_or_default();
        let (cwd, live, summary, slot, ui) = {
            let mut s = self.sessions.lock().unwrap();
            let live =
                !id.is_empty() && !id.starts_with("felan-models:") && s.cwds.contains_key(id);
            let summary = o.cache_retention.as_deref() == Some("none")
                || (!live
                    && tools.is_empty()
                    && matches!(c.messages.as_slice(), [Message::User(_)]));
            let owner = if summary {
                s.summaries
                    .iter()
                    .find(|(_, signal)| *signal == &o.signal)
                    .map_or(id, |(id, _)| id)
            } else {
                id
            };
            let cwd = self
                .cwd
                .clone()
                .or_else(|| s.cwds.get(owner).map(PathBuf::from))
                .unwrap_or_else(|| self.runtime.cwd().into());
            let slot = if summary {
                Arc::new(Slot::default())
            } else {
                s.slots.entry(id.into()).or_default().clone()
            };
            (cwd, live, summary, slot, s.ui.get(id).cloned())
        };
        if !summary
            && o.signal.is_cancelled()
            && matches!(c.messages.last(), Some(Message::ToolResult(_)))
            && let Ok(mut state) = slot.state.try_lock()
            && !state.rewritten
            && !state.live.as_ref().is_some_and(|live| {
                live.parked_signal
                    .as_ref()
                    .is_some_and(|signal| !signal.is_cancelled())
            })
        {
            if state
                .live
                .as_ref()
                .is_some_and(|live| live.parked_signal.is_some())
                && let Some(live) = state.live.take()
            {
                state.rotate = true;
                live.pipe.close().await;
            }
            if let Some((_, cursor)) = &mut state.resume {
                *cursor = c.messages.len();
            }
            t.finish_without_start(out);
            return Ok(());
        }
        let mut state = tokio::select! {biased;_=o.signal.cancelled()=>return Err("Operation aborted".into()),_=slot.cancel.cancelled()=>return Err("Operation aborted".into()),state=slot.state.lock()=>state};
        let work = async {
            let system = if summary {
                prompts::guard(c.system_prompt.as_deref().unwrap_or_default())?;
                c.system_prompt.clone()
            } else {
                let key = c.system_prompt.as_deref().unwrap_or_default();
                match self
                    .prompts
                    .project(key, tools.iter().any(|t| t.name == "read"))
                {
                    Ok(prompt) => prompt,
                    Err(error) => {
                        Logs::new(self.runtime.storage(StorageScope::Agent).root()).diagnostic(
                            "prompt_capture_unresolved",
                            json!({
                                "promptChars":key.encode_utf16().count(),
                                "knownKeys":self.prompts.len(),
                                "reentrantUserQuery":state.live.as_ref().is_some_and(|l| !l.ids.is_empty())
                                    && matches!(c.messages.last(), Some(Message::User(_)))
                                    && transcript::results(c).is_empty(),
                                "error":error,
                            }),
                        );
                        return Err(error);
                    }
                }
            };
            let options = self.options(summary, &cwd.to_string_lossy(), m, o, system.as_deref());
            let prompt = transcript::prompt(c);
            let results = transcript::results(c);
            let prior = transcript::prior(c);
            let mut key = options.clone();
            let effort = key
                .as_object_mut()
                .unwrap()
                .remove("effort")
                .and_then(|v| v.as_str().map(str::to_owned));
            let key = json!([key, tools]);
            'attempt: loop {
                let mut old = state.live.take();
                if old.as_ref().is_some_and(|live| live.pipe.was_discarded()) {
                    state.rotate = true;
                    old.take().unwrap().pipe.close().await;
                }
                if old
                    .as_ref()
                    .and_then(|live| live.parked_signal.as_ref())
                    .is_some_and(CancellationToken::is_cancelled)
                {
                    state.rotate = true;
                    old.take().unwrap().pipe.close().await;
                }
                if state.rewritten && old.as_ref().is_some_and(|l| !l.ids.is_empty()) {
                    state.rotate = true;
                    old.take().unwrap().pipe.discard().await;
                }
                let mut resumed = false;
                let mut unanswered = false;
                let mut awaiting_tools = false;
                let mut steered = false;
                if let Some(l) = &mut old {
                    let tool_result = !l.ids.is_empty()
                        && l.ids
                            .iter()
                            .all(|id| results.iter().any(|r| r["toolCallId"] == *id));
                    let next_prompt = l.ids.is_empty()
                        && live
                        && l.key == key
                        && l.effort.is_some() == effort.is_some()
                        && prior >= l.cursor
                        && (prior == l.cursor
                            || prior == l.cursor + 1
                                && matches!(c.messages[prior - 1], Message::Assistant(_)))
                        && prompt.is_some();
                    if tool_result || next_prompt {
                        let mut control = json!({"op":"continue","results":results,"prompt":prompt.clone().map(transcript::as_blocks)});
                        if next_prompt && l.effort != effort {
                            control["effort"] = json!(effort);
                        }
                        match l.pipe.send(&control).await {
                            Ok(Some(error)) => {
                                let l = old.take().expect("query rejected its steer");
                                state.resume = None;
                                state.rewritten = true;
                                l.pipe.finish_rejected_steer().await;
                                return Err(events::describe_failure(error, l.inherited));
                            }
                            Ok(None) => (),
                            Err(_) => {
                                if l.pipe.was_discarded() {
                                    state.rotate = true;
                                } else if tool_result {
                                    state.resume = None;
                                }
                                retire(&mut state, old.take().unwrap()).await;
                                continue 'attempt;
                            }
                        }
                        steered = tool_result && prompt.is_some();
                        awaiting_tools = tool_result;
                        unanswered = next_prompt;
                        l.number += 1;
                        l.effort = effort.clone();
                        l.ids.clear();
                        l.parked_signal = None;
                        resumed = true;
                    }
                }
                if !resumed && let Some(live) = old.take() {
                    retire(&mut state, live).await;
                }
                let previous = state.resume.clone();
                let preserve = !state.rewritten
                    && !resumed
                    && previous.as_ref().is_some_and(|(_, cursor)| prior < *cursor);
                let mut l = if resumed {
                    old.take().unwrap()
                } else {
                    let mut options = options.clone();
                    let mut history = None;
                    if !summary && prior > 0 && !preserve {
                        if let Some((id, cursor)) = &previous
                            && !state.rewritten
                            && !state.rotate
                            && (prior == *cursor
                                || prior == cursor + 1
                                    && matches!(c.messages[prior - 1], Message::Assistant(_)))
                        {
                            options["resume"] = json!(id);
                        } else {
                            history = Some(crate::history::convert(c, prior)?);
                        }
                    }
                    let plain_continuation = prompt.is_none()
                        && !summary
                        && !state.rewritten
                        && !matches!(c.messages.last(), Some(Message::ToolResult(_)));
                    let p = if let Some(prompt) = &prompt {
                        if summary {
                            prompt.clone()
                        } else {
                            transcript::as_blocks(prompt.clone())
                        }
                    } else if summary {
                        return Err(if o.cache_retention.as_deref() == Some("none") {
                            "runIsolatedSummary: one-off summary without a user prompt (last message is not user?)"
                        } else { "isolatedStreamFn: summarization prompt is empty" }.into());
                    } else {
                        transcript::as_blocks(json!(if state.rewritten {
                            CONTINUE_AFTER_REWRITE
                        } else if plain_continuation {
                            "[continue]"
                        } else {
                            CONTINUE_AFTER_RESUME
                        }))
                    };
                    let diagnostic = plain_continuation.then(|| json!({
                        "contextLength":c.messages.len(),
                        "messageRoles":c.messages.iter().enumerate().map(|(i,m)| format!("[{i}]{}", match m {Message::User(_)=>"user",Message::Assistant(_)=>"assistant",Message::ToolResult(_)=>"toolResult",Message::System(_)=>"system"})).collect::<Vec<_>>().join(" "),
                    }));
                    let pipe = Pipe::start(&self.cli, json!({"op":if summary{"summary"}else{"query"},"history":history,"rotate":state.rotate,"previous":previous.as_ref().map(|(id,_)|id),"agentDir":self.runtime.storage(StorageScope::Agent).root(),"diagnostic":diagnostic,"settings":self.config.as_ref(),"options":options,"tools":if summary{&[][..]}else{tools},"prompt":p,"live":live&&!summary&&!preserve}), ui.clone()).await?;
                    Live {
                        pipe,
                        number: 0,
                        model: m.id.clone(),
                        session_id: None,
                        cursor: 0,
                        key: key.clone(),
                        effort: effort.clone(),
                        ids: vec![],
                        inherited: false,
                        parked_signal: None,
                    }
                };
                t.inherited = l.inherited;
                let mut assistant_text = String::new();
                let mut completed_steer = false;
                let mut held_rate_limit: Option<Value> = None;
                loop {
                    let frame = match l.pipe.next().await {
                        Ok(v) => v,
                        Err(_) if awaiting_tools => {
                            state.resume = None;
                            l.pipe.close().await;
                            continue 'attempt;
                        }
                        Err(_) if unanswered => {
                            l.pipe.close().await;
                            continue 'attempt;
                        }
                        Err(e) => {
                            if resumed && !slot.cancel.is_cancelled() {
                                state.resume = None;
                            }
                            l.pipe.close().await;
                            return Err(events::describe_failure(e, t.inherited));
                        }
                    };
                    if unanswered
                        && (frame["retry"] == true
                            || frame["end"] == true
                            || frame["stale"] == true)
                    {
                        state.rewritten |= frame["stale"] == true;
                        state.rotate |= frame["rotate"] == true;
                        retire(&mut state, l).await;
                        continue 'attempt;
                    }
                    if frame["end"] == true {
                        if awaiting_tools {
                            state.resume = None;
                            l.pipe.close().await;
                            continue 'attempt;
                        }
                        if summary {
                            return Err("Claude Code summary returned empty text".into());
                        }
                        t.finish(out);
                        if completed_steer && let Some(sid) = &l.session_id {
                            state.resume = Some((sid.clone(), c.messages.len()));
                            state.rewritten = false;
                            state.rotate = false;
                        }
                        break;
                    }
                    if let Some(warning) = frame["sessionWarning"].as_str() {
                        if !slot.cancel.is_cancelled()
                            && let Some(ui) = ui.as_ref()
                        {
                            let _ = ui.present(PresentationChange::Notify(
                                UiStatusSeverity::Warning,
                                warning,
                            ));
                        }
                        continue;
                    }
                    if let Some(b) = frame["inherited"].as_bool() {
                        l.inherited = b;
                        t.inherited = b;
                        continue;
                    }
                    if let Some(error) = frame["queryError"].as_str() {
                        if !summary {
                            t.start(out);
                        }
                        return Err(events::describe_failure(error.into(), t.inherited));
                    }
                    if frame["continued"].as_u64() == Some(l.number) {
                        awaiting_tools = false;
                    } else if frame["turn"].as_u64() != Some(l.number) {
                        if awaiting_tools && frame["message"]["type"] == "rate_limit_event" {
                            held_rate_limit = Some(frame);
                        }
                        continue;
                    }
                    if let Some(held) = held_rate_limit.take() {
                        let event = &held["message"];
                        rate_limit(
                            &event["rate_limit_info"],
                            held["resetTime"].as_str(),
                            o,
                            m,
                            ui.as_deref(),
                            &slot.cancel,
                        )
                        .await;
                        t.accept(event, out, !steered, held["resetTime"].as_str());
                    }
                    if frame.get("continued").is_some() {
                        continue;
                    }
                    unanswered = false;
                    let v = &frame["message"];
                    if summary {
                        match v["type"].as_str() {
                            Some("assistant") => {
                                for b in v["message"]["content"].as_array().into_iter().flatten() {
                                    if b["type"] == "text" {
                                        assistant_text
                                            .push_str(b["text"].as_str().unwrap_or_default());
                                    }
                                }
                            }
                            Some("result") => {
                                if let Some(err) = events::failure(v, t.inherited) {
                                    return Err(err);
                                }
                                let text = v["result"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or(&assistant_text);
                                if text.trim().is_empty() {
                                    return Err("Claude Code summary returned empty text".into());
                                }
                                t.msg.content.push(felan_models::ContentBlock::Text {
                                    text: text.into(),
                                    text_signature: None,
                                });
                                t.stamp();
                                out.push(Event::Done {
                                    reason: StopReason::Stop,
                                    message: t.msg.clone(),
                                });
                                break;
                            }
                            _ => {}
                        }
                        continue;
                    }
                    if v["type"] == "system" && v["subtype"] == "init" {
                        if let Some(s) = v["session_id"].as_str() {
                            l.session_id = Some(s.into());
                        }
                        if let Some(active) = v["per_turn_effort_active"].as_bool() {
                            models::report_effort(&m.id, active);
                        }
                    }
                    if v["type"] == "rate_limit_event" {
                        rate_limit(
                            &v["rate_limit_info"],
                            frame["resetTime"].as_str(),
                            o,
                            m,
                            ui.as_deref(),
                            &slot.cancel,
                        )
                        .await;
                    }
                    if steered && v["type"] == "result" && events::failure(v, t.inherited).is_none()
                    {
                        completed_steer = true;
                    }
                    if t.accept(v, out, !steered, frame["resetTime"].as_str()) {
                        if t.msg.stop_reason == StopReason::Error {
                            let _ = l.pipe.retire().await;
                            return Ok(());
                        }
                        l.cursor = c.messages.len();
                        if !preserve && let Some(sid) = &l.session_id {
                            state.resume = Some((sid.clone(), l.cursor));
                            state.rewritten = false;
                            state.rotate = false;
                        }
                        l.ids = t.tool_ids();
                        l.parked_signal = (!l.ids.is_empty()).then(|| o.signal.clone());
                        if !l.ids.is_empty() {
                            l.pipe.park();
                        }
                        if !slot.cancel.is_cancelled() && (!l.ids.is_empty() || live && !preserve) {
                            state.live = Some(l);
                            return Ok(());
                        }
                        break;
                    }
                }
                l.pipe.close().await;
                return Ok(());
            }
        };
        tokio::select! {biased;_=o.signal.cancelled()=>{state.rotate=true;state.rewritten=true;Err("Operation aborted".into())},r=work=>r}
    }
}
async fn rate_limit(
    info: &Value,
    reset: Option<&str>,
    o: &StreamOptions,
    m: &Model,
    ui: Option<&dyn ContextUi>,
    cleared: &CancellationToken,
) {
    if let Some(cb) = &o.on_response {
        let mut h = IndexMap::new();
        let mut set = |k: &str, v: &Value| {
            if !v.is_null() {
                h.insert(
                    format!("anthropic-ratelimit-unified-{k}"),
                    v.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| felan_json::to_string(v)),
                );
            }
        };
        for (k, name) in [
            ("status", "status"),
            ("reset", "resetsAt"),
            ("representative-claim", "rateLimitType"),
            ("overage-status", "overageStatus"),
            ("overage-reset", "overageResetsAt"),
        ] {
            set(k, &info[name]);
        }
        for (k, v) in info["unifiedWindows"].as_object().into_iter().flatten() {
            let prefix = match k.as_str() {
                "five_hour" => "5h",
                "seven_day" => "7d",
                "seven_day_overage_included" => "7d_oi",
                v => v,
            };
            set(&format!("{prefix}-utilization"), &v["utilization"]);
            set(&format!("{prefix}-reset"), &v["resetsAt"]);
        }
        let _ = cb(200, h, m.clone()).await;
    }
    if info["status"] == "rejected"
        && !cleared.is_cancelled()
        && let Some(ui) = ui
    {
        let _ = ui.present(PresentationChange::Notify(
            UiStatusSeverity::Warning,
            &format!(
                "Claude subscription rate limit reached ({}) — resets at {}",
                info["rateLimitType"].as_str().unwrap_or("unknown"),
                reset.unwrap_or("unknown")
            ),
        ));
    }
}
impl StreamFn for Provider {
    fn stream(
        &self,
        m: &Model,
        c: &Context,
        o: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        let p = self.clone();
        let m = m.clone();
        let c = transcript::normalize(c.clone(), &self.prompts);
        let (out, stream) = AssistantMessageEventStream::channel();
        tokio::spawn(async move {
            let mut t = Turn::new(m.clone(), c.tools.as_deref().unwrap_or_default());
            if let Err(err) = p.run(&m, &c, &o, &mut t, &out).await {
                let aborted = err == "Operation aborted";
                t.fail(err, aborted, &out);
            }
        });
        Ok(stream)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::pipe;
    use felan_extension::ui::{Dialog, DialogAnswer, RequestOptions};
    use std::{
        fs,
        os::unix::{fs::PermissionsExt, fs::symlink},
        path::Path,
        time::Duration,
    };

    #[derive(Default)]
    struct Notices(Mutex<Vec<Value>>);
    #[async_trait::async_trait]
    impl ContextUi for Notices {
        fn present(&self, change: PresentationChange<'_>) -> Result<()> {
            if let PresentationChange::Notify(level, text) = change {
                self.0
                    .lock()
                    .unwrap()
                    .push(json!({"text":text,"level":level}));
            }
            Ok(())
        }
        fn tools_expanded(&self) -> Result<bool> {
            Ok(false)
        }
        async fn dialog(&self, _: Dialog, _: RequestOptions) -> Result<Option<DialogAnswer>> {
            Ok(None)
        }
    }

    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn original_provider_tool_turns() {
        if let Some(root) = fixture_root() {
            replay_tool_turns(&root).await;
        } else {
            run_fixture_case("provider::tests::original_provider_tool_turns", None).await;
        }
    }

    const ROOT: &str = "FELAN_CLAUDE_PROVIDER_FIXTURE_ROOT";

    fn fixture_root() -> Option<PathBuf> {
        if let Some(root) = std::env::var_os(ROOT) {
            assert_eq!(std::env::var_os("HOME").as_deref(), Some(root.as_os_str()));
            assert_eq!(
                std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from),
                Some(Path::new(&root).join("history"))
            );
            let path = Path::new(&root);
            assert!(path.starts_with("/tmp") || path.starts_with("/private/tmp"));
            assert!(
                path.file_name()
                    .unwrap()
                    .as_encoded_bytes()
                    .starts_with(b"cc-provider-replay-")
            );
            Some(root.into())
        } else {
            None
        }
    }

    async fn run_fixture_case(test: &str, logging_mode: Option<&str>) {
        let dir = tempfile::Builder::new()
            .prefix("cc-provider-replay-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path();
        let node = std::env::split_paths(&std::env::var_os("PATH").expect("Node on PATH"))
            .map(|dir| dir.join("node"))
            .find(|path| path.is_absolute() && path.is_file())
            .expect("Node on PATH");
        symlink(node, root.join("node")).unwrap();
        for name in ["claude", "agy"] {
            let path = root.join(name);
            fs::write(&path, "#!/bin/sh\nexit 127\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", test, "--nocapture"])
            .env_clear()
            .env(ROOT, root)
            .env("HOME", root)
            .env("TMPDIR", root)
            .env("PATH", root)
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .env("FELAN_DEPENDENCY_INSTALLS", "deny")
            .env("FELAN_AGENT_DIR", root.join("agent"))
            .env("CLAUDE_CONFIG_DIR", root.join("history"))
            .current_dir(root)
            .kill_on_drop(true);
        if let Some(mode) = logging_mode {
            cmd.env("FELAN_CLAUDE_LOGGING_MODE", mode)
                .env("FAKE_CLAUDE_MODE", "logging")
                .env("FAKE_CLAUDE_RECORD", root.join("calls.jsonl"))
                .env("CLAUDE_BRIDGE_RECORD_STREAM", root.join("stream.jsonl"))
                .env(
                    "CLAUDE_BRIDGE_DEBUG",
                    if mode == "disabled" { "0" } else { "1" },
                );
            if mode == "override" {
                cmd.env("CLAUDE_BRIDGE_DEBUG_PATH", root.join("custom/test.log"));
            }
        }
        let cmd = tokio::time::timeout(Duration::from_secs(60), cmd.output())
            .await
            .expect("Timed out waiting for the CLI fixture child")
            .unwrap();
        assert!(
            cmd.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&cmd.stdout),
            String::from_utf8_lossy(&cmd.stderr)
        );
    }

    #[tokio::test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    async fn original_cli_logging() {
        if let Some(root) = fixture_root() {
            let mode = std::env::var("FELAN_CLAUDE_LOGGING_MODE").unwrap();
            replay_logging(&root, &mode).await;
        } else {
            for mode in ["default", "override", "disabled"] {
                run_fixture_case("provider::tests::original_cli_logging", Some(mode)).await;
            }
        }
    }

    async fn replay_logging(root: &Path, mode: &str) {
        let cases = felan_json::parse(include_str!("../tests/cli-logging.json")).unwrap();
        let case = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["mode"] == mode)
            .unwrap();
        let agent_dir = root.join("agent");
        fs::create_dir(&agent_dir).unwrap();
        let mut fixture =
            String::from_utf8_lossy(include_bytes!("../tests/fake-claude.mjs")).into_owned();
        fixture.replace_range(
            .."#!/usr/bin/env node".len(),
            &format!("#!{}", root.join("node").display()),
        );
        let binary = root.join("fixture-claude");
        fs::write(&binary, fixture).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let cli = DetectedClaudeCodeCli {
            path: binary,
            version: "2.1.332".into(),
        };
        let config = Arc::new(Config::new());
        let runtime = Arc::new(
            felan_runtime::HostAgentRuntime::new(
                root,
                felan_runtime::HostAgentRuntimeOptions::new(
                    root.join("session"),
                    agent_dir.clone(),
                ),
            )
            .unwrap(),
        );
        pipe::probe(&cli, &config, &agent_dir).await.unwrap();
        let provider = Provider::new(runtime, cli, config.clone(), None);
        let model = models::selected(&config, None)
            .into_iter()
            .find(|m| m.id == "claude-haiku-4-5")
            .unwrap();
        let id = "logging-fixture";
        provider
            .sessions
            .lock()
            .unwrap()
            .cwds
            .insert(id.into(), root.to_str().unwrap().into());
        let options = StreamOptions {
            session_id: Some(id.into()),
            ..Default::default()
        };
        let mut context: Context = serde_json::from_value(
            json!({"messages":[{"role":"user","content":"hello","timestamp":0}]}),
        )
        .unwrap();
        let normal = provider
            .stream(&model, &context, options.clone())
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(normal.stop_reason, StopReason::Stop);
        let compact = StreamOptions {
            cache_retention: Some("none".into()),
            ..options.clone()
        };
        let summary = provider
            .stream(&model, &context, compact)
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(summary.stop_reason, StopReason::Stop);
        context.system_prompt = Some("Not captured.".into());
        let invalid = provider
            .stream(&model, &context, options)
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(invalid.stop_reason, StopReason::Error);
        provider.clear(id, true).await;

        let records = |name| {
            fs::read_to_string(root.join(name))
                .unwrap()
                .lines()
                .map(|line| felan_json::parse(line).unwrap())
                .collect::<Vec<_>>()
        };
        let expected = case["stream"]
            .as_array()
            .unwrap()
            .iter()
            .map(felan_json::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        assert_eq!(
            fs::read_to_string(root.join("stream.jsonl")).unwrap(),
            expected
        );

        let mut diag = records("agent/claude-bridge-diag.log");
        let timestamp = regex::Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$").unwrap();
        for row in &mut diag {
            let row = row.as_object_mut().unwrap();
            assert!(timestamp.is_match(row.shift_remove("ts").unwrap().as_str().unwrap()));
            assert!(
                !row.shift_remove("moduleInstanceId")
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .is_empty()
            );
        }
        assert_eq!(json!(diag), case["diag"]);

        let files = regex::Regex::new(r"^\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z-([\w-]+)-\d+\.log$")
            .unwrap();
        let debug_path = root.join(if mode == "override" {
            "custom/test.log"
        } else {
            "agent/claude-bridge.log"
        });
        let directory = debug_path.parent().unwrap().join("cc-cli-logs");
        let debug_files = records("calls.jsonl")
            .iter()
            .filter_map(|row| {
                let file = row["args"]
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .find_map(|arg| arg.strip_prefix("--debug-file="))?;
                let file = Path::new(file);
                assert_eq!(file.parent().unwrap(), directory);
                let name = files
                    .captures(file.file_name().unwrap().to_str().unwrap())
                    .unwrap();
                Some(json!({"role": &name[1], "text": fs::read_to_string(file).unwrap()}))
            })
            .collect::<Vec<_>>();
        assert_eq!(json!(debug_files), case["debugFiles"]);
        let mut stderr = Vec::new();
        let written_to = if let Ok(log) = fs::read_to_string(&debug_path) {
            for line in log.lines() {
                let (stamp, rest) = line.strip_prefix('[').unwrap().split_once("] [").unwrap();
                assert!(timestamp.is_match(stamp));
                let (instance, message) = rest.split_once("] ").unwrap();
                assert!(!instance.is_empty());
                if message.starts_with("[cli-stderr") {
                    stderr.push(message.to_owned());
                }
            }
            json!(debug_path.strip_prefix(root).unwrap())
        } else {
            Value::Null
        };
        stderr.sort_unstable();
        assert_eq!(json!(stderr), case["stderr"]);
        assert_eq!(written_to, case["debugPath"]);
    }

    async fn replay_tool_turns(root: &Path) {
        let expected = felan_json::parse(include_str!("../tests/cli-provider.json")).unwrap();
        let runtime = Arc::new(
            felan_runtime::HostAgentRuntime::new(
                root,
                felan_runtime::HostAgentRuntimeOptions::new(
                    root.join("session"),
                    root.join("agent"),
                ),
            )
            .unwrap(),
        );
        fs::create_dir(root.join("agent")).unwrap();
        fs::write(
            root.join("fake-claude.mjs"),
            include_bytes!("../tests/fake-claude.mjs"),
        )
        .unwrap();
        let config = Arc::new(Config::new());
        let model = models::selected(&config, None)
            .into_iter()
            .find(|m| m.id == "claude-haiku-4-5")
            .unwrap();
        for case in expected.as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let cli = DetectedClaudeCodeCli {
                path: root.join(format!("cli-{name}")),
                version: "2.1.332".into(),
            };
            let log = root.join(format!("{name}.jsonl"));
            let release = root.join(format!("{name}.release"));
            let q = |path: &Path| format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"));
            fs::write(&cli.path, format!("#!/bin/sh\nFAKE_CLAUDE_MODE={name} FAKE_CLAUDE_RECORD={} FAKE_CLAUDE_RELEASE={} exec {} {} \"$@\"\n", q(&log), q(&release), q(&root.join("node")), q(&root.join("fake-claude.mjs")))).unwrap();
            fs::set_permissions(&cli.path, fs::Permissions::from_mode(0o700)).unwrap();
            let p = Provider::new(runtime.clone(), cli, config.clone(), None);
            let ui = Arc::new(Notices::default());
            {
                let mut sessions = p.sessions.lock().unwrap();
                sessions.ui.insert(name.into(), ui.clone());
                sessions
                    .cwds
                    .insert(name.into(), root.to_str().unwrap().into());
            }
            let mut context: Context = serde_json::from_value(json!({
                "systemPrompt":"Captured system prompt.","tools":[{"name":"lookup","description":"Lookup","parameters":{"type":"object"}}],
                "messages":[{"role":"user","content":"use a Felan tool","timestamp":0}]
            })).unwrap();
            p.prompts.record(
                context.system_prompt.clone().unwrap(),
                felan_extension::hooks::PromptOptions {
                    custom_prompt: Some("Captured instructions.".into()),
                    ..Default::default()
                },
                "fixture",
            );
            let options = StreamOptions {
                session_id: Some(name.into()),
                ..Default::default()
            };
            if !case["asked"].is_null() {
                let asked = p
                    .stream(&model, &context, options.clone())
                    .unwrap()
                    .result()
                    .await
                    .unwrap();
                assert_eq!(
                    json!({"reason":asked.stop_reason,"content":asked.content}),
                    case["asked"],
                    "{name}: {asked:?}"
                );
                context.messages.push(Message::Assistant(Box::new(asked)));
                context.messages.push(serde_json::from_value(json!({"role":"toolResult","toolCallId":"toolu_fixture","toolName":"lookup","content":[{"type":"text","text":"local result"}],"isError":false,"timestamp":0})).unwrap());
            }
            let read_trace = || {
                fs::read_to_string(&log)
                    .unwrap()
                    .lines()
                    .map(|line| felan_json::parse(line).unwrap())
                    .collect::<Vec<_>>()
            };
            let result = if name.starts_with("steer") {
                context.messages.push(
                    serde_json::from_value(
                        json!({"role":"user","content":"Keep it short.","timestamp":0}),
                    )
                    .unwrap(),
                );
                let turn = p.stream(&model, &context, options).unwrap();
                wait_fixture(|| {
                    let trace = read_trace();
                    assert!(!trace.iter().any(|r| r["mcp"] == "tools/call"));
                    trace
                        .iter()
                        .any(|r| r["input"]["request"]["subtype"] == "get_settings")
                })
                .await;
                fs::write(&release, []).unwrap();
                turn.result().await.unwrap()
            } else {
                if name == "parked-self-answer" {
                    fs::write(&release, []).unwrap();
                    wait_fixture(|| !ui.0.lock().unwrap().is_empty()).await;
                }
                p.stream(&model, &context, options)
                    .unwrap()
                    .result()
                    .await
                    .unwrap()
            };
            let mut snapshot = json!({"reason":result.stop_reason,"content":result.content});
            if let Some(error) = &result.error_message {
                snapshot["error"] = json!(error);
            }
            assert_eq!(snapshot, case["result"], "{name}: {result:?}");
            assert_eq!(json!(*ui.0.lock().unwrap()), case["notices"], "{name}");
            let rows = read_trace();
            if let Some(expected) = case.get("toolReply") {
                let reply = rows
                    .iter()
                    .find(|row| row["mcp"] == "tools/call")
                    .map(|row| &row["result"])
                    .unwrap_or(&Value::Null);
                assert_eq!(reply, expected, "{name}");
            }
            let resumes: Vec<_> = rows
                .into_iter()
                .filter_map(|row| row["args"].as_array().cloned())
                .map(|args| {
                    let id = args
                        .iter()
                        .filter_map(Value::as_str)
                        .find_map(|arg| arg.strip_prefix("--resume="));
                    assert_ne!(id, Some("e185b140-bb58-4076-8d03-f8f22a423e7b"));
                    json!({"resumed":id.is_some()})
                })
                .collect();
            assert_eq!(json!(resumes), case["processes"], "{name}");
            p.clear(name, true).await;
        }
    }

    async fn wait_fixture(check: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !check() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("Timed out waiting for the CLI fixture");
    }
}
