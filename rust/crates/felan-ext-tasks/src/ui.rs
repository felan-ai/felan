use crate::{
    graph::*,
    store::TaskStore,
    view::{TaskView, mutation_input},
};
use felan_agent::CancellationToken;
use felan_extension::ui::{ElementHandle, ExtensionUi, OnAction, PresentOptions};
use felan_protocol::UiActionSource;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};
const CLOSED: &str = "Task presentation is closed.";
const ABORT: &str = "This operation was aborted";
enum Message {
    Changed(TaskState),
    Action {
        request: Value,
        signal: CancellationToken,
        reply: oneshot::Sender<Result<()>>,
    },
}
type Presented = (String, Arc<dyn ElementHandle>);
#[derive(Default)]
struct Slot(Mutex<Option<Presented>>);
impl Slot {
    fn set(&self, kind: String, handle: Arc<dyn ElementHandle>) {
        *self.0.lock().unwrap() = Some((kind, handle));
    }
    async fn close(&self) -> Result<()> {
        let current = self.0.lock().unwrap().take();
        if let Some((_, h)) = current {
            h.close().await?
        }
        Ok(())
    }
}
struct Screen<'a> {
    view: TaskView,
    ui: &'a dyn ExtensionUi,
    handle: &'a Slot,
    lifetime: &'a CancellationToken,
    on_action: OnAction,
    store: &'a TaskStore,
    actor: &'a str,
    failure: Option<String>,
    closing: bool,
}
impl Screen<'_> {
    fn options(&self) -> PresentOptions {
        PresentOptions {
            signal: Some(self.lifetime.clone()),
            on_action: Some(self.on_action.clone()),
        }
    }
    async fn render(&mut self, state: &TaskState) -> Result<()> {
        if self.closing || self.lifetime.is_cancelled() {
            return Ok(());
        }
        let current = self.view.render(state)?;
        let kind = s(current, "kind").to_owned();
        let element: UiActionSource =
            serde_json::from_value(current.clone()).map_err(|e| e.to_string())?;
        let previous = self.handle.0.lock().unwrap().clone();
        let Some((previous_kind, handle)) = previous else {
            return Ok(());
        };
        let result = async {
            if previous_kind == kind {
                return handle.update(element).await;
            }
            self.handle.close().await?;
            if !self.lifetime.is_cancelled() {
                self.handle
                    .set(kind, self.ui.present(element, self.options()).await?);
            }
            Ok(())
        }
        .await;
        if let Err(e) = &result {
            self.failure = Some(e.clone());
        }
        result
    }
    async fn dispatch(&mut self, message: Message) -> Result<()> {
        match message {
            Message::Changed(state) if state.revision > self.view.graph_revision => {
                self.render(&state).await?
            }
            Message::Action {
                request,
                signal,
                reply,
            } => {
                let result = if self.closing || self.lifetime.is_cancelled() {
                    Err(CLOSED.into())
                } else {
                    self.action(&request, &signal).await
                };
                let _ = reply.send(result);
                if let Some(err) = self.failure.take() {
                    return Err(err);
                }
            }
            _ => (),
        }
        Ok(())
    }
    async fn action(&mut self, r: &Value, signal: &CancellationToken) -> Result<()> {
        let aborted = || self.lifetime.is_cancelled() || signal.is_cancelled();
        if aborted() {
            return Err(ABORT.into());
        }
        self.view.validate(r)?;
        if r["actionId"] == "close" {
            self.closing = true;
            self.failure = self.handle.close().await.err();
            return Ok(());
        }
        let state = self.store.snapshot().await?;
        if aborted() {
            return Err(ABORT.into());
        }
        if self.view.graph_revision != state.revision {
            self.render(&state).await?;
            return Err(
                "Task state changed. Review the refreshed view before retrying the action.".into(),
            );
        }
        match s(r, "actionId") {
            "create" => {
                let input = mutation_input(&r["values"], None)?;
                let (_, task) = self.store.create(&input).await?;
                self.view.created(s(&task, "id"))
            }
            "update" => {
                let id = self
                    .view
                    .selected
                    .as_deref()
                    .ok_or("Task presentation is closed.")?;
                state.get(id)?;
                let input = mutation_input(&r["values"], Some(id))?;
                self.store.update(&input, self.actor).await?;
            }
            _ => self.view.navigate(&state, r)?,
        }
        if !aborted() {
            self.render(&self.store.snapshot().await?).await?
        }
        Ok(())
    }
}
pub async fn show(
    ui: &dyn ExtensionUi,
    store: &TaskStore,
    id: String,
    actor: &str,
    lifetime: &CancellationToken,
    writable: bool,
) -> Result<()> {
    if lifetime.is_cancelled() {
        return Err(ABORT.into());
    }
    let (tx, mut rx) = mpsc::unbounded_channel();
    let send = tx.clone();
    let cancel = lifetime.clone();
    let on_action: OnAction = Arc::new(move |r, ctx| {
        let tx = send.clone();
        let cancel = cancel.clone();
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(CLOSED.into());
            }
            let (reply, done) = oneshot::channel();
            tx.send(Message::Action {
                request: serde_json::to_value(r).map_err(|e| e.to_string())?,
                signal: ctx.signal,
                reply,
            })
            .map_err(|_| CLOSED)?;
            done.await.map_err(|_| CLOSED)?
        })
    });
    let slot = Slot::default();
    let mut screen = Screen {
        ui,
        store,
        actor,
        view: TaskView::new(id, writable),
        lifetime,
        handle: &slot,
        on_action,
        failure: None,
        closing: false,
    };
    let subscription = Mutex::new(None::<crate::store::Subscription>);
    let unsubscribe = || {
        if let Some(sub) = subscription.lock().unwrap().take() {
            sub.unsubscribe();
        }
    };
    let work = async {
        let state = store.snapshot().await?;
        if lifetime.is_cancelled() {
            return Err(ABORT.into());
        }
        let initial = screen.view.render(&state)?;
        let kind = s(initial, "kind").to_owned();
        let revision = initial["revision"].clone();
        let element = serde_json::from_value(initial.clone()).map_err(|e| e.to_string())?;
        let presenting = ui.present(element, screen.options());
        tokio::pin!(presenting);
        loop {
            tokio::select! {
                result=&mut presenting => {slot.set(kind,result?);break;}
                Some(msg)=rx.recv() => screen.dispatch(msg).await?,
            }
        }
        if screen.closing || lifetime.is_cancelled() {
            return Ok(());
        }
        if screen.view.current["revision"] != revision {
            screen.render(&store.snapshot().await?).await?;
        }
        *subscription.lock().unwrap() = Some(store.subscribe(Arc::new(move |s| {
            let _ = tx.send(Message::Changed(s.clone()));
        }))?);
        let state = store.snapshot().await?;
        if state.revision > screen.view.graph_revision {
            screen.render(&state).await?;
        }
        while !screen.closing {
            let message = tokio::select! {
                biased;
                _=lifetime.cancelled()=>break,
                message=rx.recv()=>message,
            };
            let Some(message) = message else { break };
            screen.dispatch(message).await?;
        }
        Ok(())
    };
    tokio::pin!(work);
    let result = tokio::select! {
        result=&mut work=>result,
        _=lifetime.cancelled()=>{unsubscribe();let close=slot.close().await;work.await.and(close)}
    };
    unsubscribe();
    result.and(slot.close().await)
}
