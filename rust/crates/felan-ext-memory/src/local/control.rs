use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use felan_extension::services::SessionsHistory;
use felan_extension::{
    Command, Init, Result,
    hooks::{ModelSelect, SessionShutdown, SessionStart},
    ui::{ExtensionUi, UiStatus, UiStatusSeverity},
};
use felan_models::ModelReference;
use felan_protocol::{UiStatusValue, UiStatusValueText, literal};
use felan_runtime::{AgentRuntime, CancellationToken};
use futures::{StreamExt, stream::FuturesUnordered};
use time::OffsetDateTime;
use tokio::sync::Mutex as AsyncMutex;

use super::{
    coordinator::{LocalMemoryAttachment, lock, parse_date},
    history::safe_memory_text,
    ui::{MemoryHistoryView, open_directory},
};
use crate::{
    contracts::{LocalMemoryStatus, MemoryProcessingState},
    schema::js_trim,
};

struct Session {
    id: String,
    cwd: PathBuf,
    lifetime: CancellationToken,
    history: Arc<MemoryHistoryView>,
    startup_warning: bool,
}

#[derive(Default)]
struct ControlState {
    active: Option<Session>,
    lifecycle: u64,
    refresh: u64,
    closed: bool,
}

struct Control {
    coordinator: LocalMemoryAttachment,
    ui: Arc<dyn ExtensionUi>,
    runtime: Arc<dyn AgentRuntime>,
    sessions: Arc<dyn SessionsHistory>,
    agent_dir: PathBuf,
    state: Mutex<ControlState>,
    publishing: AsyncMutex<()>,
}

pub(crate) fn register_control(
    init: &mut Init<'_>,
    coordinator: LocalMemoryAttachment,
    sessions: Arc<dyn SessionsHistory>,
) -> Result<()> {
    let control = Arc::new(Control {
        coordinator,
        sessions,
        ui: init.api.ui.clone(),
        runtime: init.api.runtime.clone(),
        agent_dir: PathBuf::from(&init.api.agent_dir),
        state: Mutex::default(),
        publishing: AsyncMutex::new(()),
    });
    let command = control.clone();
    init.api.registration.register_command(
        "memory",
        Command {
            description: Some(
                "Inspect local memory, run processing, or open the memory directory".into(),
            ),
            handler: Arc::new(move |args, ctx| {
                let control = command.clone();
                Box::pin(async move { control.command(args, ctx).await })
            }),
        },
    )?;
    let start = control.clone();
    init.api.registration.on::<SessionStart>(move |_, ctx| {
        let control = start.clone();
        Box::pin(async move {
            control.start(&ctx.session_id, Path::new(&ctx.cwd)).await;
            Ok(None)
        })
    })?;
    let shutdown = control.clone();
    init.api.registration.on::<SessionShutdown>(move |_, ctx| {
        let control = shutdown.clone();
        Box::pin(async move {
            control.shutdown(&ctx.session_id, Path::new(&ctx.cwd)).await;
            Ok(None)
        })
    })?;
    init.api.registration.on::<ModelSelect>(move |event, _| {
        control.coordinator.set_selected_model(Some(ModelReference {
            provider: event.model.provider.clone(),
            id: event.model.id.clone(),
        }));
        Box::pin(async { Ok(None) })
    })?;
    Ok(())
}

impl Control {
    fn current(&self, lifecycle: u64) -> bool {
        let state = lock(&self.state);
        !state.closed && state.lifecycle == lifecycle
    }

    async fn start(self: &Arc<Self>, id: &str, cwd: &Path) {
        let (old, lifecycle, lifetime) = {
            let mut state = lock(&self.state);
            let replacement = state
                .active
                .as_ref()
                .is_none_or(|active| active.id != id || active.cwd != cwd);
            let old = if replacement {
                state.lifecycle = state.lifecycle.wrapping_add(1);
                state.closed = false;
                state.active.replace(Session {
                    id: id.into(),
                    cwd: cwd.into(),
                    lifetime: CancellationToken::new(),
                    startup_warning: true,
                    history: Arc::new(MemoryHistoryView::new(
                        self.runtime.clone(),
                        self.sessions.clone(),
                        self.ui.clone(),
                        self.agent_dir.clone(),
                    )),
                })
            } else {
                None
            };
            let lifetime = state
                .active
                .as_ref()
                .filter(|_| replacement)
                .map(|session| session.lifetime.clone());
            (old, state.lifecycle, lifetime)
        };
        let mut changes = self.coordinator.subscribe();
        if let Some(old) = &old {
            old.lifetime.cancel();
            old.history.shutdown().await;
        }
        if let Some(refresh) = self.begin_refresh(lifecycle) {
            self.refresh(lifecycle, refresh, cwd).await;
        }
        if let Some(lifetime) = lifetime {
            let control = Arc::downgrade(self);
            let cwd = cwd.to_owned();
            tokio::spawn(async move {
                let mut pending = FuturesUnordered::new();
                loop {
                    tokio::select! {
                        biased;
                        _ = lifetime.cancelled() => break,
                        result = changes.changed() => {
                            let Some(control) = control.upgrade().filter(|_| result.is_ok()) else {
                                break;
                            };
                            if let Some(refresh) = control.begin_refresh(lifecycle) {
                                let cwd = &cwd;
                                pending.push(async move { control.refresh(lifecycle, refresh, cwd).await });
                            }
                        },
                        _ = pending.next(), if !pending.is_empty() => {},
                    }
                }
                // A status read may still own a store lock that needs async cleanup.
                while pending.next().await.is_some() {}
            });
        }
    }

    async fn shutdown(&self, id: &str, cwd: &Path) {
        let _publishing = self.publishing.lock().await;
        let old = {
            let mut state = lock(&self.state);
            if state
                .active
                .as_ref()
                .is_none_or(|active| active.id != id || active.cwd != cwd)
            {
                return;
            }
            state.lifecycle = state.lifecycle.wrapping_add(1);
            state.closed = true;
            state.active.take()
        };
        let _ = self.ui.remove_status("memory").await;
        drop(_publishing);
        if let Some(old) = old {
            old.lifetime.cancel();
            old.history.shutdown().await;
        }
    }

    fn begin_refresh(&self, lifecycle: u64) -> Option<u64> {
        let mut state = lock(&self.state);
        if state.closed || state.lifecycle != lifecycle {
            return None;
        }
        state.refresh = state.refresh.wrapping_add(1);
        Some(state.refresh)
    }

    async fn refresh(&self, lifecycle: u64, refresh: u64, cwd: &Path) {
        let status = self.coordinator.status(cwd).await;
        let _publishing = self.publishing.lock().await;
        let warning = {
            let mut state = lock(&self.state);
            if state.closed || state.lifecycle != lifecycle || state.refresh != refresh {
                return;
            }
            let Some(active) = &mut state.active else {
                return;
            };
            let warning = active.startup_warning && status.auto_disabled.is_some();
            if warning || status.status.memory_fingerprint.is_some() {
                active.startup_warning = false;
            }
            warning
        };
        update_status(self.ui.as_ref(), &status, OffsetDateTime::now_utc()).await;
        if warning {
            let warning = disabled_warning(&status);
            self.notify(UiStatusSeverity::Warning, &warning).await;
        }
    }

    async fn command(
        self: &Arc<Self>,
        args: &str,
        ctx: &felan_extension::ExtensionContext,
    ) -> Result<()> {
        let (lifecycle, refresh, active) = {
            let mut state = lock(&self.state);
            if state.closed {
                return Ok(());
            }
            state.refresh = state.refresh.wrapping_add(1);
            let active = state
                .active
                .as_ref()
                .map(|active| (active.history.clone(), active.lifetime.clone()));
            (state.lifecycle, state.refresh, active)
        };
        let mut parts = js_trim(args).split_whitespace();
        let action = parts.next().unwrap_or_default().to_lowercase();
        if parts.next().is_some() {
            self.usage().await;
            return Ok(());
        }
        let cwd = PathBuf::from(&ctx.cwd);
        match action.as_str() {
            "" => {
                let result = async {
                    let status = self.coordinator.status(&cwd).await;
                    if !self.current(lifecycle) {
                        return Ok(());
                    }
                    let session_dir = ctx.read_transcript(|t| t.session_dir().to_owned())?;
                    let (history, _) =
                        active.ok_or("Memory overview is unavailable before session start")?;
                    history
                        .show_history(cwd, session_dir, &format_status(&status))
                        .await
                }
                .await;
                if result.is_err() && self.current(lifecycle) {
                    self.notify(
                        UiStatusSeverity::Warning,
                        "Memory overview could not be opened.",
                    )
                    .await;
                }
            }
            "run" => {
                self.notify(UiStatusSeverity::Info, "Memory processing requested.")
                    .await;
                let control = self.clone();
                tokio::spawn(async move {
                    let status = control.coordinator.status(&cwd).await;
                    let retry = status.auto_disabled.is_some()
                        || is_backoff(&status, OffsetDateTime::now_utc());
                    if !control.current(lifecycle) {
                        return;
                    }
                    let result = if retry {
                        control.coordinator.retry_project(&cwd).await
                    } else {
                        control.coordinator.run_now(&cwd).await
                    };
                    let _publishing = control.publishing.lock().await;
                    if !control.current(lifecycle) {
                        return;
                    }
                    match result {
                        Ok(status) => {
                            let newest = lock(&control.state).refresh == refresh;
                            if newest {
                                update_status(
                                    control.ui.as_ref(),
                                    &status,
                                    OffsetDateTime::now_utc(),
                                )
                                .await;
                            }
                            control
                                .notify(UiStatusSeverity::Info, &format_status(&status))
                                .await;
                        }
                        Err(_) => {
                            control
                                .notify(
                                    UiStatusSeverity::Warning,
                                    "Memory processing request failed; inspect /memory.",
                                )
                                .await
                        }
                    }
                });
            }
            "open" => {
                let directory = self
                    .coordinator
                    .canonical_directory(&cwd)
                    .await
                    .map_err(|error| error.to_string())?;
                if !self.current(lifecycle) {
                    return Ok(());
                }
                let signal = active
                    .map(|(_, lifetime)| lifetime)
                    .or_else(|| ctx.signal.clone());
                match open_directory(self.ui.as_ref(), &directory, signal).await {
                    Ok(()) if self.current(lifecycle) => {
                        self.notify(UiStatusSeverity::Info, "Opened canonical local memory.")
                            .await
                    }
                    Err(message) if self.current(lifecycle) => {
                        self.notify(UiStatusSeverity::Warning, &message).await
                    }
                    _ => (),
                }
            }
            _ => self.usage().await,
        }
        Ok(())
    }

    async fn usage(&self) {
        self.notify(
            UiStatusSeverity::Warning,
            "Usage: /memory | /memory run | /memory open",
        )
        .await;
    }

    async fn notify(&self, level: UiStatusSeverity, text: &str) {
        let _ = self.ui.notify(level, text).await;
    }
}

fn is_backoff(status: &LocalMemoryStatus, now: OffsetDateTime) -> bool {
    status
        .next_retry_at
        .as_ref()
        .and_then(|at| parse_date(&serde_json::Value::String(at.clone())))
        .is_some_and(|at| at > now)
}

async fn update_status(ui: &dyn ExtensionUi, status: &LocalMemoryStatus, now: OffsetDateTime) {
    let pending = status.status.pending_checkpoints;
    let activity = if status.status.state == MemoryProcessingState::Processing {
        Some("processing")
    } else if is_backoff(status, now) {
        Some("backoff")
    } else {
        None
    };
    let text = if !status.status.enabled {
        Some("Memory: disabled".to_owned())
    } else {
        match (activity, pending) {
            (Some(activity), 0) => Some(format!("Memory: {activity}")),
            (Some(activity), pending) => Some(format!("Memory: {activity} · {pending} pending")),
            (None, 0) => None,
            (None, pending) => Some(format!("Memory: {pending} pending")),
        }
    };
    if let Some(text) = text {
        let _ = ui
            .status(UiStatus {
                id: "memory".into(),
                kind: literal::Status,
                key: "memory".into(),
                value: UiStatusValue::Text(Box::new(UiStatusValueText {
                    kind: literal::Text,
                    text: text.clone(),
                })),
                severity: None,
                fallback: text,
                hint: None,
            })
            .await;
    } else {
        let _ = ui.remove_status("memory").await;
    }
}

fn valid_run_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn disabled_warning(status: &LocalMemoryStatus) -> String {
    let disabled = status.auto_disabled.as_ref();
    let reason = disabled
        .and_then(|disabled| disabled["reason"].as_str())
        .map(safe_memory_text)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "repeated failures".into());
    let run = disabled
        .and_then(|disabled| disabled["runId"].as_str())
        .filter(|id| valid_run_id(id))
        .map(|id| format!(" Run: {id}."))
        .unwrap_or_default();
    format!(
        "Memory processing automatically disabled for this project: {reason}.{run} Open /memory to inspect the run; use /memory run to recover."
    )
}

pub(super) fn format_status(status: &LocalMemoryStatus) -> String {
    let state = match status.status.state {
        MemoryProcessingState::Disabled => "disabled",
        MemoryProcessingState::Idle => "idle",
        MemoryProcessingState::Scheduled => "scheduled",
        MemoryProcessingState::Processing => "processing",
        MemoryProcessingState::Blocked => "blocked",
        MemoryProcessingState::Error => "error",
    };
    let enabled = if status.status.enabled {
        "enabled"
    } else {
        "disabled"
    };
    let mut details = vec![
        format!("Local memory: {enabled}"),
        state.into(),
        format!("{} pending", status.status.pending_checkpoints),
    ];
    if let Some(failures) = status.consecutive_failures.filter(|count| *count > 0) {
        details.push(format!("{failures} consecutive failures"));
    }
    if let Some(retry) = &status.next_retry_at {
        details.push(format!("retry at {}", safe_memory_text(retry)));
    }
    if let Some(run) = status.last_run_id.as_ref().filter(|id| valid_run_id(id)) {
        details.push(format!("run {run}"));
    }
    if status.auto_disabled.is_some() {
        details.push(disabled_warning(status));
    }
    if let Some(message) = status
        .status
        .message
        .as_ref()
        .filter(|message| !message.is_empty())
    {
        details.push(safe_memory_text(message));
    }
    details.join(" · ")
}

#[cfg(all(test, unix))]
mod tests;
