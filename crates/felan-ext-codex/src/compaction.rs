use crate::policy::eligible;
use felan_extension::{
    ExtensionContext, Init, Result,
    hooks::{
        AgentSettled, AgentStart, CompactReason, CompactReply, SessionBeforeCompact,
        SessionCompact, SessionShutdown, SessionStart,
    },
    named_events::{RUN_HOLD_EVENT, RunHold},
    ui::{PresentationChange, UiStatusSeverity},
};
use felan_models::CancellationToken;
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Runs {
    current: u64,
    deferred: Option<u64>,
    active: Option<u64>,
    attempted: Option<u64>,
    pending: Option<u64>,
}
impl Runs {
    pub(super) fn reset(&mut self) {
        *self = Self {
            current: self.current + 1,
            ..Default::default()
        };
    }
    pub(super) fn next(&mut self) {
        self.current += 1;
    }
    pub(super) fn hold_reason(&self) -> Option<&'static str> {
        self.owes()
            .then_some("A compaction is deferred until this run ends.")
    }
    fn owes(&self) -> bool {
        self.deferred == Some(self.current)
    }
    pub(super) fn before(&mut self, reason: CompactReason, defer: bool) -> bool {
        if reason != CompactReason::Threshold {
            if self.owes() {
                self.deferred = None;
            }
        } else if defer {
            if self.attempted != Some(self.current) {
                self.deferred = Some(self.current);
            }
            return true;
        }
        self.pending = Some(self.current);
        false
    }
    pub(super) fn persisted(&mut self) {
        let Some(run) = self.pending.take() else {
            return;
        };
        if self.deferred == Some(run) {
            self.deferred = None;
        }
        if self.current == run {
            self.attempted = Some(run);
        }
    }
    pub(super) fn take_deferred(&mut self, supported: bool) -> Option<u64> {
        if !self.owes() {
            return None;
        }
        if self.attempted == Some(self.current) {
            self.deferred = None;
            return None;
        }
        if self.active.is_some() {
            return None;
        }
        self.deferred = None;
        if !supported {
            return None;
        }
        self.active = Some(self.current);
        self.attempted = self.active;
        self.active
    }
    pub(super) fn finish(&mut self, run: u64) -> bool {
        if self.active != Some(run) {
            return false;
        }
        self.active = None;
        true
    }
}

pub(super) fn is_current_entry(entry: &Value, persisted: Option<&Value>) -> bool {
    persisted == Some(entry)
}

pub(super) fn failure(error: &str, signal: Option<&CancellationToken>) -> Option<String> {
    let lower = error.to_ascii_lowercase();
    (!lower.ends_with("operation was aborted")
        && !lower.ends_with("compaction cancelled")
        && !signal.is_some_and(CancellationToken::is_cancelled))
    .then(|| format!("Post-agent GPT compaction failed: {error}"))
}

fn start(runs: Arc<Mutex<Runs>>, ctx: &ExtensionContext) {
    let Some(mut run) = runs
        .lock()
        .unwrap()
        .take_deferred(eligible(ctx.model.as_ref()))
    else {
        return;
    };
    let ctx = ctx.clone();
    tokio::spawn(async move {
        loop {
            if runs.lock().unwrap().active != Some(run) {
                return;
            }
            let result = match ctx.session() {
                Ok(session) => session.compact(None).await.map(|_| ()),
                Err(err) => Err(err),
            };
            if !runs.lock().unwrap().finish(run) {
                return;
            }
            if let Err(error) = result
                && let Some(message) = failure(&error, ctx.signal.as_ref())
                && let Some(ui) = &ctx.ui
            {
                let _ = ui.present(PresentationChange::Notify(
                    UiStatusSeverity::Error,
                    &message,
                ));
            }
            if !ctx.session().and_then(|s| s.is_idle()).unwrap_or(false) {
                return;
            }
            let Some(next) = runs
                .lock()
                .unwrap()
                .take_deferred(eligible(ctx.model.as_ref()))
            else {
                return;
            };
            run = next;
        }
    });
}

pub(crate) fn register(init: &Init<'_>) -> Result<()> {
    let reg = &init.api.registration;
    let enabled =
        init.api.config.get("postAgentRunCompaction") != Some(&serde_json::Value::Bool(false));
    let runs = Arc::new(Mutex::new(Runs::default()));
    let state = runs.clone();
    reg.on::<SessionBeforeCompact>(move |event, ctx| {
        let state = state.clone();
        Box::pin(async move {
            let defer = enabled
                && event.reason == CompactReason::Threshold
                && !ctx.session()?.is_idle()?
                && eligible(ctx.model.as_ref());
            Ok(state
                .lock()
                .unwrap()
                .before(event.reason, defer)
                .then(|| CompactReply {
                    cancel: Some(true),
                    ..Default::default()
                }))
        })
    })?;
    let state = runs.clone();
    reg.on::<AgentSettled>(move |_, ctx| {
        start(state.clone(), ctx);
        Box::pin(async { Ok(None) })
    })?;
    let state = runs.clone();
    reg.on_event::<RunHold>(RUN_HOLD_EVENT, move |event| {
        if let Some(reason) = state.lock().unwrap().hold_reason() {
            event.refuse(reason);
        }
        Ok(())
    })?;
    let state = runs.clone();
    reg.on::<AgentStart>(move |_, _| {
        state.lock().unwrap().next();
        Box::pin(async { Ok(None) })
    })?;
    let state = runs.clone();
    reg.on::<SessionCompact>(move |event, ctx| {
        let entry = &event.compaction_entry;
        if state.lock().unwrap().pending.is_some()
            && let Some(id) = entry["id"].as_str()
            && ctx
                .read_transcript(|t| is_current_entry(entry, t.entry(id)))
                .unwrap_or(false)
        {
            state.lock().unwrap().persisted();
        }
        Box::pin(async { Ok(None) })
    })?;
    let state = runs.clone();
    reg.on::<SessionStart>(move |_, _| {
        state.lock().unwrap().reset();
        Box::pin(async { Ok(None) })
    })?;
    reg.on::<SessionShutdown>(move |_, _| {
        runs.lock().unwrap().reset();
        Box::pin(async { Ok(None) })
    })?;
    Ok(())
}
