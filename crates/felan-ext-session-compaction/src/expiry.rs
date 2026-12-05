use crate::{cache_state::prompt_cache_state, compact::can_compact};
use felan_extension::{
    ExtensionApi, ExtensionContext, Init, LoggerLevel, Result,
    hooks::{
        AgentSettled, AgentStart, ModelSelect, SessionBeforeFork, SessionBeforeSwitch,
        SessionCompact, SessionShutdown, SessionStart, SessionTree,
    },
    ui::PresentationChange,
};
use felan_protocol::UiStatusSeverity;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    runtime::Handle,
    task::AbortHandle,
    time::{Instant, sleep_until},
};

const MAX_TIMER_DELAY_MS: f64 = 2_147_483_647.;
const CACHE_EXPIRY_LEAD_MS: f64 = 20_000.;

#[derive(Default)]
struct State {
    generation: u64,
    timer: Option<AbortHandle>,
    attempt: Option<(u64, bool)>,
}

impl State {
    fn cancel_timer(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
}

pub(crate) struct Expiry {
    state: Mutex<State>,
    min_context_tokens: f64,
    now: Box<dyn Fn() -> f64 + Send + Sync>,
}

pub(crate) fn register(init: &mut Init<'_>) -> Result<Arc<Expiry>> {
    register_with_clock(init, epoch_ms)
}

fn register_with_clock(
    init: &mut Init<'_>,
    now: impl Fn() -> f64 + Send + Sync + 'static,
) -> Result<Arc<Expiry>> {
    let api = &init.api;
    let expiry = Arc::new(Expiry {
        state: Mutex::default(),
        min_context_tokens: api
            .config
            .get("minContextTokens")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0. && n.fract() == 0.)
            .unwrap_or(200_000.),
        now: Box::new(now),
    });
    if api
        .config
        .get("compactBeforeCacheExpiry")
        .and_then(Value::as_bool)
        == Some(false)
    {
        return Ok(expiry);
    }
    macro_rules! schedule_on {
        ($($event:ty),*) => { $(api.registration.on::<$event>({
            let expiry = Arc::clone(&expiry);
            let api = api.clone();
            move |_, ctx| Box::pin({
                expiry.schedule(ctx, &api, None);
                async { Ok(None) }
            })
        })?;)* };
    }
    macro_rules! cancel_on {
        ($reset:expr; $($event:ty),*) => { $(api.registration.on::<$event>({
            let expiry = Arc::clone(&expiry);
            let api = api.clone();
            move |_, ctx| Box::pin({
                expiry.cancel($reset);
                expiry.log(ctx, &api, "cancelled", None, None);
                async { Ok(None) }
            })
        })?;)* };
    }
    schedule_on!(SessionStart, AgentSettled, SessionTree, ModelSelect);
    cancel_on!(false; AgentStart);
    cancel_on!(true; SessionCompact, SessionShutdown, SessionBeforeSwitch, SessionBeforeFork);
    Ok(expiry)
}

impl Expiry {
    pub(crate) fn take_trigger(&self) -> bool {
        self.state
            .lock()
            .unwrap()
            .attempt
            .as_mut()
            .is_some_and(|(_, triggered)| std::mem::take(triggered))
    }

    fn cancel(&self, reset: bool) {
        let mut state = self.state.lock().unwrap();
        state.cancel_timer();
        if reset {
            state.attempt = None;
        }
    }

    fn schedule(
        self: &Arc<Self>,
        ctx: &ExtensionContext,
        api: &ExtensionApi,
        replace: Option<u64>,
    ) {
        let (generation, attempt) = {
            let mut state = self.state.lock().unwrap();
            if replace.is_some_and(|generation| generation != state.generation) {
                return;
            }
            state.cancel_timer();
            (state.generation, state.attempt.is_some())
        };
        if attempt {
            self.log(ctx, api, "compaction-in-progress", None, None);
            return;
        }
        let expires_at = match expiration(ctx) {
            Ok(Some(expires_at)) => expires_at,
            Ok(None) => return self.log(ctx, api, "cache-expiry-unknown", None, None),
            Err(_) => return self.log(ctx, api, "scheduler-error", None, None),
        };
        let time = (self.now)();
        if expires_at <= time {
            self.log(ctx, api, "cache-expired", Some(expires_at), None);
            return;
        }
        let Ok(runtime) = Handle::try_current() else {
            self.log(ctx, api, "scheduler-error", None, None);
            return;
        };
        let delay = (expires_at - CACHE_EXPIRY_LEAD_MS - time).clamp(0., MAX_TIMER_DELAY_MS) as u64;
        let deadline = Instant::now() + Duration::from_millis(delay);
        let weak = Arc::downgrade(self);
        let session_id = ctx.session_id.clone();
        let timer_api = api.clone();
        {
            let mut state = self.state.lock().unwrap();
            if state.generation != generation {
                return;
            }
            state.timer = Some(
                runtime
                    .spawn(async move {
                        if delay > 0 {
                            sleep_until(deadline).await;
                        }
                        if let Some(expiry) = weak.upgrade() {
                            {
                                let mut state = expiry.state.lock().unwrap();
                                if state.generation != generation {
                                    return;
                                }
                                state.timer.take();
                            }
                            let ctx = timer_api.actions.context();
                            if ctx.session_id == session_id {
                                expiry.fire(&ctx, &timer_api, generation).await;
                            }
                        }
                    })
                    .abort_handle(),
            );
        }
        self.log(ctx, api, "scheduled", Some(expires_at), None);
    }

    async fn fire(self: &Arc<Self>, ctx: &ExtensionContext, api: &ExtensionApi, generation: u64) {
        let expires_at = match expiration(ctx) {
            Ok(Some(expires_at)) => expires_at,
            Ok(None) => return self.log(ctx, api, "cache-expiry-unknown", None, None),
            Err(_) => return self.log(ctx, api, "scheduler-error", None, None),
        };
        if self
            .try_fire(ctx, api, generation, expires_at)
            .await
            .is_err()
        {
            self.log(ctx, api, "scheduler-error", Some(expires_at), None);
        }
    }

    async fn try_fire(
        self: &Arc<Self>,
        ctx: &ExtensionContext,
        api: &ExtensionApi,
        generation: u64,
        expires_at: f64,
    ) -> Result<()> {
        let time = (self.now)();
        if expires_at > time + CACHE_EXPIRY_LEAD_MS + 1_000. {
            self.schedule(ctx, api, Some(generation));
            return Ok(());
        }
        let log = |reason, tokens| self.log(ctx, api, reason, Some(expires_at), tokens);
        if expires_at <= time {
            log("cache-expired", None);
            return Ok(());
        }
        let session = ctx.session()?;
        if session.settings()?["compaction"]["enabled"] == false {
            log("auto-compaction-disabled", None);
            return Ok(());
        }
        if !session.is_idle()? {
            log("agent-busy", None);
            return Ok(());
        }
        if session.has_pending_messages()? {
            log("pending-messages", None);
            return Ok(());
        }
        let Some(tokens) = session
            .context_usage()?
            .and_then(|u| u.tokens)
            .filter(|n| n.is_finite())
        else {
            log("context-usage-unavailable", None);
            return Ok(());
        };
        if tokens < self.min_context_tokens {
            log("context-too-small", Some(tokens));
            return Ok(());
        }
        if !can_compact(ctx, api).await {
            log("model-unavailable", Some(tokens));
            return Ok(());
        }
        let remaining = (expires_at - (self.now)()) / 1_000.;
        if remaining <= 0. {
            log("cache-expired", None);
            return Ok(());
        }
        {
            let mut state = self.state.lock().unwrap();
            if state.generation != generation || state.attempt.is_some() {
                return Ok(());
            }
            state.attempt = Some((generation, true));
        }
        let attempt = Attempt {
            expiry: self,
            generation,
        };
        log("compact", Some(tokens));
        if let Some(ui) = &ctx.ui {
            let message = format!(
                "Prompt cache expires in {}s; compacting the idle session so the next request starts smaller.",
                remaining.ceil()
            );
            let _ = ui.present(PresentationChange::Notify(UiStatusSeverity::Info, &message));
        }
        let result = session.compact(None).await;
        drop(attempt);
        if let Err(error) = result {
            let error = error.to_ascii_lowercase();
            let reason = if error.contains("cancel") || error.contains("abort") {
                "compaction-cancelled"
            } else {
                "compaction-failed"
            };
            log(reason, Some(tokens));
        }
        Ok(())
    }

    fn log(
        &self,
        ctx: &ExtensionContext,
        api: &ExtensionApi,
        reason: &str,
        expires_at: Option<f64>,
        tokens: Option<f64>,
    ) {
        let id =
            String::from_utf16_lossy(&ctx.session_id.encode_utf16().take(256).collect::<Vec<_>>());
        let mut fields = json!({"sessionId":id,"reason":reason});
        if let Some(seconds) = expires_at
            .map(|ms| ((ms - (self.now)()) / 1_000.).ceil().max(0.))
            .filter(|n| n.is_finite())
        {
            fields["secondsLeft"] = json!(seconds);
        }
        if let Some(tokens) = tokens {
            fields["contextTokens"] = json!(tokens);
        }
        api.runtime
            .logger()
            .child(
                json!({"component":"session-compaction"})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .emit(
                LoggerLevel::Debug,
                fields.as_object().unwrap().clone(),
                Some("session compaction cache expiry"),
            );
    }
}

impl Drop for Expiry {
    fn drop(&mut self) {
        self.state.get_mut().unwrap().cancel_timer();
    }
}

struct Attempt<'a> {
    expiry: &'a Expiry,
    generation: u64,
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        let mut state = self.expiry.state.lock().unwrap();
        if state
            .attempt
            .is_some_and(|(generation, _)| generation == self.generation)
        {
            state.attempt.take();
        }
    }
}

fn expiration(ctx: &ExtensionContext) -> Result<Option<f64>> {
    ctx.read_transcript(|t| {
        prompt_cache_state(ctx.model.as_ref(), t.get_branch(None))
            .expires_at()
            .filter(|n| n.is_finite())
    })
}

fn epoch_ms() -> f64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as f64,
        Err(error) => -(error.duration().as_millis() as f64),
    }
}

#[cfg(test)]
#[path = "../tests/expiry_replay/mod.rs"]
mod replay;
