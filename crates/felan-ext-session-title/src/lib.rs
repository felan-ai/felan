//! Automatic session titles.
mod contracts;
mod models;
mod selection;
mod text;

pub use contracts::*;
pub use text::format_session_terminal_title;

use async_trait::async_trait;
use felan_extension::{
    Extension, ExtensionContext, Init, Mode, Result,
    hooks::{BeforeAgentStart, SessionShutdown, Trigger},
    services::{MODELS_SERVICE, ModelCallOptions, Requirements, TextModelInfo},
    ui::{ContextUi, PresentationChange, UiStatusSeverity},
};
use felan_models::StopReason;
use felan_runtime::CancellationToken;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};
use uuid::Uuid;

const NAME: &str = "@felan-ai/ext-session-title";
const TIMEOUT_MS: u64 = 30_000;

pub struct SessionTitleExtension;

#[async_trait]
impl Extension for SessionTitleExtension {
    fn name(&self) -> &str {
        NAME
    }

    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![MODELS_SERVICE.key()],
            ..Default::default()
        }
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let Some(models) = init.api.services.get(&MODELS_SERVICE)? else {
            let fields = [
                ("component".into(), "session-title".into()),
                ("reason".into(), "models-unavailable".into()),
            ]
            .into_iter()
            .collect();
            init.api
                .runtime
                .logger()
                .debug(fields, Some("Session title generation disabled."));
            return Ok(());
        };
        let host = Arc::new(models::ModelsHost {
            models,
            runtime: init.api.runtime.clone(),
        });
        register(init, host, Default::default())
    }
}

struct HostedExtension {
    host: Arc<dyn SessionTitleHost>,
    options: SessionTitleExtensionOptions,
}

pub fn create_session_title_extension(
    host: Arc<dyn SessionTitleHost>,
    options: SessionTitleExtensionOptions,
) -> impl Extension {
    HostedExtension { host, options }
}

#[async_trait]
impl Extension for HostedExtension {
    fn name(&self) -> &str {
        NAME
    }

    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        register(init, self.host.clone(), self.options)
    }
}

#[derive(Default)]
struct State {
    attempts: u64,
    active: Option<ActiveAttempt>,
}

#[derive(Clone)]
struct ActiveAttempt {
    shutdown: CancellationToken,
    drained: watch::Receiver<()>,
}

struct AttemptGuard {
    state: Arc<Mutex<State>>,
    attempt_limit: u64,
    stop: bool,
    _drained: watch::Sender<()>,
}

impl Drop for AttemptGuard {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap();
        if self.stop {
            state.attempts = self.attempt_limit;
        }
        state.active = None;
    }
}

fn max_attempts(options: SessionTitleExtensionOptions) -> Result<u64> {
    let value = options.max_attempts.unwrap_or(3.);
    if (1. ..=9_007_199_254_740_991.).contains(&value) && value.fract() == 0. {
        Ok(value as u64)
    } else {
        Err("Session title maxAttempts must be a positive safe integer".into())
    }
}

fn register(
    init: &mut Init<'_>,
    host: Arc<dyn SessionTitleHost>,
    options: SessionTitleExtensionOptions,
) -> Result<()> {
    let state: Arc<Mutex<State>> = Arc::default();
    let before = state.clone();
    init.api
        .registration
        .on::<BeforeAgentStart>(move |event, ctx| {
            let result = match &event.trigger {
                Trigger::User { prompt, .. } => start(&before, &host, options, ctx, prompt),
                Trigger::Custom { .. } => Ok(()),
            };
            Box::pin(std::future::ready(result.map(|()| None)))
        })?;
    init.api.registration.on::<SessionShutdown>(move |_, _| {
        let active = state.lock().unwrap().active.clone();
        Box::pin(async move {
            if let Some(mut active) = active {
                active.shutdown.cancel();
                let _ = active.drained.changed().await;
            }
            Ok(None)
        })
    })?;
    Ok(())
}

fn start(
    state: &Arc<Mutex<State>>,
    host: &Arc<dyn SessionTitleHost>,
    options: SessionTitleExtensionOptions,
    ctx: &ExtensionContext,
    prompt: &str,
) -> Result<()> {
    use SessionTitleSkipReason::*;

    let attempt_limit = max_attempts(options)?;
    let mut state_lock = state.lock().unwrap();
    if state_lock.attempts >= attempt_limit || state_lock.active.is_some() {
        return Ok(());
    }
    let (precheck, forked) = ctx.read_transcript(|t| {
        let reason = if t.session_name().is_some() {
            Some(TitleAlreadySet)
        } else if t
            .entries()
            .any(|entry| entry["type"] == "message" && entry["message"]["role"] == "user")
        {
            Some(ResumedSession)
        } else {
            None
        };
        (
            reason,
            t.header()
                .is_some_and(|header| header.get("parentSession").is_some()),
        )
    })?;
    if let Some(reason) = precheck {
        state_lock.attempts = attempt_limit;
        drop(state_lock);
        let (host, session_id) = (host.clone(), ctx.session_id.clone());
        tokio::spawn(async move {
            let _ = host
                .report_skip(SessionTitleSkip {
                    session_id: &session_id,
                    reason,
                    detail: None,
                })
                .await;
        });
        return Ok(());
    }

    let shutdown = CancellationToken::new();
    let signal = shutdown.child_token();
    let deadline = Instant::now() + Duration::from_millis(TIMEOUT_MS);
    let (drained, receiver) = watch::channel(());
    state_lock.attempts += 1;
    state_lock.active = Some(ActiveAttempt {
        shutdown: shutdown.clone(),
        drained: receiver,
    });
    drop(state_lock);

    let mut guard = AttemptGuard {
        state: state.clone(),
        attempt_limit,
        stop: false,
        _drained: drained,
    };
    let generation = Generation {
        ctx: ExtensionContext {
            session_access: ctx.session_access.clone(),
            ui: ctx.ui.clone(),
            session_id: ctx.session_id.clone(),
            ..Default::default()
        },
        host: host.clone(),
        signal,
        shutdown,
    };
    let current = ctx.model.as_ref().map(models::model_info);
    let (prompt, mode) = (prompt.to_owned(), ctx.mode);
    tokio::spawn(async move {
        let work = generation.generate(&prompt, mode, current.as_ref(), forked);
        tokio::pin!(work);
        let stop = tokio::select! {
            biased;
            _ = sleep_until(deadline) => {
                generation.signal.cancel();
                work.await
            }
            stop = &mut work => stop,
        };
        guard.stop = matches!(stop, Outcome::Stop);
        drop(guard);
    });
    Ok(())
}

enum Outcome {
    Retry,
    Stop,
}

struct Generation {
    ctx: ExtensionContext,
    host: Arc<dyn SessionTitleHost>,
    signal: CancellationToken,
    shutdown: CancellationToken,
}

impl Generation {
    async fn generate(
        &self,
        prompt: &str,
        mode: Mode,
        current: Option<&TextModelInfo>,
        forked: bool,
    ) -> Outcome {
        use Outcome::{Retry, Stop};
        use SessionTitleFailureStage as Stage;
        use SessionTitleSkipReason::*;
        let session_id = &self.ctx.session_id;
        if forked {
            return self.skip(ForkedSession, None, Stop).await;
        }
        let Some(current) = current else {
            return self.skip(ModelUnavailable, None, Retry).await;
        };
        let preparation = match self
            .host
            .prepare(SessionTitlePreparationRequest {
                session_id,
                prompt,
                mode,
                current_model: Some(current),
                parent_session: None,
                signal: &self.signal,
            })
            .await
        {
            Ok(Some(preparation)) => preparation,
            Ok(None) => return self.skip(HostDeclined, None, Stop).await,
            Err(error) => return self.failure(Stage::Prepare, &error).await,
        };
        if let Some(stop) = self.interrupted(Stage::Prepare).await {
            return stop;
        }
        let Some(context) = text::context(&preparation.prompt) else {
            return self.skip(EmptyPrompt, None, Stop).await;
        };
        let Some(model) = selection::select(&preparation, current) else {
            return self
                .skip(NoTextModels, Some(&preparation.provider), Retry)
                .await;
        };
        let request_id = Uuid::now_v7().to_string();
        let response = match self
            .host
            .complete(SessionTitleCompletionRequest {
                session_id,
                request_id: &request_id,
                model,
                context,
                options: ModelCallOptions {
                    signal: Some(self.signal.clone()),
                    max_tokens: Some(f64::from(text::MAX_TOKENS)),
                    reasoning: Some("minimal".into()),
                    timeout_ms: Some(TIMEOUT_MS),
                    max_retries: Some(0),
                    cache_retention: Some("none".into()),
                    session_id: Some(request_id.clone()),
                },
            })
            .await
        {
            Ok(response) => response,
            Err(error) => return self.failure(Stage::Complete, &error).await,
        };
        if let Some(stop) = self.interrupted(Stage::Complete).await {
            return stop;
        }
        let reason = stop_reason(response.stop_reason);
        if !matches!(response.stop_reason, StopReason::Stop | StopReason::Length) {
            return self.skip(UnexpectedStopReason, Some(reason), Retry).await;
        }
        let raw = text::response_text(&response);
        let Some(title) = text::generated_title(&raw) else {
            let mut detail = format!("model={}/{} stop={reason} raw=", model.provider, model.id);
            felan_json::write_string(&mut detail, text::excerpt(&raw));
            return self.skip(EmptyTitle, Some(&detail), Retry).await;
        };
        match self
            .host
            .set_title_if_missing(SessionTitlePersistenceRequest {
                session_id,
                request_id: &request_id,
                title: &title,
                response: &response,
            })
            .await
        {
            Ok(true) => {}
            Ok(false) => return self.skip(PersistDeclined, None, Stop).await,
            Err(error) => return self.failure(Stage::Persist, &error).await,
        }
        if let Some(stop) = self.interrupted(Stage::Persist).await {
            return stop;
        }
        let result = match self.ctx.session() {
            Ok(session) => session.set_session_name(&title).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => Stop,
            Err(error) => self.failure(Stage::Persist, &error).await,
        }
    }

    async fn interrupted(&self, stage: SessionTitleFailureStage) -> Option<Outcome> {
        if self.signal.is_cancelled() {
            return Some(
                self.skip(SessionTitleSkipReason::Aborted, None, Outcome::Stop)
                    .await,
            );
        }
        match self.ctx.read_transcript(|t| t.session_name().is_some()) {
            Ok(true) => Some(
                self.skip(SessionTitleSkipReason::TitleAlreadySet, None, Outcome::Stop)
                    .await,
            ),
            Ok(false) => None,
            Err(error) => Some(self.failure(stage, &error).await),
        }
    }

    async fn skip(
        &self,
        reason: SessionTitleSkipReason,
        detail: Option<&str>,
        outcome: Outcome,
    ) -> Outcome {
        if !self.shutdown.is_cancelled() {
            let _ = self
                .host
                .report_skip(SessionTitleSkip {
                    session_id: &self.ctx.session_id,
                    reason,
                    detail,
                })
                .await;
        }
        outcome
    }

    async fn failure(&self, stage: SessionTitleFailureStage, error: &str) -> Outcome {
        if !self.shutdown.is_cancelled() {
            let reported = self
                .host
                .report_error(SessionTitleFailure {
                    session_id: &self.ctx.session_id,
                    stage,
                    error,
                })
                .await;
            if reported.is_none() {
                notify(self.ctx.ui.as_deref(), stage, error);
            }
        }
        Outcome::Retry
    }
}

fn notify(ui: Option<&dyn ContextUi>, stage: SessionTitleFailureStage, error: &str) {
    if let Some(ui) = ui {
        let message = format!(
            "Session title generation failed at {}: {error}",
            stage.as_str()
        );
        let _ = ui.present(PresentationChange::Notify(
            UiStatusSeverity::Warning,
            &message,
        ));
    }
}

fn stop_reason(reason: StopReason) -> &'static str {
    match reason {
        StopReason::Pending => "pending",
        StopReason::Stop => "stop",
        StopReason::Length => "length",
        StopReason::ToolUse => "toolUse",
        StopReason::Error => "error",
        StopReason::Aborted => "aborted",
        StopReason::Deferred => "deferred",
    }
}
