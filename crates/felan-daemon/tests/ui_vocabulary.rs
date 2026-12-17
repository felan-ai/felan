use async_trait::async_trait;
use felan_daemon::{Error, Result, ui_vocabulary::*};
use felan_extension::ui::*;
use felan_models::CancellationToken;
use futures::future::BoxFuture;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::sync::{
    Arc, LazyLock, Mutex, OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;
static REF: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(include_str!("ui_vocabulary/reference.json")).unwrap());
fn typed<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}
fn msg(k: &str) -> &str {
    REF["errors"][k].as_str().unwrap()
}
type Publisher = dyn Fn(Value) -> BoxFuture<'static, Result<()>> + Send + Sync;
#[derive(Default)]
struct Callbacks {
    updates: Mutex<Vec<Value>>,
    requests: Mutex<Vec<Value>>,
    response: Mutex<Option<Value>>,
    wait: Mutex<Option<Arc<Gate>>>,
    publisher: Mutex<Option<Arc<Publisher>>>,
}
#[derive(Default)]
struct Gate {
    entered: Notify,
    release: Notify,
    signal: Mutex<Option<CancellationToken>>,
}
impl Gate {
    async fn block(&self, signal: CancellationToken) {
        *self.signal.lock().unwrap() = Some(signal);
        self.entered.notify_one();
        self.release.notified().await
    }
}
#[async_trait]
impl UiCallbacks for Callbacks {
    fn can_request(&self, _: &UiForm, _: Audience) -> bool {
        false
    }
    async fn publish(&self, v: Value) -> Result<()> {
        self.updates.lock().unwrap().push(v.clone());
        let cb = self.publisher.lock().unwrap().clone();
        if let Some(cb) = cb {
            cb(v).await
        } else {
            Ok(())
        }
    }
    async fn request(&self, _: UiForm, o: VocabularyRequest) -> Result<UiRequestResult> {
        assert!(o.binding_id.starts_with("ui:"));
        let mut opts = json!({"audience":o.audience});
        if let Some(v) = o.timeout_ms {
            opts["timeoutMs"] = json!(v)
        }
        if let Some(v) = o.deferrable {
            opts["deferrable"] = json!(v)
        }
        if let Some(v) = o.transient {
            opts["transient"] = json!(v)
        }
        self.requests.lock().unwrap().push(opts);
        let gate = self.wait.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.block(o.signal).await;
        }
        self.response
            .lock()
            .unwrap()
            .as_ref()
            .map(typed)
            .ok_or_else(|| Error::new("unavailable", "late request failure"))
    }
}
fn fixture() -> (Arc<Callbacks>, UiVocabulary, Arc<dyn ExtensionUi>) {
    let cb = Arc::new(Callbacks::default());
    let v = UiVocabulary::new(cb.clone());
    let ui = v.create_extension_ui("extension").unwrap();
    (cb, v, ui)
}
fn doc(rev: u64) -> UiActionSource {
    let mut d = REF["doc"].clone();
    d["revision"] = json!(rev);
    typed(&d)
}
fn action(id: &str, rev: u64) -> Value {
    let mut a = REF["action"].clone();
    a["elementId"] = json!(id);
    a["revision"] = json!(rev);
    a
}
fn ctx() -> ActionContext {
    ActionContext {
        request_id: "request".into(),
        signal: CancellationToken::new(),
    }
}
fn handler() -> OnAction {
    Arc::new(|_, _| Box::pin(async { Ok(()) }))
}
fn opts(handler: OnAction) -> PresentOptions {
    PresentOptions {
        signal: None,
        on_action: Some(handler),
    }
}
fn id(cb: &Callbacks) -> String {
    cb.updates.lock().unwrap().last().unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}
#[tokio::test]
async fn form_contract() {
    let (cb, v, ui) = fixture();
    assert!(!ui.can_request(&typed(&REF["form"]), Some(Audience::Host)));
    assert!(cb.requests.lock().unwrap().is_empty() && cb.updates.lock().unwrap().is_empty());
    for case in REF["requests"].as_array().unwrap() {
        cb.requests.lock().unwrap().clear();
        *cb.response.lock().unwrap() = Some(case["response"].clone());
        let o = &case["options"];
        let options = RequestOptions {
            signal: (case["preabort"] == true).then(|| {
                let s = CancellationToken::new();
                s.cancel();
                s
            }),
            audience: o.get("audience").map(typed),
            timeout_ms: o["timeoutMs"].as_u64(),
            transient: o["transient"].as_bool(),
            deferrable: o["deferrable"].as_bool(),
        };
        let r = ui.request(typed(&case["form"]), options).await;
        match r {
            Ok(r) => assert_eq!(json!(r), case["result"]),
            Err(e) => assert_eq!(e, case["error"].as_str().unwrap()),
        }
        assert_eq!(json!(*cb.requests.lock().unwrap()), case["calls"]);
    }
    v.dispose().await.unwrap()
}
#[tokio::test]
async fn presentation_keeps_author_key_order_on_create_and_update() {
    let (cb, _v, ui) = fixture();
    let mut input = json!({"kind":"document","hint":{"version":"1","id":"test"},"id":"doc","revision":1,"title":"Title","markdown":"body","actions":[],"fallback":"Fallback"});
    let handle = ui
        .present_wire(input.clone(), PresentOptions::default())
        .await
        .unwrap();
    input["revision"] = 2.into();
    handle.update_wire(input.clone()).await.unwrap();
    for (i, update) in cb.updates.lock().unwrap().iter().enumerate() {
        input["id"] = update["id"].clone();
        input["revision"] = (i + 1).into();
        assert_eq!(felan_json::to_string(update), felan_json::to_string(&input));
    }
}
#[tokio::test]
async fn element_contract() {
    let (cb, v, ui) = fixture();
    assert_eq!(
        ui.present(doc(1), Default::default()).await.err().unwrap(),
        msg("noHandler")
    );
    let mut d = REF["doc"].clone();
    d["markdown"] = json!("<b>unsafe</b>");
    assert_eq!(
        ui.present(typed(&d), opts(handler())).await.err().unwrap(),
        msg("unsafe")
    );
    let h = ui.present(doc(1), opts(handler())).await.unwrap();
    let first = id(&cb);
    assert_eq!(
        ui.present(doc(1), opts(handler())).await.err().unwrap(),
        msg("duplicate")
    );
    assert_eq!(
        v.dispatch(&REF["action"], ctx()).await.unwrap_err().message,
        msg("foreign")
    );
    let mut a = action(&first, 1);
    a["values"] = json!({"extra":true});
    assert_eq!(
        v.dispatch(&a, ctx()).await.unwrap_err().message,
        msg("fields")
    );
    let mut a = action(&first, 1);
    a["outcome"] = json!("cancel");
    assert_eq!(
        v.dispatch(&a, ctx()).await.unwrap_err().message,
        msg("outcome")
    );
    let prepared = v.prepare_action(&action(&first, 1)).unwrap();
    assert_eq!(h.update(doc(1)).await.unwrap_err(), msg("revision"));
    let mut d = REF["doc"].clone();
    d["id"] = json!("other");
    assert_eq!(h.update(typed(&d)).await.unwrap_err(), msg("id"));
    h.update(doc(2)).await.unwrap();
    assert_eq!(
        prepared.invoke(ctx()).await.unwrap_err().message,
        msg("stale")
    );
    v.dispatch(&action(&first, 2), ctx()).await.unwrap();
    h.close().await.unwrap();
    assert_eq!(
        v.prepare_action(&action(&first, 2)).err().unwrap().message,
        msg("closed")
    );
    let received = Arc::new(Mutex::new(None));
    let sink = received.clone();
    let _view = ui
        .present(
            typed(&REF["view"]),
            opts(Arc::new(move |a, c| {
                *sink.lock().unwrap() = Some((a, c.request_id));
                Box::pin(async { Ok(()) })
            })),
        )
        .await
        .unwrap();
    let mut a = action(&id(&cb), 1);
    a["itemId"] = json!("other");
    a["values"] = json!({"note":"x"});
    assert_eq!(
        v.dispatch(&a, ctx()).await.unwrap_err().message,
        msg("item")
    );
    a["itemId"] = json!("row");
    a["values"] = json!({});
    assert_eq!(
        v.dispatch(&a, ctx()).await.unwrap_err().message,
        msg("missing")
    );
    a["values"] = json!({"note":"x"});
    v.dispatch(&a, ctx()).await.unwrap();
    let (actual, request) = received.lock().unwrap().take().unwrap();
    a["elementId"] = REF["view"]["id"].clone();
    assert_eq!(json!(actual), a);
    assert_eq!(request, ctx().request_id);
    let mut st = REF["status"].clone();
    st["value"]["value"] = json!(-1);
    assert!(serde_json::from_value::<UiStatus>(st.clone()).is_err());
    assert_eq!(
        felan_protocol::wire::parse_ui_presentation(&st)
            .unwrap_err()
            .message,
        msg("status")
    );
    assert_eq!(
        ui.notify(UiStatusSeverity::Info, &"x".repeat(70000))
            .await
            .unwrap_err(),
        msg("notification")
    );
    v.dispose().await.unwrap();
    assert_eq!(
        ui.notify(UiStatusSeverity::Info, "late").await.unwrap_err(),
        msg("inactive")
    );
    assert_eq!(
        v.create_extension_ui("pkg").err().unwrap().message,
        msg("disposed")
    );
}
#[tokio::test]
async fn binding_namespaces_reload_and_cleanup() {
    let (cb, v, one) = fixture();
    let two = v.create_extension_ui("peer").unwrap();
    let _one = one.present(doc(1), opts(handler())).await.unwrap();
    let old = id(&cb);
    two.present(doc(1), opts(handler())).await.unwrap();
    let other = id(&cb);
    one.status(typed(&REF["status"])).await.unwrap();
    let status = id(&cb);
    two.status(typed(&REF["status"])).await.unwrap();
    let peer_status = id(&cb);
    assert_ne!(old, other);
    assert_ne!(status, peer_status);
    assert_eq!(
        two.remove_status(&status).await.unwrap_err(),
        msg("foreign")
    );
    let prepared = v.prepare_action(&action(&old, 1)).unwrap();
    let next = v.create_extension_ui("extension").unwrap();
    next.present(doc(1), opts(handler())).await.unwrap();
    let new = id(&cb);
    assert_ne!(new, old);
    assert_eq!(
        prepared.invoke(ctx()).await.unwrap_err().message,
        msg("inactive")
    );
    v.dispatch(&action(&new, 1), ctx()).await.unwrap();
    v.dispatch(&action(&other, 1), ctx()).await.unwrap();
    two.remove_status("shared").await.unwrap();
    v.dispose().await.unwrap();
    let updates = cb.updates.lock().unwrap();
    for key in [&old, &other, &new, &status, &peer_status] {
        assert_eq!(
            updates
                .iter()
                .filter(|v| v["remove"] == true && v["id"] == **key)
                .count(),
            1
        )
    }
}
#[tokio::test]
async fn serial_actions_recheck_after_update_or_close() {
    for close in [false, true] {
        let (cb, v, ui) = fixture();
        let gate = Arc::new(Gate::default());
        let cell: Arc<OnceLock<Arc<dyn ElementHandle>>> = Default::default();
        let g = gate.clone();
        let h = cell.clone();
        let handle = ui
            .present(
                doc(1),
                opts(Arc::new(move |_, ctx| {
                    let h = h.clone();
                    let g = g.clone();
                    Box::pin(async move {
                        g.block(ctx.signal).await;
                        if close {
                            h.get().unwrap().close().await
                        } else {
                            h.get().unwrap().update(doc(2)).await
                        }
                    })
                })),
            )
            .await
            .unwrap();
        cell.set(handle).ok().unwrap();
        let wire = id(&cb);
        let prepared = v.prepare_action(&action(&wire, 1)).unwrap();
        let first = tokio::spawn(async move { prepared.invoke(ctx()).await });
        gate.entered.notified().await;
        let queued = v.prepare_action(&action(&wire, 1)).unwrap();
        let second = tokio::spawn(async move { queued.invoke(ctx()).await });
        tokio::task::yield_now().await;
        assert!(!second.is_finished());
        gate.release.notify_one();
        first.await.unwrap().unwrap();
        assert_eq!(
            second.await.unwrap().unwrap_err().message,
            msg(if close { "closed" } else { "stale" })
        );
        v.dispose().await.unwrap();
    }
}
#[tokio::test]
async fn handler_failure_does_not_poison_queue() {
    let (cb, v, ui) = fixture();
    let count = Arc::new(AtomicUsize::new(0));
    ui.present(
        doc(1),
        opts(Arc::new(move |_, _| {
            let first = count.fetch_add(1, Ordering::Relaxed) == 0;
            Box::pin(async move {
                if first {
                    Err("handler failed".into())
                } else {
                    Ok(())
                }
            })
        })),
    )
    .await
    .unwrap();
    let a = action(&id(&cb), 1);
    assert_eq!(
        v.dispatch(&a, ctx()).await.unwrap_err().message,
        "handler failed"
    );
    v.dispatch(&a, ctx()).await.unwrap();
    v.dispose().await.unwrap()
}
#[tokio::test]
async fn active_action_cancellation() {
    for source in ["caller", "reload", "element"] {
        let (cb, v, ui) = fixture();
        let gate = Arc::new(Gate::default());
        let g = gate.clone();
        let element = CancellationToken::new();
        let h = ui
            .present(
                doc(1),
                PresentOptions {
                    signal: Some(element.clone()),
                    on_action: Some(Arc::new(move |_, ctx| {
                        let g = g.clone();
                        Box::pin(async move {
                            g.block(ctx.signal).await;
                            Ok(())
                        })
                    })),
                },
            )
            .await
            .unwrap();
        let prepared = v.prepare_action(&action(&id(&cb), 1)).unwrap();
        let ctx = ctx();
        let caller = ctx.signal.clone();
        let dispatch = tokio::spawn(async move { prepared.invoke(ctx).await });
        gate.entered.notified().await;
        match source {
            "caller" => caller.cancel(),
            "element" => element.cancel(),
            _ => {
                v.create_extension_ui("extension").unwrap();
            }
        }
        let signal = gate.signal.lock().unwrap().clone().unwrap();
        signal.cancelled().await;
        h.close().await.unwrap();
        let dispose = tokio::spawn(async move { v.dispose().await });
        tokio::task::yield_now().await;
        assert!(!dispose.is_finished());
        gate.release.notify_one();
        assert!(dispatch.await.unwrap().is_err());
        dispose.await.unwrap().unwrap();
    }
}
#[tokio::test]
async fn request_timeout_reload_and_late_error() {
    for cause in ["timeout", "restart", "abort"] {
        let (cb, v, ui) = fixture();
        let gate = Arc::new(Gate::default());
        *cb.wait.lock().unwrap() = Some(gate.clone());
        if cause != "abort" {
            *cb.response.lock().unwrap() = Some(json!({"state":"cancelled","reason":"user"}));
        }
        let token = CancellationToken::new();
        let opts = RequestOptions {
            signal: Some(token.clone()),
            timeout_ms: (cause == "timeout").then_some(10),
            ..Default::default()
        };
        let pending = tokio::spawn(async move { ui.request(typed(&REF["form"]), opts).await });
        gate.entered.notified().await;
        match cause {
            "restart" => {
                v.create_extension_ui("extension").unwrap();
            }
            "abort" => token.cancel(),
            _ => {}
        }
        let r = pending.await.unwrap().unwrap();
        assert_eq!(json!(r), json!({"state":"cancelled","reason":cause}));
        assert!(gate.signal.lock().unwrap().as_ref().unwrap().is_cancelled());
        let v2 = v.clone();
        let dispose = tokio::spawn(async move { v2.dispose().await });
        tokio::task::yield_now().await;
        assert!(!dispose.is_finished());
        gate.release.notify_one();
        if cause == "abort" {
            assert!(dispose.await.unwrap().is_err());
            assert_eq!(v.cleanup_failures()[0].message, "late request failure");
        } else {
            dispose.await.unwrap().unwrap();
        }
    }
}
#[tokio::test]
async fn publication_reentry() {
    for op in ["close", "update", "dispose"] {
        let (cb, v, ui) = fixture();
        let h = ui.present(doc(1), opts(handler())).await.unwrap();
        let inner = v.clone();
        let handle = h.clone();
        *cb.publisher.lock().unwrap() = Some(Arc::new(move |update| {
            let inner = inner.clone();
            let handle = handle.clone();
            Box::pin(async move {
                if update["revision"] == 2 {
                    let r = match op {
                        "close" => handle.close().await,
                        "update" => handle.update(doc(3)).await,
                        _ => inner.dispose().await.map_err(|e| e.message),
                    };
                    r.map_err(|e| Error::new("unavailable", e))
                } else {
                    Ok(())
                }
            })
        }));
        assert!(
            h.update(doc(2))
                .await
                .unwrap_err()
                .contains("cannot reenter")
        );
        *cb.publisher.lock().unwrap() = None;
        v.dispose().await.unwrap()
    }
}
#[tokio::test]
async fn pending_publication_and_cleanup_failure() {
    let (cb, v, ui) = fixture();
    let gate = Arc::new(Gate::default());
    let g = gate.clone();
    *cb.publisher.lock().unwrap() = Some(Arc::new(move |u| {
        let g = g.clone();
        Box::pin(async move {
            if u["kind"] == "document" {
                g.block(CancellationToken::new()).await
            }
            if u["remove"] == true && u["id"].as_str().unwrap().contains(":element:") {
                return Err(Error::new("unavailable", "remove failed"));
            }
            Ok(())
        })
    }));
    ui.status(typed(&REF["status"])).await.unwrap();
    let present = tokio::spawn(async move { ui.present(doc(1), opts(handler())).await });
    gate.entered.notified().await;
    let id = id(&cb);
    v.create_extension_ui("extension").unwrap();
    let dispose = tokio::spawn(async move { v.dispose().await });
    tokio::task::yield_now().await;
    assert!(!dispose.is_finished());
    assert!(
        !cb.updates
            .lock()
            .unwrap()
            .iter()
            .any(|u| u["remove"] == true && u["id"] == id)
    );
    gate.release.notify_one();
    assert!(present.await.unwrap().is_err());
    assert!(dispose.await.unwrap().is_err());
    assert_eq!(
        cb.updates
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u["remove"] == true)
            .count(),
        2
    );
}

struct PublishingCallbacks {
    calls: AtomicUsize,
    response: Mutex<Option<tokio::sync::oneshot::Receiver<UiRequestResult>>>,
    signal: Mutex<Option<CancellationToken>>,
}
#[async_trait]
impl UiCallbacks for PublishingCallbacks {
    fn can_request(&self, _: &UiForm, _: Audience) -> bool {
        true
    }
    async fn publish(&self, _: Value) -> Result<()> {
        Ok(())
    }
    async fn request(&self, form: UiForm, options: VocabularyRequest) -> Result<UiRequestResult> {
        self.start_request(form, options).await?.await
    }
    async fn start_request(
        &self,
        _: UiForm,
        options: VocabularyRequest,
    ) -> Result<BoxFuture<'static, Result<UiRequestResult>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.signal.lock().unwrap() = Some(options.signal);
        let response = self.response.lock().unwrap().take().unwrap();
        Ok(Box::pin(async move {
            response
                .await
                .map_err(|_| Error::new("unavailable", "answer sender dropped"))
        }))
    }
}
fn publishing_fixture() -> (
    Arc<PublishingCallbacks>,
    UiVocabulary,
    Arc<dyn ExtensionUi>,
    tokio::sync::oneshot::Sender<UiRequestResult>,
) {
    let (send, receive) = tokio::sync::oneshot::channel();
    let callbacks = Arc::new(PublishingCallbacks {
        calls: AtomicUsize::new(0),
        response: Mutex::new(Some(receive)),
        signal: Mutex::default(),
    });
    let vocabulary = UiVocabulary::new(callbacks.clone());
    let ui = vocabulary.create_extension_ui("extension").unwrap();
    (callbacks, vocabulary, ui, send)
}
#[tokio::test]
async fn started_request_returns_after_publication_before_answer_and_validates_answer() {
    for index in [0, 8, 17, 19, 20] {
        let case = &REF["requests"][index];
        let (callbacks, vocabulary, ui, send) = publishing_fixture();
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            ui.start_request(typed(&case["form"]), RequestOptions::default()),
        )
        .await
        .expect("start_request waited for the answer")
        .unwrap();
        assert_eq!(callbacks.calls.load(Ordering::SeqCst), 1);
        send.send(typed(&case["response"])).unwrap();
        match answer.await {
            Ok(result) => assert_eq!(json!(result), case["result"]),
            Err(error) => assert_eq!(error, case["error"].as_str().unwrap()),
        }
        vocabulary.dispose().await.unwrap();
    }
}
#[tokio::test]
async fn started_request_cancellation_keeps_callback_tracked_until_it_finishes() {
    for cause in ["abort", "restart", "timeout"] {
        let (callbacks, vocabulary, ui, send) = publishing_fixture();
        let signal = CancellationToken::new();
        let answer = ui
            .start_request(
                typed(&REF["form"]),
                RequestOptions {
                    signal: Some(signal.clone()),
                    timeout_ms: (cause == "timeout").then_some(1),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        match cause {
            "abort" => signal.cancel(),
            "restart" => {
                vocabulary.create_extension_ui("extension").unwrap();
            }
            _ => {}
        }
        assert_eq!(
            json!(answer.await.unwrap()),
            json!({"state":"cancelled","reason":cause})
        );
        assert!(
            callbacks
                .signal
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_cancelled()
        );
        send.send(typed(&REF["requests"][0]["response"])).unwrap();
        vocabulary.dispose().await.unwrap();
    }
}
