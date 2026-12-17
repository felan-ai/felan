use crate::{Error, Result};
use async_trait::async_trait;
use felan_extension::ui::*;
use felan_models::CancellationToken;
use felan_protocol::wire;
use futures::future::BoxFuture;
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::{
    future::Future,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{Mutex as Serial, OnceCell, watch};
use uuid::Uuid;

pub struct VocabularyRequest {
    pub binding_id: String,
    pub signal: CancellationToken,
    pub audience: Audience,
    pub timeout_ms: Option<u64>,
    pub deferrable: Option<bool>,
    pub transient: Option<bool>,
}
#[async_trait]
pub trait UiCallbacks: Send + Sync {
    fn can_request(&self, form: &UiForm, audience: Audience) -> bool;
    async fn request(&self, form: UiForm, options: VocabularyRequest) -> Result<UiRequestResult>;
    async fn start_request(
        &self,
        form: UiForm,
        options: VocabularyRequest,
    ) -> Result<BoxFuture<'static, Result<UiRequestResult>>> {
        let answer = self.request(form, options).await?;
        Ok(Box::pin(async move { Ok(answer) }))
    }
    async fn publish(&self, update: Value) -> Result<()>;
}
fn invalid(s: &str) -> Error {
    Error::new("invalid_request", s)
}
pub(crate) fn validate_request_options(
    audience: Audience,
    timeout_ms: Option<u64>,
    transient: Option<bool>,
    deferrable: Option<bool>,
) -> Result<()> {
    if timeout_ms.is_some_and(|n| !(1..=2147483647).contains(&n)) {
        return Err(invalid("Invalid UI timeout."));
    }
    if transient == Some(true) {
        if !matches!(audience, Audience::Host) {
            return Err(invalid("Transient UI requests require the host audience."));
        }
        if deferrable == Some(true) {
            return Err(invalid("Transient UI requests cannot be deferred."));
        }
    }
    Ok(())
}
fn stale() -> Error {
    Error::new("stale_request", "UI element is stale or foreign.")
}
fn aborted() -> Error {
    Error::new("unavailable", "This operation was aborted")
}
fn uid() -> Uuid {
    Uuid::new_v4()
}
tokio::task_local! { static PUBLISHER: usize; }
struct State {
    disposed: bool,
    bindings: IndexMap<String, Arc<Binding>>,
    elements: IndexMap<String, Arc<Element>>,
}
struct Inner {
    callbacks: Arc<dyn UiCallbacks>,
    state: Mutex<State>,
    count: watch::Sender<usize>,
    failures: Mutex<Vec<Error>>,
}
struct Work(watch::Sender<usize>);
impl Drop for Work {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1)
    }
}
impl Inner {
    fn outside(&self) -> Result<()> {
        if PUBLISHER
            .try_with(|p| *p == self as *const Self as usize)
            .unwrap_or(false)
        {
            return Err(invalid(
                "UI publication callbacks cannot reenter UI operations or disposal.",
            ));
        }
        Ok(())
    }
    fn track(&self) -> Work {
        self.count.send_modify(|n| *n += 1);
        Work(self.count.clone())
    }
    async fn publish(&self, v: Value) -> Result<()> {
        PUBLISHER
            .scope(self as *const Self as usize, self.callbacks.publish(v))
            .await
    }
    fn cleanup(&self, op: impl Future<Output = Result<()>> + Send + 'static, owner: Arc<Self>) {
        let guard = self.track();
        tokio::spawn(async move {
            let _guard = guard;
            if let Err(e) = op.await {
                owner.failures.lock().unwrap().push(e)
            }
        });
    }
}
struct Binding {
    inner: Weak<Inner>,
    id: String,
    signal: CancellationToken,
    reason: Mutex<CancelReason>,
    writes: Serial<()>,
    items: Mutex<Items>,
}
#[derive(Default)]
struct Items {
    elements: IndexMap<String, Arc<Element>>,
    statuses: IndexMap<String, String>,
    notices: IndexSet<String>,
}
impl Binding {
    fn owner(&self) -> Result<Arc<Inner>> {
        self.inner
            .upgrade()
            .ok_or_else(|| invalid("UI binding is inactive."))
    }
    fn check(&self) -> Result<()> {
        if self.signal.is_cancelled() || self.owner()?.state.lock().unwrap().disposed {
            return Err(invalid("UI binding is inactive."));
        }
        Ok(())
    }
    fn revoke(self: &Arc<Self>, inner: &Arc<Inner>, reason: CancelReason) {
        if self.signal.is_cancelled() {
            return;
        }
        *self.reason.lock().unwrap() = reason;
        self.signal.cancel();
        let elements: Vec<_> = self
            .items
            .lock()
            .unwrap()
            .elements
            .values()
            .cloned()
            .collect();
        for e in elements {
            e.begin_close(inner)
        }
        let binding = self.clone();
        let owner = inner.clone();
        inner.cleanup(
            async move {
                let _lock = binding.writes.lock().await;
                let ids = {
                    let mut items = binding.items.lock().unwrap();
                    std::mem::take(&mut items.statuses)
                        .into_values()
                        .chain(std::mem::take(&mut items.notices))
                        .collect::<Vec<_>>()
                };
                let results = futures::future::join_all(
                    ids.into_iter()
                        .map(|id| owner.publish(json!({"id":id,"remove":true}))),
                )
                .await;
                if results.iter().any(Result::is_err) {
                    Err(invalid("UI binding cleanup failed."))
                } else {
                    Ok(())
                }
            },
            inner.clone(),
        );
    }
}
#[derive(Clone)]
pub struct UiVocabulary(Arc<Inner>);
impl UiVocabulary {
    pub fn new(callbacks: Arc<dyn UiCallbacks>) -> Self {
        Self(Arc::new(Inner {
            callbacks,
            state: Mutex::new(State {
                disposed: false,
                bindings: IndexMap::new(),
                elements: IndexMap::new(),
            }),
            count: watch::channel(0).0,
            failures: Mutex::new(vec![]),
        }))
    }
    pub fn create_extension_ui(&self, package: &str) -> Result<Arc<dyn ExtensionUi>> {
        self.0.outside()?;
        let b = Arc::new(Binding {
            id: format!("ui:{}", uid()),
            inner: Arc::downgrade(&self.0),
            signal: CancellationToken::new(),
            reason: Mutex::new(CancelReason::Drain),
            writes: Serial::default(),
            items: Mutex::default(),
        });
        let prev = {
            let mut st = self.0.state.lock().unwrap();
            if st.disposed {
                return Err(invalid("UI vocabulary is disposed."));
            }
            st.bindings.insert(package.into(), b.clone())
        };
        if let Some(prev) = prev {
            prev.revoke(&self.0, CancelReason::Restart)
        }
        Ok(Arc::new(BoundUi(b)))
    }
    pub fn prepare_action(&self, input: &Value) -> Result<PreparedAction> {
        let action = wire::parse_named("UiActionRequestSchema", input)?;
        let e = self
            .0
            .state
            .lock()
            .unwrap()
            .elements
            .get(action["elementId"].as_str().unwrap_or_default())
            .cloned()
            .ok_or_else(stale)?;
        e.check()?;
        e.action(&action)?;
        Ok(PreparedAction { element: e, action })
    }
    pub async fn dispatch(&self, input: &Value, ctx: ActionContext) -> Result<()> {
        self.prepare_action(input)?.invoke(ctx).await
    }
    pub async fn dispose(&self) -> Result<()> {
        self.0.outside()?;
        let revoking = self.0.track();
        let bindings = {
            let mut s = self.0.state.lock().unwrap();
            s.disposed = true;
            std::mem::take(&mut s.bindings)
        };
        for b in bindings.into_values() {
            b.revoke(&self.0, CancelReason::Drain)
        }
        drop(revoking);
        let mut count = self.0.count.subscribe();
        let _ = count.wait_for(|n| *n == 0).await;
        if self.0.failures.lock().unwrap().is_empty() {
            Ok(())
        } else {
            Err(Error::new("unavailable", "UI vocabulary cleanup failed."))
        }
    }
    pub fn cleanup_failures(&self) -> Vec<Error> {
        self.0.failures.lock().unwrap().clone()
    }
}
pub struct PreparedAction {
    element: Arc<Element>,
    action: Value,
}
impl PreparedAction {
    pub async fn invoke(&self, ctx: ActionContext) -> Result<()> {
        let e = &self.element;
        let owner = e.binding.owner()?;
        owner.outside()?;
        wire::parse_named("IdSchema", &json!(ctx.request_id))?;
        e.check()?;
        let guard = owner.track();
        let (release, done) = watch::channel(false);
        let mut previous = e.actions.lock().unwrap().replace(done);
        let e = e.clone();
        let input = self.action.clone();
        let caller = ctx.signal.clone();
        let mut invocation = tokio::spawn(async move {
            if let Some(ref mut previous) = previous {
                let _ = previous.wait_for(|done| *done).await;
            }
            {
                let _writes = e.writes.lock().await;
                e.check()?;
            }
            if ctx.signal.is_cancelled() {
                return Err(aborted());
            }
            let action = e.action(&input)?;
            let handler = e
                .handler
                .as_ref()
                .ok_or_else(|| invalid("Interactive UI requires an action handler."))?;
            let signal = e.closed.child_token();
            let mut op = handler(
                action,
                ActionContext {
                    request_id: ctx.request_id,
                    signal: signal.clone(),
                },
            );
            let r = tokio::select! {
                biased;
                _=ctx.signal.cancelled()=>{signal.cancel();op.await},
                r=&mut op=>r,
            };
            after_action(&e, &ctx.signal, r)
        });
        let result = if self.action["outcome"] == "cancel" {
            tokio::select! {
                biased;
                _=caller.cancelled()=>Err(aborted()),
                r=&mut invocation=>r.map_err(|e|Error::new("unavailable",e.to_string()))?,
            }
        } else {
            invocation
                .await
                .map_err(|e| Error::new("unavailable", e.to_string()))?
        };
        release.send_replace(true);
        drop(guard);
        result
    }
}
fn after_action(
    e: &Element,
    caller: &CancellationToken,
    r: std::result::Result<(), String>,
) -> Result<()> {
    r.map_err(|m| Error::new("unavailable", m))?;
    if e.binding.signal.is_cancelled()
        || e.external
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        || caller.is_cancelled()
    {
        Err(aborted())
    } else {
        Ok(())
    }
}
struct Element {
    binding: Arc<Binding>,
    wire: String,
    local: String,
    source: Mutex<Value>,
    handler: Option<OnAction>,
    writes: Serial<()>,
    actions: Mutex<Option<watch::Receiver<bool>>>,
    external: Option<CancellationToken>,
    closed: CancellationToken,
    closing: Mutex<bool>,
    removed: OnceCell<Result<()>>,
    done: watch::Sender<bool>,
}
impl Element {
    fn check(&self) -> Result<()> {
        self.binding.check()?;
        if self.closed.is_cancelled()
            || self
                .external
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(stale());
        }
        Ok(())
    }
    fn action(&self, input: &Value) -> Result<UiActionRequest> {
        let source = self.source.lock().unwrap();
        let mut local = input.clone();
        local["elementId"] = json!(self.local);
        let action = felan_protocol::validate_ui_action(&source, &local)?;
        if self.handler.is_none() {
            return Err(invalid("Interactive UI requires an action handler."));
        }
        Ok(action)
    }
    fn begin_close(self: &Arc<Self>, owner: &Arc<Inner>) {
        let mut closing = self.closing.lock().unwrap();
        if *closing {
            return;
        }
        *closing = true;
        self.closed.cancel();
        owner
            .state
            .lock()
            .unwrap()
            .elements
            .shift_remove(&self.wire);
        self.binding
            .items
            .lock()
            .unwrap()
            .elements
            .shift_remove(&self.local);
        let e = self.clone();
        let inner = owner.clone();
        owner.cleanup(
            async move {
                let _writes = e.writes.lock().await;
                let r = inner.publish(json!({"id":e.wire,"remove":true})).await;
                let _ = e.removed.set(r.clone());
                e.done.send_replace(true);
                r
            },
            owner.clone(),
        );
    }
    async fn update(self: &Arc<Self>, v: Value, initial: bool) -> Result<()> {
        let owner = self.binding.owner()?;
        owner.outside()?;
        let next = wire::parse_ui_presentation(&v)?;
        {
            let prev = self.source.lock().unwrap();
            if next["id"] != prev["id"] || next["kind"] != prev["kind"] {
                return Err(invalid("UI update must preserve id and kind."));
            }
        }
        if self.handler.is_none() && next["actions"].as_array().is_some_and(|a| !a.is_empty()) {
            return Err(invalid("Interactive UI requires an action handler."));
        }
        let _work = owner.track();
        let _writes = self.writes.lock().await;
        self.check()?;
        if !initial && next["revision"].as_u64() <= self.source.lock().unwrap()["revision"].as_u64()
        {
            return Err(invalid("UI update revision must increase."));
        }
        let mut wire = next.clone();
        wire["id"] = json!(self.wire);
        let wire = wire::parse_ui_presentation(&wire)?;
        if let Err(err) = owner.publish(wire).await {
            self.begin_close(&owner);
            return Err(err);
        }
        self.check()?;
        *self.source.lock().unwrap() = next;
        Ok(())
    }
}
struct Handle(Arc<Element>);
#[async_trait]
impl ElementHandle for Handle {
    async fn update(&self, e: UiActionSource) -> felan_extension::Result<()> {
        self.update_wire(json!(e)).await
    }
    async fn update_wire(&self, e: Value) -> felan_extension::Result<()> {
        self.0.update(e, false).await.map_err(|e| e.message)
    }
    async fn close(&self) -> felan_extension::Result<()> {
        let owner = self.0.binding.owner().map_err(|e| e.message)?;
        owner.outside().map_err(|e| e.message)?;
        self.0.begin_close(&owner);
        let mut rx = self.0.done.subscribe();
        let _ = rx.wait_for(|done| *done).await;
        self.0
            .removed
            .get()
            .expect("close completed")
            .clone()
            .map_err(|e| e.message)
    }
}
struct BoundUi(Arc<Binding>);
impl BoundUi {
    async fn write(&self, mut v: Value, op: &str) -> Result<()> {
        let b = &self.0;
        let owner = b.owner()?;
        owner.outside()?;
        let _work = owner.track();
        let _serial = b.writes.lock().await;
        b.check()?;
        let local = v["id"].as_str().unwrap_or_default().to_owned();
        match op {
            "notify" => {
                b.items.lock().unwrap().notices.insert(local);
                owner.publish(v).await
            }
            "status" => {
                let wire = b
                    .items
                    .lock()
                    .unwrap()
                    .statuses
                    .entry(local)
                    .or_insert_with(|| format!("{}:status:{}", b.id, uid()))
                    .clone();
                v["id"] = json!(wire);
                owner.publish(wire::parse_ui_presentation(&v)?).await
            }
            _ => {
                let id = b
                    .items
                    .lock()
                    .unwrap()
                    .statuses
                    .get(&local)
                    .cloned()
                    .ok_or_else(stale)?;
                owner.publish(json!({"id":id,"remove":true})).await?;
                b.items.lock().unwrap().statuses.shift_remove(&local);
                Ok(())
            }
        }
    }
    async fn present(&self, raw: Value, o: PresentOptions) -> Result<Arc<dyn ElementHandle>> {
        let b = &self.0;
        let owner = b.owner()?;
        owner.outside()?;
        b.check()?;
        let _work = owner.track();
        let source = wire::parse_ui_presentation(&raw)?;
        if source["kind"] == "status" {
            return Err(invalid("Status is not an interactive UI element."));
        }
        if source["actions"].as_array().is_some_and(|a| !a.is_empty()) && o.on_action.is_none() {
            return Err(invalid("Interactive UI requires an action handler."));
        }
        let local = source["id"].as_str().unwrap_or_default().to_owned();
        let e = Arc::new(Element {
            binding: b.clone(),
            wire: format!("{}:element:{}", b.id, uid()),
            local: local.clone(),
            source: Mutex::new(source.clone()),
            handler: o.on_action,
            writes: Serial::default(),
            actions: Mutex::default(),
            external: o.signal.clone(),
            closed: b.signal.child_token(),
            closing: Mutex::default(),
            done: watch::channel(false).0,
            removed: OnceCell::new(),
        });
        {
            let mut state = owner.state.lock().unwrap();
            let mut items = b.items.lock().unwrap();
            if items.elements.contains_key(&local) {
                return Err(invalid("UI element is already presented."));
            }
            if b.signal.is_cancelled()
                || o.signal
                    .as_ref()
                    .is_some_and(CancellationToken::is_cancelled)
            {
                return Err(aborted());
            }
            items.elements.insert(local, e.clone());
            state.elements.insert(e.wire.clone(), e.clone());
        }
        if let Some(signal) = o.signal {
            let e = e.clone();
            let inner = owner.clone();
            tokio::spawn(async move {
                tokio::select! {biased;_=e.closed.cancelled()=>{},_=signal.cancelled()=>e.begin_close(&inner)}
            });
        }
        if let Err(err) = e.update(source, true).await {
            e.begin_close(&owner);
            return Err(err);
        }
        Ok(Arc::new(Handle(e)))
    }
    async fn start_request(
        &self,
        form: UiForm,
        o: RequestOptions,
    ) -> Result<BoxFuture<'static, Result<UiRequestResult>>> {
        let b = self.0.clone();
        let inner = b.owner()?;
        inner.outside()?;
        b.check()?;
        let form = UiForm::from_wire(wire::parse_ui_form(&json!(form))?)
            .map_err(|e| invalid(&e.to_string()))?;
        let audience = o.audience.unwrap_or(Audience::Session);
        validate_request_options(audience, o.timeout_ms, o.transient, o.deferrable)?;
        let caller = o.signal.unwrap_or_default();

        if caller.is_cancelled() {
            return Ok(Box::pin(async {
                Ok(UiRequestResult::Cancelled {
                    reason: CancelReason::Abort,
                })
            }));
        }
        let signal = b.signal.child_token();
        let options = VocabularyRequest {
            binding_id: b.id.clone(),
            audience,
            signal: signal.clone(),
            timeout_ms: o.timeout_ms,
            transient: o.transient,
            deferrable: o.deferrable,
        };
        let callback = inner.clone();
        let guard = inner.track();
        let f = form.clone();
        let cb_signal = signal.clone();
        let (published, mut publication) = tokio::sync::oneshot::channel();
        let mut handle = tokio::spawn(async move {
            let _work = guard;
            if cb_signal.is_cancelled() {
                return Ok(UiRequestResult::Cancelled {
                    reason: CancelReason::Abort,
                });
            }
            let r = async {
                let answer = callback.callbacks.start_request(f, options).await?;
                let _ = published.send(());
                answer.await
            }
            .await;
            if cb_signal.is_cancelled()
                && let Err(e) = &r
            {
                callback.failures.lock().unwrap().push(e.clone())
            }
            r
        });
        let mut outcome = tokio::spawn(async move {
            let timeout = async {
                if let Some(ms) = o.timeout_ms {
                    tokio::time::sleep(Duration::from_millis(ms)).await
                } else {
                    std::future::pending::<()>().await
                }
            };
            let cancelled = |reason| Ok(UiRequestResult::Cancelled { reason });
            let response = tokio::select! {biased;_=b.signal.cancelled()=>return cancelled(*b.reason.lock().unwrap()),_=timeout=>{signal.cancel();return cancelled(CancelReason::Timeout)},_=caller.cancelled()=>{signal.cancel();return cancelled(CancelReason::Abort)},r=&mut handle=>r.map_err(|_|invalid("Invalid UI request outcome."))??};
            match response {
                UiRequestResult::Answered { answer } => Ok(UiRequestResult::Answered {
                    answer: felan_protocol::validate_ui_form_answer(&json!(form), &json!(answer))?,
                }),
                UiRequestResult::Deferred { ref interaction_id } => {
                    wire::parse_named("IdSchema", &json!(interaction_id))?;
                    Ok(response)
                }
                UiRequestResult::Cancelled { .. } => Ok(response),
            }
        });
        tokio::select! {
            biased;
            _ = &mut publication => Ok(Box::pin(async move {
                outcome.await.map_err(|_| invalid("Invalid UI request outcome."))?
            })),
            result = &mut outcome => {
                let answer = result.map_err(|_| invalid("Invalid UI request outcome."))??;
                Ok(Box::pin(async move { Ok(answer) }))
            }
        }
    }
}
#[async_trait]
impl ExtensionUi for BoundUi {
    fn can_request(&self, f: &UiForm, a: Option<Audience>) -> bool {
        self.0.check().is_ok()
            && wire::parse_ui_form(&json!(f))
                .ok()
                .and_then(|f| UiForm::from_wire(f).ok())
                .is_some_and(|f| {
                    self.0
                        .owner()
                        .is_ok_and(|o| o.callbacks.can_request(&f, a.unwrap_or(Audience::Session)))
                })
    }
    async fn notify(&self, level: UiStatusSeverity, text: &str) -> felan_extension::Result<()> {
        let p=wire::parse_named("PresentationSchema",&json!({"id":format!("{}:notice:{}",self.0.id,uid()),"kind":"notification","level":level,"text":text})).map_err(|e|e.message)?;
        self.write(p, "notify").await.map_err(|e| e.message)
    }
    async fn status(&self, item: UiStatus) -> felan_extension::Result<()> {
        let mut value = json!({"id":item.id,"kind":item.kind,"key":item.key});
        if let Some(hint) = item.hint {
            value["hint"] = json!(hint);
        }
        value["value"] = json!(item.value);
        if let Some(severity) = item.severity {
            value["severity"] = json!(severity);
        }
        value["fallback"] = item.fallback.into();
        let status = wire::parse_ui_presentation(&value).map_err(|e| e.message)?;
        self.write(status, "status").await.map_err(|e| e.message)
    }
    async fn remove_status(&self, id: &str) -> felan_extension::Result<()> {
        wire::parse_named("IdSchema", &json!(id)).map_err(|e| e.message)?;
        self.write(json!({"id":id}), "remove")
            .await
            .map_err(|e| e.message)
    }
    async fn request(
        &self,
        f: UiForm,
        o: RequestOptions,
    ) -> felan_extension::Result<UiRequestResult> {
        <Self as ExtensionUi>::start_request(self, f, o)
            .await?
            .await
    }
    async fn start_request(
        &self,
        f: UiForm,
        o: RequestOptions,
    ) -> felan_extension::Result<UiRequestAnswer> {
        let answer = self.start_request(f, o).await.map_err(|e| e.message)?;
        Ok(Box::pin(async move { answer.await.map_err(|e| e.message) }))
    }
    async fn present(
        &self,
        e: UiActionSource,
        o: PresentOptions,
    ) -> felan_extension::Result<Arc<dyn ElementHandle>> {
        self.present_wire(json!(e), o).await
    }
    async fn present_wire(
        &self,
        e: Value,
        o: PresentOptions,
    ) -> felan_extension::Result<Arc<dyn ElementHandle>> {
        self.present(e, o).await.map_err(|e| e.message)
    }
}
