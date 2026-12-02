#![cfg(unix)]
mod support;
use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_ext_tasks::{TaskStore, create_task, ui::show};
use felan_extension::{Result, ui::*};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use support::Runtime;
use tokio::sync::watch;
#[derive(Clone)]
struct Client {
    current: watch::Sender<Value>,
    action: Arc<Mutex<Option<OnAction>>>,
    closes: Arc<AtomicUsize>,
    closed: Arc<tokio::sync::Notify>,
    early_detail: Arc<AtomicBool>,
}
#[async_trait]
impl ElementHandle for Client {
    async fn update(&self, element: UiActionSource) -> Result<()> {
        let e = serde_json::to_value(element).unwrap();
        assert_eq!(e["id"], self.current.borrow()["id"]);
        self.current.send_replace(e);
        Ok(())
    }
    async fn close(&self) -> Result<()> {
        self.closes.fetch_add(1, Ordering::Relaxed);
        self.closed.notify_one();
        Ok(())
    }
}
#[async_trait]
impl ExtensionUi for Client {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, _: UiStatusSeverity, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn status(&self, _: UiStatus) -> Result<()> {
        unreachable!()
    }
    async fn remove_status(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        unreachable!()
    }
    async fn present(
        &self,
        e: UiActionSource,
        o: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        *self.action.lock().unwrap() = o.on_action;
        self.current.send_replace(serde_json::to_value(e).unwrap());
        if self.early_detail.swap(false, Ordering::SeqCst) {
            self.act("detail", json!({}), Some("T-000000")).await?;
        }
        Ok(Arc::new(self.clone()))
    }
}
impl Client {
    async fn send(&self, r: Value, signal: CancellationToken) -> Result<()> {
        let cb = self.action.lock().unwrap().clone().unwrap();
        cb(
            serde_json::from_value(r).unwrap(),
            ActionContext {
                request_id: "test".into(),
                signal,
            },
        )
        .await
    }
    fn request(&self, id: &str, v: Value, item: Option<&str>) -> Value {
        let current = self.current.borrow();
        let mut r = json!({"elementId":current["id"],"revision":current["revision"],"actionId":id,"outcome":if id=="close"{"cancel"}else{"submit"},"values":v});
        if let Some(item) = item {
            r["itemId"] = json!(item)
        }
        r
    }
    async fn act(&self, id: &str, v: Value, item: Option<&str>) -> Result<()> {
        self.send(self.request(id, v, item), CancellationToken::new())
            .await
    }
    fn element(&self) -> Value {
        self.current.borrow().clone()
    }
}
struct Harness {
    rt: Arc<Runtime>,
    store: Arc<TaskStore>,
    client: Client,
    lifetime: CancellationToken,
    work: tokio::task::JoinHandle<Result<()>>,
}
impl Harness {
    async fn new() -> Self {
        Self::start(false).await
    }
    async fn start(early_detail: bool) -> Self {
        let rt = Runtime::new();
        let store = Arc::new(TaskStore::new(rt.clone()));
        let state = &felan_json::parse(include_str!("publication.json")).unwrap()["state"];
        std::fs::create_dir(rt.dir.path().join("tasks")).unwrap();
        std::fs::write(&store.state_path, felan_json::to_string(state)).unwrap();
        let (current, mut seen) = watch::channel(Value::Null);
        let client = Client {
            current,
            action: Default::default(),
            closes: Default::default(),
            closed: Default::default(),
            early_detail: Arc::new(early_detail.into()),
        };
        let lifetime = CancellationToken::new();
        let work = tokio::spawn({
            let store = store.clone();
            let client = client.clone();
            let token = lifetime.clone();
            async move { show(&client, &store, "tasks-1".into(), "session", &token, true).await }
        });
        seen.changed().await.unwrap();
        Self {
            rt,
            store,
            client,
            lifetime,
            work,
        }
    }
}
#[tokio::test]
async fn validation_mutation_dependency_and_ownership() {
    let h = Harness::new().await;
    let c = &h.client;
    for row in felan_json::parse(include_str!("invalid-actions.json"))
        .unwrap()
        .as_array()
        .unwrap()
    {
        assert_eq!(
            c.send(row["request"].clone(), CancellationToken::new())
                .await
                .unwrap_err(),
            row["error"]
        )
    }
    let before = h.store.snapshot().await.unwrap();
    c.act(
        "create",
        json!({"title":"Blocked follow-up","blockedBy":"T-000000","priority":1}),
        None,
    )
    .await
    .unwrap();
    let id = c.element()["data"]["taskId"].as_str().unwrap().to_string();
    let err = c
        .act("update", json!({"status":"in_progress"}), None)
        .await
        .unwrap_err();
    assert!(err.contains("waiting on T-000000"));
    c.act(
        "update",
        json!({"status":"in_progress","removeBlockedBy":"T-000000","notes":"Owned work"}),
        None,
    )
    .await
    .unwrap();
    assert!(
        c.act("update", json!({"status":"completed"}), None)
            .await
            .is_err()
    );
    c.act(
        "update",
        json!({"status":"completed","result":"Checked acceptance criteria"}),
        None,
    )
    .await
    .unwrap();
    let t = h.store.get(&id).await.unwrap().1;
    assert_eq!(t["result"], "Checked acceptance criteria");
    assert!(t.get("ownerSessionId").is_none());
    assert_eq!(
        h.store.snapshot().await.unwrap().revision(),
        before.revision() + 3.
    );
    c.act("back", json!({}), None).await.unwrap();
    let mut seen = c.current.subscribe();
    h.store
        .update(
            &json!({"taskId":"T-000000","status":"in_progress"}),
            "other",
        )
        .await
        .unwrap();
    seen.changed().await.unwrap();
    c.act("detail", json!({}), Some("T-000000")).await.unwrap();
    assert!(
        c.act("update", json!({"notes":"Do not steal ownership"}), None)
            .await
            .unwrap_err()
            .contains("not_owner")
    );
    c.act(
        "update",
        json!({"status":"in_progress","force":true,"notes":"Recover stale claim"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        h.store.get("T-000000").await.unwrap().1["ownerSessionId"],
        "session"
    );
    c.act("close", json!({}), None).await.unwrap();
    h.work.await.unwrap().unwrap();
    assert_eq!(c.closes.load(Ordering::Relaxed), 4);
}
#[tokio::test]
async fn subscribed_refresh_and_unannounced_revision() {
    let h = Harness::new().await;
    let c = &h.client;
    let mut seen = c.current.subscribe();
    let old = c.request("create", json!({"title":"Stale"}), None);
    h.store
        .update(
            &json!({"taskId":"T-000002","addBlockedBy":["T-000001"]}),
            "session",
        )
        .await
        .unwrap();
    seen.changed().await.unwrap();
    assert!(
        c.send(old, CancellationToken::new())
            .await
            .unwrap_err()
            .contains("Stale")
    );
    for id in ["T-000001", "T-000000"] {
        for status in ["in_progress", "completed"] {
            let mut input = json!({"taskId":id,"status":status});
            if status == "completed" {
                input["result"] = json!("Verified")
            }
            h.store.update(&input, "session").await.unwrap();
            seen.changed().await.unwrap()
        }
        c.act("filter", json!({"filter":"all","search":"Task 2"}), None)
            .await
            .unwrap();
        seen.borrow_and_update();
        let e = c.element();
        let row = e["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == "T-000002")
            .unwrap();
        assert_eq!(row["values"]["blockedBy"], "T-000000, T-000001");
        assert_eq!(
            row["values"]["waitingOn"],
            if id == "T-000001" { "T-000000" } else { "" }
        );
    }
    let s = h.store.snapshot().await.unwrap();
    let (next, _) = create_task(&s, &json!({"title":"External task"}), "T-FFFFFF", "2026").unwrap();
    std::fs::write(&h.store.state_path, felan_json::to_string(&next.json())).unwrap();
    assert!(
        c.act("create", json!({"title":"Stale create"}), None)
            .await
            .unwrap_err()
            .contains("Task state changed")
    );
    assert_eq!(
        h.store.snapshot().await.unwrap().revision(),
        next.revision()
    );
    c.act("close", json!({}), None).await.unwrap();
    h.work.await.unwrap().unwrap();
}
#[tokio::test]
async fn cancellation_before_and_after_dispatch() {
    let h = Harness::new().await;
    let c = &h.client;
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let before = h.store.snapshot().await.unwrap().revision();
    assert!(
        c.send(
            c.request("create", json!({"title":"Not created"}), None),
            cancelled
        )
        .await
        .is_err()
    );
    assert_eq!(h.store.snapshot().await.unwrap().revision(), before);
    h.rt.pause_write.store(true, Ordering::SeqCst);
    let req = c.request("create", json!({"title":"Committed work"}), None);
    let mutation = tokio::spawn({
        let c = c.clone();
        async move { c.send(req, CancellationToken::new()).await }
    });
    h.rt.entered.notified().await;
    h.lifetime.cancel();
    c.closed.notified().await;
    assert!(!h.work.is_finished());
    h.rt.resume.notify_one();
    mutation.await.unwrap().unwrap();
    h.work.await.unwrap().unwrap();
    assert_eq!(h.store.snapshot().await.unwrap().revision(), before + 1.);
    assert_eq!(c.closes.load(Ordering::Relaxed), 1);
    assert!(
        c.act("create", json!({"title":"Closed"}), None)
            .await
            .unwrap_err()
            .contains("closed")
    );
}

#[tokio::test]
async fn action_before_initial_present_returns() {
    let h = Harness::start(true).await;
    let mut seen = h.client.current.subscribe();
    seen.wait_for(|v| v["kind"] == "document").await.unwrap();
    assert_eq!(h.client.element()["data"]["taskId"], "T-000000");
    h.client.act("close", json!({}), None).await.unwrap();
    h.work.await.unwrap().unwrap();
    assert_eq!(h.client.closes.load(Ordering::Relaxed), 2);
}
