use std::{
    future::{Future, pending},
    sync::Arc,
    time::Duration,
};

use felan_client::{Error, Result};
use felan_tui_core::{ComponentHandle, component_handle};
use felan_tui_input::matches_key;
use felan_tui_screen::{OverlayMargin, OverlayOptions, SizeValue};
use tokio::{
    sync::oneshot,
    time::{Instant, sleep_until},
};
use tokio_util::sync::CancellationToken;

use crate::{
    AskUserForm, AskUserOptions, AskUserOutcome, AskUserQuestion, CancellationReason, DisplayMode,
    FormEnvironment, ProgressCallback, generic::ReadText,
};

/// Dialog requests can cross to the terminal thread before mounting local components.
pub trait FormHost: Sync {
    /// Return `None` if the host cannot mount a custom dialog. Unmount and remove its input
    /// listener when the operation completes, the signal cancels, or the caller drops the future.
    fn custom(
        &self,
        dialog: CustomDialog,
        signal: &CancellationToken,
    ) -> impl Future<Output = Result<Option<CustomAnswer>>> + Send;
    fn select(
        &self,
        title: &str,
        labels: &[String],
        options: DialogOptions<'_>,
        signal: &CancellationToken,
    ) -> impl Future<Output = Result<Option<String>>> + Send;
    fn input(
        &self,
        title: &str,
        options: DialogOptions<'_>,
        signal: &CancellationToken,
    ) -> impl Future<Output = Result<Option<String>>> + Send;
    fn editor(
        &self,
        title: &str,
        initial: &str,
        signal: &CancellationToken,
    ) -> impl Future<Output = Result<Option<String>>> + Send;
    fn notify(&self, message: &str, level: NoticeLevel);
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DialogOptions<'a> {
    pub timeout: Option<Duration>,
    pub initial_value: Option<&'a str>,
    pub placeholder: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
}

pub struct CustomDialog(Dialog);

enum Dialog {
    Ask {
        questions: Arc<[AskUserQuestion]>,
        options: AskUserOptions,
        progress: Option<ProgressCallback>,
    },
    Read(String),
}

impl CustomDialog {
    pub(crate) fn ask(
        questions: Arc<[AskUserQuestion]>,
        options: AskUserOptions,
        progress: Option<ProgressCallback>,
    ) -> Self {
        Self(Dialog::Ask {
            questions,
            options,
            progress,
        })
    }

    pub(crate) fn read(message: String) -> Self {
        Self(Dialog::Read(message))
    }

    /// Call on the terminal thread just before attaching the component. The deadline starts here.
    pub fn mount(self, env: FormEnvironment) -> Result<MountedDialog> {
        let (send, receive) = oneshot::channel();
        let mounted = match self.0 {
            Dialog::Ask {
                questions,
                options,
                progress,
            } => {
                let deadline = options.timeout.map(|timeout| Instant::now() + timeout);
                let (overlay, toggle) = if options.display_mode == DisplayMode::Overlay {
                    let overlay = OverlayOptions {
                        width: Some(SizeValue::Percent(92.0)),
                        min_width: Some(40),
                        max_height: Some(SizeValue::Percent(85.0)),
                        margin: OverlayMargin::all(1),
                        ..Default::default()
                    };
                    let toggle = options
                        .overlay_toggle_key
                        .as_ref()
                        .map(|key| OverlayToggle {
                            key: key.clone(),
                            announced_hidden: false,
                        });
                    (Some(overlay), toggle)
                } else {
                    (None, None)
                };
                let component = AskUserForm::new(
                    questions,
                    options,
                    env,
                    move |answers| {
                        if let Some(report) = &progress {
                            report(answers);
                        }
                    },
                    move |value| {
                        let _ = send.send(CustomAnswer::Ask(value));
                    },
                )
                .map_err(invalid)?;
                MountedDialog {
                    component: component_handle(component),
                    overlay,
                    toggle,
                    result: DialogResult {
                        receive,
                        deadline,
                        ask: true,
                    },
                }
            }
            Dialog::Read(message) => {
                let component = ReadText::new(&message, env, move |value| {
                    let _ = send.send(CustomAnswer::Read(value));
                });
                MountedDialog {
                    component: component_handle(component),
                    overlay: None,
                    toggle: None,
                    result: DialogResult {
                        receive,
                        deadline: None,
                        ask: false,
                    },
                }
            }
        };
        Ok(mounted)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CustomAnswer {
    Ask(AskUserOutcome),
    Read(bool),
}

pub struct MountedDialog {
    pub component: ComponentHandle,
    pub overlay: Option<OverlayOptions>,
    pub toggle: Option<OverlayToggle>,
    pub result: DialogResult,
}

pub struct DialogResult {
    receive: oneshot::Receiver<CustomAnswer>,
    deadline: Option<Instant>,
    ask: bool,
}

impl DialogResult {
    /// Wait without borrowing the terminal or its component. The host owns cleanup.
    pub async fn wait(self, signal: &CancellationToken) -> Option<CustomAnswer> {
        let cancelled = |reason| {
            Some(if self.ask {
                CustomAnswer::Ask(AskUserOutcome::Cancelled { reason })
            } else {
                CustomAnswer::Read(false)
            })
        };
        let timer = async {
            if let Some(deadline) = self.deadline {
                sleep_until(deadline).await;
            } else {
                pending::<()>().await;
            }
        };
        tokio::select! {
            biased;
            () = signal.cancelled() => cancelled(CancellationReason::Abort),
            value = self.receive => value.ok(),
            () = timer => cancelled(CancellationReason::Timeout),
        }
    }
}

pub struct OverlayToggle {
    key: String,
    announced_hidden: bool,
}

pub struct OverlayChange {
    pub hidden: bool,
    pub notice: Option<String>,
}

impl OverlayToggle {
    pub fn input(&mut self, data: &str, currently_hidden: bool) -> Option<OverlayChange> {
        if !matches_key(data.as_bytes(), &self.key) {
            return None;
        }
        let hidden = !currently_hidden;
        let notice = if hidden && !self.announced_hidden {
            self.announced_hidden = true;
            Some(format!("ask_user hidden — press {} to reopen", self.key))
        } else {
            None
        };
        Some(OverlayChange { hidden, notice })
    }
}

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::new("invalid_request", message)
}
