use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io,
    rc::Rc,
    time::Duration,
};

use felan_client::{
    ConnectionStatus, Error,
    reducer::SessionStatus,
    ui::{present_ui_element, ui_text},
};
use felan_protocol::{InteractionKind, Operation};
use felan_tui_core::component_handle;
use felan_tui_dialogs::dialogs::{
    CustomOptions, DialogCallback, DialogId, DialogOptions, ThemeSource, TuiDialogHost, TuiDialogs,
};
use felan_tui_forms::{
    AskUserConfig, CustomAnswer, CustomDialog, DialogOptions as FormOptions, FormEnvironment,
    FormHost, NoticeLevel, create_generic_tui_driver, present_ask_user_form,
};
use felan_tui_input::SharedKeybindings;
use felan_tui_panels::plan_review::{PlanResult, PlanReview};
use felan_tui_screen::{InputAction, SharedTui, Tui};
use felan_tui_view::{
    renderers::prewalk::{PrewalkForm, prepare_prewalk, prewalk_answer, validate_feedback},
    subagents::types::NoteLevel,
};
use felan_tui_widgets::SelectItem;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::controller::{Result, TuiSessionController, now_ms, rows, string};

pub const TERMINAL_INTERACTION_KINDS: &[InteractionKind] = &[
    InteractionKind::Select,
    InteractionKind::Confirm,
    InteractionKind::Input,
    InteractionKind::Editor,
    InteractionKind::Form,
    InteractionKind::ToolApproval,
    InteractionKind::Dependency,
];

#[derive(Clone)]
pub struct LocalDialogs {
    pub tui: SharedTui,
    pub dialogs: Rc<RefCell<TuiDialogs>>,
    pub theme: ThemeSource,
    pub keys: SharedKeybindings,
    pub version: Rc<str>,
    pub wake: Rc<Notify>,
}

impl LocalDialogs {
    pub async fn run<T: 'static>(
        &self,
        signal: &CancellationToken,
        open: impl FnOnce(&mut TuiDialogs, &mut Tui, DialogCallback<T>) -> io::Result<DialogId>,
    ) -> Result<Option<T>> {
        if signal.is_cancelled() {
            return Ok(None);
        }
        let (send, receive) = oneshot::channel();
        let id = (open)(
            &mut self.dialogs.borrow_mut(),
            &mut self.tui.borrow_mut(),
            Box::new(move |result| {
                let _ = send.send(result);
            }),
        )?;
        self.wake.notify_one();
        tokio::select! {
            biased;
            () = signal.cancelled() => {
                self.dialogs.borrow_mut().cancel(&mut self.tui.borrow_mut(), id);
                self.wake.notify_one();
                Ok(None)
            },
            value = receive => value.unwrap_or(Ok(None)).map_err(Error::from),
        }
    }

    pub async fn select(
        &self,
        title: &str,
        choices: &[SelectItem],
        options: DialogOptions,
        signal: &CancellationToken,
    ) -> Result<Option<String>> {
        self.run(signal, |dialogs, tui, done| {
            dialogs.select(tui, title, choices, options, done)
        })
        .await
    }

    pub async fn input(
        &self,
        title: &str,
        initial: &str,
        options: DialogOptions,
        signal: &CancellationToken,
    ) -> Result<Option<String>> {
        self.run(signal, |dialogs, tui, done| {
            dialogs.input(tui, title, initial, options, done)
        })
        .await
    }

    pub async fn confirm(
        &self,
        title: &str,
        message: &str,
        options: DialogOptions,
        signal: &CancellationToken,
    ) -> Result<bool> {
        Ok(self
            .run(signal, |dialogs, tui, done| {
                dialogs.confirm(
                    tui,
                    title,
                    message,
                    options,
                    Box::new(move |result| done(result.map(Some))),
                )
            })
            .await?
            .unwrap_or(false))
    }

    async fn custom(
        &self,
        dialog: CustomDialog,
        controller: Rc<TuiSessionController>,
        signal: &CancellationToken,
    ) -> Result<Option<CustomAnswer>> {
        if signal.is_cancelled() {
            return Ok(None);
        }
        let mut mounted = dialog.mount(FormEnvironment {
            tui: self.tui.borrow().host(),
            theme: (self.theme)(),
            keys: self.keys.clone(),
            version: self.version.clone(),
            terminal_images: self.tui.borrow().terminal_images(),
        })?;
        let toggle = mounted.toggle.take();
        let listener = Rc::new(Cell::new(None));
        let on_handle = toggle.map(|mut toggle| {
            let listener = listener.clone();
            let terminal = Rc::downgrade(&self.tui);
            let signal = signal.clone();
            Box::new(
                move |tui: &mut Tui, handle: &felan_tui_screen::OverlayHandle| {
                    let hidden = Rc::new(Cell::new(false));
                    let handle = handle.clone();
                    listener.set(Some(tui.add_input_listener(move |data| {
                        let Some(change) = toggle.input(data, hidden.get()) else {
                            return InputAction::Keep;
                        };
                        hidden.set(change.hidden);
                        if let Some(notice) = change.notice {
                            controller.announce(notice, NoteLevel::Info);
                        }
                        let (terminal, handle, signal) =
                            (terminal.clone(), handle.clone(), signal.clone());
                        tokio::task::spawn_local(async move {
                            if !signal.is_cancelled()
                                && let Some(tui) = terminal.upgrade()
                            {
                                let mut tui = tui.borrow_mut();
                                handle.set_hidden(&mut tui, change.hidden);
                                if !change.hidden {
                                    handle.focus(&mut tui);
                                }
                            }
                        });
                        InputAction::Consume
                    })));
                },
            ) as felan_tui_dialogs::dialogs::OnOverlay
        });
        let overlay = mounted.overlay;
        let id = self.dialogs.borrow_mut().custom(
            &mut self.tui.borrow_mut(),
            false,
            None,
            CustomOptions {
                overlay: overlay.is_some(),
                overlay_options: overlay.map(|options| Box::new(move || options) as Box<_>),
                on_handle,
                on_dispose: None,
            },
            Box::new(|_: io::Result<Option<()>>| {}),
            |_| mounted.component,
        )?;
        self.wake.notify_one();
        let _mount = Mounted {
            dialogs: self,
            id,
            listener: listener.get(),
        };
        Ok(mounted.result.wait(signal).await)
    }
}

struct Mounted<'a> {
    dialogs: &'a LocalDialogs,
    id: DialogId,
    listener: Option<felan_tui_screen::ListenerId>,
}

impl Drop for Mounted<'_> {
    fn drop(&mut self) {
        let mut tui = self.dialogs.tui.borrow_mut();
        if let Some(listener) = self.listener {
            tui.remove_input_listener(listener);
        }
        self.dialogs.dialogs.borrow_mut().cancel(&mut tui, self.id);
        self.dialogs.wake.notify_one();
    }
}

type Reply<T> = oneshot::Sender<Result<Option<T>>>;

pub enum FormRequest {
    Custom(CustomDialog, CancellationToken, Reply<CustomAnswer>),
    Select(
        String,
        Vec<SelectItem>,
        FormDialogOptions,
        CancellationToken,
        Reply<String>,
    ),
    Input(
        String,
        String,
        FormDialogOptions,
        CancellationToken,
        Reply<String>,
    ),
    Editor(String, String, CancellationToken, Reply<String>),
    Notice(String, NoticeLevel),
}

#[derive(Clone)]
pub struct TerminalFormHost(pub mpsc::UnboundedSender<FormRequest>);

impl TerminalFormHost {
    async fn request<T>(&self, build: impl FnOnce(Reply<T>) -> FormRequest) -> Result<Option<T>> {
        let (send, receive) = oneshot::channel();
        self.0
            .send(build(send))
            .map_err(|_| Error::new("closed", "Terminal dialog host is closed."))?;
        receive.await.unwrap_or(Ok(None))
    }
}

pub struct FormDialogOptions {
    timeout: Option<Duration>,
    placeholder: Option<String>,
    initial_value: Option<String>,
}

impl From<FormDialogOptions> for DialogOptions {
    fn from(options: FormDialogOptions) -> Self {
        Self {
            timeout: options.timeout,
            placeholder: options.placeholder,
            initial_value: options.initial_value,
            ..Default::default()
        }
    }
}

fn options(options: FormOptions<'_>) -> FormDialogOptions {
    FormDialogOptions {
        timeout: options.timeout,
        placeholder: options.placeholder.map(str::to_owned),
        initial_value: options.initial_value.map(str::to_owned),
    }
}

impl FormHost for TerminalFormHost {
    async fn custom(
        &self,
        dialog: CustomDialog,
        signal: &CancellationToken,
    ) -> Result<Option<CustomAnswer>> {
        self.request(|reply| FormRequest::Custom(dialog, signal.clone(), reply))
            .await
    }
    async fn select(
        &self,
        title: &str,
        labels: &[String],
        opts: FormOptions<'_>,
        signal: &CancellationToken,
    ) -> Result<Option<String>> {
        let labels = labels
            .iter()
            .map(|label| choice(label, label, None))
            .collect();
        self.request(|reply| {
            FormRequest::Select(title.into(), labels, options(opts), signal.clone(), reply)
        })
        .await
    }
    async fn input(
        &self,
        title: &str,
        opts: FormOptions<'_>,
        signal: &CancellationToken,
    ) -> Result<Option<String>> {
        self.request(|reply| {
            FormRequest::Input(
                title.into(),
                opts.initial_value.unwrap_or_default().into(),
                options(opts),
                signal.clone(),
                reply,
            )
        })
        .await
    }
    async fn editor(
        &self,
        title: &str,
        initial: &str,
        signal: &CancellationToken,
    ) -> Result<Option<String>> {
        self.request(|reply| {
            FormRequest::Editor(title.into(), initial.into(), signal.clone(), reply)
        })
        .await
    }
    fn notify(&self, message: &str, level: NoticeLevel) {
        let _ = self.0.send(FormRequest::Notice(message.into(), level));
    }
}

pub fn handle_form_request(
    local: LocalDialogs,
    controller: Rc<TuiSessionController>,
    request: FormRequest,
) {
    tokio::task::spawn_local(async move {
        match request {
            FormRequest::Custom(component, signal, reply) => {
                let _ = reply.send(local.custom(component, controller, &signal).await);
            }
            FormRequest::Select(title, labels, options, signal, reply) => {
                let _ = reply.send(local.select(&title, &labels, options.into(), &signal).await);
            }
            FormRequest::Input(title, initial, options, signal, reply) => {
                let _ = reply.send(local.input(&title, &initial, options.into(), &signal).await);
            }
            FormRequest::Editor(title, initial, signal, reply) => {
                let _ = reply.send(
                    local
                        .run(&signal, |dialogs, tui, done| {
                            dialogs.editor(tui, &title, &initial, DialogOptions::default(), done)
                        })
                        .await,
                );
            }
            FormRequest::Notice(message, level) => controller.announce(
                message,
                if level == NoticeLevel::Info {
                    NoteLevel::Info
                } else {
                    NoteLevel::Warning
                },
            ),
        }
    });
}

pub(crate) fn choice(value: &str, label: &str, description: Option<&str>) -> SelectItem {
    SelectItem {
        value: value.into(),
        label: label.into(),
        description: description.map(str::to_owned),
    }
}

pub fn pending(controller: &TuiSessionController) -> Vec<Value> {
    if controller.client.status() != ConnectionStatus::Ready {
        return Vec::new();
    }
    controller
        .client
        .get_interactions(true)
        .into_iter()
        .filter(|item| {
            matches!(item["state"].as_str(), Some("waiting" | "deferred"))
                && (item["scope"]["kind"] == "host"
                    || controller
                        .client
                        .with_attachment(string(&item["scope"]["session"]), |a| {
                            a.is_some_and(|a| a.state.status == SessionStatus::Live)
                        }))
        })
        .collect()
}

#[derive(Default)]
pub struct TerminalInteractions {
    handled: VecDeque<String>,
    active: Option<(Value, CancellationToken)>,
}

impl TerminalInteractions {
    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn reconcile(
        &mut self,
        pending: &[Value],
        blocked: bool,
    ) -> Option<(Value, CancellationToken)> {
        if let Some((item, signal)) = &self.active {
            if !pending
                .iter()
                .any(|current| item["id"] == current["id"] && item["request"] == current["request"])
            {
                signal.cancel();
            }
            return None;
        }
        if blocked {
            return None;
        }
        let item = pending
            .iter()
            .find(|item| !self.handled.iter().any(|id| item["id"] == *id))?;
        let signal = CancellationToken::new();
        self.active = Some((item.clone(), signal.clone()));
        Some((item.clone(), signal))
    }

    pub fn finish(&mut self, handled: bool) {
        if let Some((item, _)) = self.active.take().filter(|_| handled) {
            self.handled.push_back(string(&item["id"]).into());
            if self.handled.len() > 256 {
                self.handled.pop_front();
            }
        }
    }
}

impl Drop for TerminalInteractions {
    fn drop(&mut self) {
        if let Some((_, signal)) = &self.active {
            signal.cancel();
        }
    }
}

pub async fn present_interaction(
    controller: &TuiSessionController,
    local: &LocalDialogs,
    host: &TerminalFormHost,
    item: &Value,
    signal: &CancellationToken,
    config: AskUserConfig,
) -> Result<()> {
    let expires = item["expiresAt"].as_f64();
    let timeout = expires.map(|t| t - now_ms());
    if timeout.is_some_and(|ms| ms <= 0.0) {
        return Ok(());
    }
    let timeout = timeout
        .filter(|ms| *ms <= i32::MAX as f64)
        .map(|ms| Duration::from_secs_f64(ms / 1000.0));
    let deadline = signal.child_token();
    let expiry = timeout.map(|timeout| {
        let deadline = deadline.clone();
        tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            deadline.cancel();
        })
    });
    let answer = present_request(local, host, &item["request"], &deadline, config).await;
    if let Some(expiry) = expiry {
        expiry.abort();
    }
    if deadline.is_cancelled() || expires.is_some_and(|t| t <= now_ms()) {
        return Ok(());
    }
    if !pending(controller)
        .iter()
        .any(|current| current["id"] == item["id"] && current["request"] == item["request"])
    {
        return Ok(());
    }
    let answer = answer?.unwrap_or_else(|| json!({"cancelled":true,"reason":"user"}));
    let session = item["scope"]["session"].as_str().map(str::to_owned);
    controller
        .perform(
            Operation::InteractionAnswer,
            json!({"interactionId":item["id"],"answer":answer}),
            session,
        )
        .await?;
    Ok(())
}

async fn present_request(
    local: &LocalDialogs,
    host: &TerminalFormHost,
    request: &Value,
    signal: &CancellationToken,
    config: AskUserConfig,
) -> Result<Option<Value>> {
    let title = ui_text(string(&request["title"]));
    let kind = string(&request["kind"]);
    match kind {
        "form"
            if request["form"]["hint"]["id"] == "prewalk.plan-review"
                && request["form"]["hint"]["version"] == "1" =>
        {
            present_prewalk(local, &request["form"], signal).await
        }
        "form" => present_ask_user_form(&request["form"], host, signal, config, None).await,
        "tool_approval" | "select" => {
            let (title, items) = if kind == "select" {
                (title, rows(&request["choices"]))
            } else {
                (
                    ui_text(&format!(
                        "{}\n\n{}",
                        string(&request["toolName"]),
                        string(&request["summary"])
                    )),
                    rows(&request["options"]),
                )
            };
            let choices = items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let label = format!(
                        "{}. {}{}",
                        index + 1,
                        ui_text(string(&item["title"])),
                        item["description"]
                            .as_str()
                            .map_or_else(String::new, |text| format!(" — {}", ui_text(text)))
                    );
                    choice(string(&item["id"]), &label, None)
                })
                .collect::<Vec<_>>();
            Ok(local
                .select(&title, &choices, DialogOptions::default(), signal)
                .await?
                .map(|id| {
                    if kind == "select" {
                        json!({"kind":kind,"choices":[id]})
                    } else {
                        json!({"kind":kind,"optionId":id})
                    }
                }))
        }
        "confirm" | "dependency" => {
            let (title, field) = if kind == "confirm" {
                (title, "confirmed")
            } else {
                (ui_text(string(&request["dependency"])), "approved")
            };
            let confirmed = local
                .confirm(
                    &title,
                    &ui_text(string(&request["message"])),
                    DialogOptions::default(),
                    signal,
                )
                .await?;
            Ok(Some(json!({"kind":kind,field:confirmed})))
        }
        "input" | "editor" => {
            let initial = string(&request["initialValue"]);
            let options = DialogOptions {
                placeholder: request["placeholder"].as_str().map(ui_text),
                ..Default::default()
            };
            let value = if kind == "input" {
                local.input(&title, initial, options, signal).await?
            } else {
                local
                    .run(signal, |dialogs, tui, done| {
                        dialogs.editor(tui, &title, initial, options, done)
                    })
                    .await?
            };
            Ok(value.map(|text| json!({"kind":kind,"text":text})))
        }
        _ => Err(Error::new(
            "unsupported",
            "No presenter is registered for this interaction.",
        )),
    }
}

async fn present_prewalk(
    local: &LocalDialogs,
    form: &Value,
    signal: &CancellationToken,
) -> Result<Option<Value>> {
    if signal.is_cancelled() {
        return Ok(None);
    }
    let invalid = |message| Error::new("invalid_request", message);
    let prepared = prepare_prewalk(form).map_err(invalid)?;
    let selected = match &prepared {
        PrewalkForm::Entry { title, choices } => {
            let choices = choices.each_ref().map(|label| choice(label, label, None));
            local
                .select(title, &choices, DialogOptions::default(), signal)
                .await?
                .map(|label| (label, None))
        }
        PrewalkForm::Review {
            markdown,
            max_feedback_bytes,
        } => {
            let max = *max_feedback_bytes;
            local
                .run(signal, |dialogs, tui, done| {
                    let host = tui.host();
                    let images = tui.terminal_images();
                    dialogs.custom(
                        tui,
                        false,
                        None,
                        crate::panels::fullscreen(),
                        done,
                        |finish| {
                            component_handle(
                                PlanReview::new(
                                    host,
                                    (local.theme)(),
                                    local.keys.clone(),
                                    markdown,
                                    finish,
                                    Some(Rc::new(move |result: &PlanResult| {
                                        result.feedback.as_deref().and_then(|feedback| {
                                            validate_feedback(feedback, max)
                                                .err()
                                                .map(str::to_owned)
                                        })
                                    })),
                                )
                                .with_terminal_images(images),
                            )
                        },
                    )
                })
                .await?
                .map(|result| (result.action.to_owned(), result.feedback))
        }
    };
    if signal.is_cancelled() {
        return Ok(None);
    }
    selected
        .map(|(action, feedback)| {
            prewalk_answer(form, &prepared, &action, feedback.as_deref()).map_err(invalid)
        })
        .transpose()
}

pub async fn present_element(
    controller: &TuiSessionController,
    host: &TerminalFormHost,
    element: &Value,
    signal: &CancellationToken,
    session: &str,
) -> Result<()> {
    let interactive = controller.client.capabilities().is_some_and(|hello| {
        let capabilities = hello.capabilities.as_deref().unwrap_or_default();
        capabilities.contains(&felan_protocol::UiCapability::UiAction)
            && felan_client::ui::ui_capability(string(&element["kind"]))
                .is_some_and(|kind| capabilities.contains(&kind))
            && hello.operations.iter().any(|op| op == "ui.action")
    });
    let result = present_ui_element(
        element,
        &create_generic_tui_driver(host),
        signal,
        interactive,
        None,
    )
    .await?;
    if !signal.is_cancelled()
        && controller.session_id().as_deref() == Some(session)
        && let Some(action) = result
    {
        controller
            .perform(Operation::UiAction, action, Some(session.into()))
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prewalk_feedback_matches_original_byte_limit() {
        let recorded = felan_json::parse(include_str!("../cases/mounts.json")).unwrap();
        let cases = recorded["prewalk"].as_array().unwrap();
        for case in cases {
            let form = &case["form"];
            let prepared = prepare_prewalk(form).unwrap();
            let feedback = case["feedback"].as_str().unwrap();
            let PrewalkForm::Review {
                max_feedback_bytes, ..
            } = prepared
            else {
                panic!("expected a plan review form");
            };
            let validation = validate_feedback(feedback, max_feedback_bytes).err();
            assert_eq!(json!(validation), case["validation"], "{feedback:?}");
            let answer = prewalk_answer(form, &prepared, "Provide feedback", Some(feedback)).ok();
            assert_eq!(json!(answer), case["answer"], "{feedback:?}");
        }
        println!("{} Prewalk feedback cases matched", cases.len());
    }
}
