use crate::{
    broker::{Reply, SessionUi},
    registry::Entry,
    ui_vocabulary::{UiCallbacks, VocabularyRequest},
};
use async_trait::async_trait;
use felan_extension::{Result, automation::Release, ui::*};
use felan_models::CancellationToken;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    sync::{Arc, LazyLock, Mutex, OnceLock, Weak, atomic::Ordering},
};

tokio::task_local! {
    static ACTIVATING_UI: usize;
}

pub(crate) struct RestoringUi {
    port: Arc<SessionUi>,
    pending: Mutex<Option<Vec<Value>>>,
    startup: Mutex<StartupUi>,
    defer_view_status: bool,
    ready: CancellationToken,
}

#[derive(Default)]
struct StartupUi {
    notices: Vec<Value>,
    last_status_binding: Option<String>,
    view_binding: Option<String>,
}

impl RestoringUi {
    pub(crate) fn new(port: Arc<SessionUi>, defer_view_status: bool) -> Arc<Self> {
        Arc::new(Self {
            port,
            pending: Mutex::new(Some(Vec::new())),
            startup: Mutex::default(),
            defer_view_status,
            ready: Default::default(),
        })
    }

    pub(crate) async fn activate(&self, activation: impl Future<Output = ()>) -> crate::Result<()> {
        ACTIVATING_UI
            .scope(self as *const Self as usize, activation)
            .await;
        self.flush_startup_notices().await
    }

    pub(crate) fn is_activating(&self) -> bool {
        ACTIVATING_UI.try_with(|active| *active == self as *const Self as usize) == Ok(true)
    }

    async fn flush_startup_notices(&self) -> crate::Result<()> {
        let notices = std::mem::take(&mut self.startup.lock().unwrap().notices);
        for notice in notices {
            self.port.publish(notice).await?;
        }
        Ok(())
    }

    pub(crate) fn release(self: Arc<Self>) {
        // The socket task takes the attach snapshot and queues its reply before yielding again.
        tokio::spawn(async move {
            let pending = self.pending.lock().unwrap().take().unwrap_or_default();
            for value in pending {
                if self.port.publish(value).await.is_err() {
                    if let Some(registry) = self.port.registry.upgrade() {
                        registry.fenced.store(true, Ordering::Release);
                    }
                    break;
                }
            }
            self.ready.cancel();
        });
    }
}
#[async_trait]
impl UiCallbacks for RestoringUi {
    fn can_request(&self, form: &UiForm, audience: Audience) -> bool {
        self.port.can_request(form, audience)
    }

    async fn request(
        &self,
        form: UiForm,
        options: VocabularyRequest,
    ) -> crate::Result<UiRequestResult> {
        self.port.request(form, options).await
    }

    async fn start_request(
        &self,
        form: UiForm,
        options: VocabularyRequest,
    ) -> crate::Result<futures::future::BoxFuture<'static, crate::Result<UiRequestResult>>> {
        self.port.start_request(form, options).await
    }

    async fn publish(&self, update: Value) -> crate::Result<()> {
        if self.ready.is_cancelled() {
            return self.port.publish(update).await;
        }
        if self.is_activating() {
            let view = update["kind"] == "view";
            let defer = {
                let id = update["id"].as_str().unwrap_or_default();
                let binding = |part| id.split_once(part).map(|(binding, _)| binding);
                let mut startup = self.startup.lock().unwrap();
                if update["kind"] == "notification"
                    && startup
                        .last_status_binding
                        .as_deref()
                        .is_some_and(|last| binding(":notice:") == Some(last))
                {
                    // A notice queued behind an extension's status does not block the next startup view.
                    startup.notices.push(update);
                    return Ok(());
                }
                let status = (update["kind"] == "status")
                    .then(|| binding(":status:"))
                    .flatten();
                startup.last_status_binding = status.map(str::to_owned);
                if view && self.defer_view_status {
                    startup.view_binding = binding(":element:").map(str::to_owned);
                }
                status.is_some() && status == startup.view_binding.as_deref()
            };
            if !defer {
                self.port.publish(update).await?;
                if view {
                    self.flush_startup_notices().await?;
                }
                return Ok(());
            }
        }
        if let Some(pending) = self.pending.lock().unwrap().as_mut() {
            pending.push(update);
            return Ok(());
        }
        self.ready.cancelled().await;
        self.port.publish(update).await
    }
}

pub(crate) fn plain(text: &str) -> String {
    static CONTROL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?:\x1b\]|\x{9d})[^\x07\x1b]*(?:\x07|\x1b\\)|(?:\x1b\[|\x{9b})[0-?]*[ -/]*[@-~]|\x1b[ -/]*[0-~]|[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x{9f}]").unwrap()
    });
    CONTROL.replace_all(text, "").into_owned()
}
fn status(id: String, key: &str, text: Option<&str>, fallback: &str) -> Value {
    let Some(text) = text else {
        return json!({"id":id,"remove":true});
    };
    let text = plain(text);
    let fallback = if text.is_empty() {
        fallback.to_owned()
    } else {
        String::from_utf16_lossy(&text.encode_utf16().take(1024).collect::<Vec<_>>())
    };
    json!({"id":id,"kind":"status","key":key,"value":{"kind":"text","text":text},"fallback":fallback})
}
struct State {
    message: Option<String>,
    visible: bool,
    expanded: bool,
}
pub(crate) struct DaemonUi {
    port: Arc<SessionUi>,
    entry: Arc<OnceLock<Weak<Entry>>>,
    lifetime: CancellationToken,
    dialogs: CancellationToken,
    state: Mutex<State>,
}
impl DaemonUi {
    pub fn new(port: Arc<SessionUi>, entry: Arc<OnceLock<Weak<Entry>>>) -> Self {
        Self {
            port,
            entry,
            lifetime: Default::default(),
            dialogs: Default::default(),
            state: Mutex::new(State {
                message: None,
                visible: true,
                expanded: false,
            }),
        }
    }
    pub fn cancel_dialogs(&self) {
        self.dialogs.cancel();
    }
    pub fn dispose(&self) {
        self.lifetime.cancel();
    }
    fn entry(&self) -> Result<Arc<Entry>> {
        if self.lifetime.is_cancelled() {
            return Err("Session extension UI is disposed.".into());
        }
        self.entry
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| "Session interaction requested before the runtime became active.".into())
    }
}
#[async_trait]
impl ContextUi for DaemonUi {
    fn present(&self, c: PresentationChange<'_>) -> Result<()> {
        use PresentationChange::*;
        let e = self.entry()?;
        let key_id = |kind: &str, key: &str| format!("{kind}:{}", hex::encode(Sha256::digest(key)));
        let v = match c {
            Notify(level, text) => {
                json!({"id":format!("notification:{}",level.as_str()),"kind":"notification","level":level,"text":plain(text)})
            }
            Status(key, t) => status(key_id("status", key), key, t, "Status"),
            Widget(key, lines, placement) => {
                let id = key_id("widget", key);
                match lines {
                    Some(lines) => {
                        json!({"id":id,"kind":"widget","text":lines.iter().map(|l|plain(l)).collect::<Vec<_>>().join("\n"),"placement":match placement { WidgetPlacement::AboveEditor=>"aboveEditor",WidgetPlacement::BelowEditor=>"belowEditor"}})
                    }
                    None => json!({"id":id,"remove":true}),
                }
            }
            Title(title) => json!({"id":"title","kind":"title","text":plain(title)}),
            WorkingMessage(_) | WorkingVisible(_) => {
                let mut st = self.state.lock().unwrap();
                match c {
                    WorkingVisible(v) => st.visible = v,
                    WorkingMessage(t) => st.message = t.map(plain),
                    _ => unreachable!(),
                }
                status(
                    "working".into(),
                    "working",
                    st.message.as_deref().filter(|_| st.visible),
                    "Working",
                )
            }
            ToolsExpanded(v) => {
                self.state.lock().unwrap().expanded = v;
                return Ok(());
            }
            WorkingIndicator | HiddenThinkingLabel => return Ok(()),
        };
        e.projection
            .with_state(|p, _, s| p.set_presentation(s, &v))
            .map_err(|e| e.message)
    }
    fn tools_expanded(&self) -> Result<bool> {
        self.entry()?;
        Ok(self.state.lock().unwrap().expanded)
    }
    fn can_request_form(&self, form: &UiForm, audience: Audience) -> bool {
        !self.dialogs.is_cancelled() && self.port.can_request(form, audience)
    }
    fn subscribe_clients(&self, listener: Arc<dyn Fn() + Send + Sync>) -> Release {
        match self.port.subscribe_clients(listener) {
            Ok(release) => Box::new(release),
            Err(_) => Box::new(|| {}),
        }
    }
    async fn request_form(&self, form: UiForm, o: RequestOptions) -> Result<UiRequestResult> {
        self.entry()?;
        // A child of the caller's signal is cancelled in the same call as the caller's, which is
        // when the broker looks for requests their requester gave up.
        let signal = o.signal.unwrap_or_default().child_token();
        if signal.is_cancelled() || self.dialogs.is_cancelled() {
            return Ok(UiRequestResult::Cancelled {
                reason: CancelReason::Abort,
            });
        }
        let reply = self.port.request(
            form,
            VocabularyRequest {
                binding_id: String::new(),
                signal: signal.clone(),
                audience: o.audience.unwrap_or(Audience::Session),
                timeout_ms: o.timeout_ms,
                deferrable: o.deferrable,
                transient: o.transient,
            },
        );
        tokio::pin!(reply);
        tokio::select! { biased; v=&mut reply=>v, _=self.dialogs.cancelled()=> {signal.cancel();reply.await} }
            .map_err(|e| e.message)
    }
    async fn dialog(&self, d: Dialog, o: RequestOptions) -> Result<Option<DialogAnswer>> {
        self.entry()?;
        let request = match &d {
            Dialog::Select { title, choices } => {
                json!({"kind":"select","title":plain(title),"multiple":false,"choices":choices.iter().enumerate().map(|(i,c)|json!({"id":i.to_string(),"title":plain(c)})).collect::<Vec<_>>()})
            }
            Dialog::Confirm { title, message } => {
                json!({"kind":"confirm","title":plain(title),"message":plain(message)})
            }
            Dialog::Input { title, placeholder } => {
                let mut v = json!({"kind":"input","title":plain(title)});
                if let Some(t) = placeholder {
                    v["placeholder"] = plain(t).into()
                }
                v
            }
            Dialog::Editor {
                title,
                initial_value,
            } => json!({"kind":"editor","title":plain(title),"initialValue":initial_value}),
        };
        if self.dialogs.is_cancelled() {
            return Ok(None);
        }
        let signal = self.dialogs.child_token();
        let reply = self.port.ask(
            request,
            VocabularyRequest {
                binding_id: String::new(),
                signal: signal.clone(),
                audience: o.audience.unwrap_or(Audience::Session),
                timeout_ms: o.timeout_ms,
                deferrable: o.deferrable,
                transient: o.transient,
            },
        );
        tokio::pin!(reply);
        let cancel = async {
            let external = o.signal.unwrap_or_default();
            if let Some(ms) = o.timeout_ms {
                tokio::select! {_=external.cancelled()=>(),_=tokio::time::sleep(std::time::Duration::from_millis(ms))=>()}
            } else {
                external.cancelled().await;
            }
        };
        let result =
            tokio::select! { biased; v=&mut reply=>v, _=cancel=> {signal.cancel();reply.await} }
                .map_err(|e| e.message)?;
        let Reply::Answered(v) = result else {
            return Ok(None);
        };
        Ok(match d {
            Dialog::Select { choices, .. } => v["choices"][0]
                .as_str()
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| choices.get(i))
                .cloned()
                .map(DialogAnswer::Choice),
            Dialog::Confirm { .. } => v["confirmed"].as_bool().map(DialogAnswer::Confirmed),
            Dialog::Input { .. } | Dialog::Editor { .. } => {
                v["text"].as_str().map(|s| DialogAnswer::Text(s.into()))
            }
        })
    }
}
