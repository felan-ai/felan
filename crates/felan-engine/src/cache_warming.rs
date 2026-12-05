use crate::{AgentSession, SessionHandle, h};
use felan_models::{
    AssistantMessageEventStream, CancellationToken, Context, Model, StopReason, StreamFn,
    StreamOptions, Usage, pricing::price_usage,
};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::{Instant, sleep_until};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Streaming,
    Idle,
}

fn mode(session: &AgentSession) -> Mode {
    let settings = session.settings.lock().unwrap();
    match settings.get("cacheWarming") {
        None => Mode::Off,
        Some(value) => match value.as_str() {
            Some("off") => Mode::Off,
            Some("streaming") => Mode::Streaming,
            _ => Mode::Idle,
        },
    }
}

#[derive(Default)]
pub(crate) struct Warmer {
    run: Mutex<Option<Arc<Run>>>,
    suspended: AtomicBool,
}

impl Warmer {
    pub(crate) fn cancel(&self) {
        if let Some(run) = self.run.lock().unwrap().take() {
            run.stop.cancel();
        }
    }

    pub(crate) fn set_suspended(&self, suspended: bool) {
        self.suspended.store(suspended, Ordering::Release);
        if suspended {
            self.cancel();
        }
    }

    pub(crate) fn settled(&self, session: &AgentSession) {
        let mut current = self.run.lock().unwrap();
        let Some(run) = current.as_ref() else { return };
        let horizon = run.horizon(true);
        if mode(session) != Mode::Idle
            || Instant::now() >= horizon
            || *run.next_due.lock().unwrap() > horizon
        {
            run.stop.cancel();
            *current = None;
        } else {
            run.idle.store(true, Ordering::Release);
        }
    }

    fn permitted(&self, session: &AgentSession) -> bool {
        !self.suspended.load(Ordering::Acquire)
            && !session.closing.load(Ordering::Acquire)
            && !session.closed.load(Ordering::Acquire)
    }

    fn start(
        &self,
        session: &AgentSession,
        handle: &SessionHandle,
        target: &Arc<dyn StreamFn>,
        model: &Model,
        context: &Context,
        options: &StreamOptions,
    ) {
        let mut current = self.run.lock().unwrap();
        if let Some(run) = current.take() {
            run.stop.cancel();
        }
        if !self.permitted(session) || mode(session) == Mode::Off || !selected(session, model) {
            return;
        }
        let Some(ttl) = ttl(model, options) else {
            return;
        };
        let delay =
            Duration::from_millis((ttl as f64 * 0.9).min((ttl - 10_000) as f64).floor() as u64);
        if delay > Duration::from_secs(3600) {
            return;
        }
        let started = Instant::now();
        let run = Arc::new(Run {
            anchor: session.read_transcript(|t| t.leaf_id().map(str::to_owned)),
            idle: AtomicBool::new(false),
            stop: CancellationToken::new(),
            started,
            next_due: Mutex::new(started + delay),
            delay,
            margin: (Duration::from_millis(ttl) - delay) / 2,
        });
        let mut options = options.clone();
        options.max_tokens = Some(1.);
        options.disable_continuation = true;
        options.max_retries = Some(0);
        options.signal = run.stop.clone();
        let replay = Replay {
            handle: handle.clone(),
            target: target.clone(),
            model: model.clone(),
            context: context.clone(),
            options,
        };
        *current = Some(run.clone());
        tokio::spawn(async move {
            tokio::select! {
                biased;
                () = run.stop.cancelled() => {},
                () = run.refresh(replay) => {},
            }
        });
    }
}

impl Drop for Warmer {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) struct SessionStream {
    pub(crate) session: SessionHandle,
    pub(crate) active: Arc<dyn StreamFn>,
    pub(crate) replay: Arc<dyn StreamFn>,
}

impl StreamFn for SessionStream {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        if let Ok(session) = self.session.session()
            && options.session_id.as_deref() == Some(&session.context.session_id)
        {
            session.cache_warmer.start(
                &session,
                &self.session,
                &self.replay,
                model,
                context,
                &options,
            );
        }
        self.active.stream(model, context, options)
    }
}

fn selected(session: &AgentSession, model: &Model) -> bool {
    let (active, _) = session.agent.selection();
    active.id == model.id && active.provider == model.provider
}

fn ttl(model: &Model, options: &StreamOptions) -> Option<u64> {
    if model.api == "anthropic-messages"
        && options
            .reasoning
            .as_deref()
            .is_some_and(|level| level != "off")
        && model
            .compat
            .as_ref()
            .and_then(|compat| compat.get("forceAdaptiveThinking"))
            .and_then(serde_json::Value::as_bool)
            != Some(true)
    {
        return None;
    }
    let retention = options.cache_retention.as_deref().unwrap_or_else(|| {
        let long = options.env.get("PI_CACHE_RETENTION").map_or_else(
            || std::env::var("PI_CACHE_RETENTION").is_ok_and(|value| value == "long"),
            |value| value == "long",
        );
        if long { "long" } else { "short" }
    });
    if !matches!(retention, "short" | "long") {
        return None;
    }
    let millis = model.prompt_cache.as_ref()?[retention].as_f64()? * 1000.;
    (millis > 10_000.).then_some(millis as u64)
}

struct Run {
    anchor: Option<String>,
    idle: AtomicBool,
    stop: CancellationToken,
    started: Instant,
    next_due: Mutex<Instant>,
    delay: Duration,
    margin: Duration,
}

struct Replay {
    handle: SessionHandle,
    target: Arc<dyn StreamFn>,
    model: Model,
    context: Context,
    options: StreamOptions,
}

impl Run {
    fn horizon(&self, idle: bool) -> Instant {
        self.started + Duration::from_secs(if idle { 1800 } else { 3600 })
    }

    fn current(&self, session: &AgentSession, model: &Model) -> bool {
        let mode = mode(session);
        !self.stop.is_cancelled()
            && session.cache_warmer.permitted(session)
            && (mode == Mode::Idle || mode == Mode::Streaming && !self.idle.load(Ordering::Acquire))
            && selected(session, model)
            && session.read_transcript(|t| {
                let mut leaf = t.leaf_id();
                while leaf != self.anchor.as_deref() {
                    let Some(entry) = leaf.and_then(|id| t.entry(id)) else {
                        return false;
                    };
                    if matches!(
                        entry["type"].as_str(),
                        Some("compaction" | "branch_summary")
                    ) {
                        return false;
                    }
                    leaf = entry["parentId"].as_str();
                }
                true
            })
    }

    async fn refresh(&self, replay: Replay) {
        let mut due = self.started + self.delay;
        loop {
            *self.next_due.lock().unwrap() = due;
            let idle = self.idle.load(Ordering::Acquire);
            if due > self.horizon(idle) {
                return;
            }
            sleep_until(due).await;
            let idle = self.idle.load(Ordering::Acquire);
            let deadline = (due + self.margin).min(self.horizon(idle));
            let Ok(session) = replay.handle.session() else {
                return;
            };
            if Instant::now() > deadline || !self.current(&session, &replay.model) {
                return;
            }
            let tokens = session.read_transcript(|t| {
                let mut entry = t.leaf_entry();
                while let Some(row) = entry {
                    if row["type"] == "message" && row["message"]["role"] == "assistant" {
                        let usage = &row["message"]["usage"];
                        return ["input", "cacheRead", "cacheWrite"]
                            .iter()
                            .filter_map(|key| usage[*key].as_f64())
                            .sum();
                    }
                    entry = row["parentId"].as_str().and_then(|id| t.entry(id));
                }
                0.
            });
            let mut decision = decision(&replay.model, tokens, idle);
            let original_action = decision.action;
            let action = session
                .runner
                .cache_warming_decision(&mut decision, &session.context())
                .await;
            if action == h::WarmingAction::Stop
                || Instant::now() > deadline
                || !self.current(&session, &replay.model)
            {
                return;
            }
            drop(session);
            if let Ok(stream) =
                replay
                    .target
                    .stream(&replay.model, &replay.context, replay.options.clone())
                && let Ok(message) = stream.result().await
                && !matches!(message.stop_reason, StopReason::Error | StopReason::Aborted)
                && let Ok(session) = replay.handle.session()
                && self.current(&session, &replay.model)
            {
                let entry = session
                    .transcript
                    .lock()
                    .unwrap()
                    .append_usage(
                        "cache_warm",
                        &message.provider,
                        message.response_model.as_deref().unwrap_or(&message.model),
                        json!(message.usage),
                        (action != original_action).then_some("extension override"),
                    )
                    .cloned();
                if let Ok(entry) = entry {
                    session.emit(json!({"type":"entry_appended","entry":entry}));
                }
            }
            due = Instant::now() + self.delay;
        }
    }
}

fn decision(model: &Model, tokens: f64, idle: bool) -> h::CacheWarmingDecision {
    let price = |mut usage: Usage| {
        price_usage(&mut usage, &model.cost, Some(-1.));
        usage.cost.total
    };
    let hit = price(Usage {
        cache_read: tokens,
        ..Default::default()
    });
    let miss = if model.cost.cache_write > 0. {
        price(Usage {
            cache_write: tokens,
            ..Default::default()
        })
    } else {
        price(Usage {
            input: tokens,
            ..Default::default()
        })
    };
    let warm_cost = price(Usage {
        cache_read: tokens,
        output: 1.,
        ..Default::default()
    });
    let miss_cost = (miss - hit).max(0.);
    let continuation_probability = if idle { 0.15 } else { 1. };
    let action = if continuation_probability * miss_cost - warm_cost >= 0.05 {
        h::WarmingAction::Warm
    } else {
        h::WarmingAction::Stop
    };
    h::CacheWarmingDecision {
        warm_cost,
        miss_cost,
        continuation_probability,
        action,
    }
}
