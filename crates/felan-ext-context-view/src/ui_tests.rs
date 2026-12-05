use super::*;
use async_trait::async_trait;
use felan_extension::ui::*;
use std::sync::Mutex;
use tokio::sync::oneshot;

struct Fake {
    calls: Arc<Mutex<Vec<&'static str>>>,
    present: Mutex<Option<oneshot::Sender<(Value, PresentOptions)>>>,
    release: CancellationToken,
    closing: CancellationToken,
    finish: CancellationToken,
    fail: bool,
}
struct Handle {
    calls: Arc<Mutex<Vec<&'static str>>>,
    closing: CancellationToken,
    finish: CancellationToken,
    fail: bool,
}
#[async_trait]
impl ElementHandle for Handle {
    async fn update(&self, _: UiActionSource) -> Result<()> {
        unreachable!()
    }
    async fn close(&self) -> Result<()> {
        self.calls.lock().unwrap().push("close");
        self.closing.cancel();
        self.finish.cancelled().await;
        if self.fail {
            Err("close failed".into())
        } else {
            Ok(())
        }
    }
}
#[async_trait]
impl ExtensionUi for Fake {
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
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        unreachable!()
    }
    async fn present_wire(&self, v: Value, o: PresentOptions) -> Result<Arc<dyn ElementHandle>> {
        self.calls.lock().unwrap().push("present");
        serde_json::from_value::<UiActionSource>(v.clone()).unwrap();
        assert!(o.signal.is_some());
        self.present
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send((v, o))
            .ok()
            .unwrap();
        self.release.cancelled().await;
        Ok(Arc::new(Handle {
            calls: self.calls.clone(),
            closing: self.closing.clone(),
            finish: self.finish.clone(),
            fail: self.fail,
        }))
    }
}
#[tokio::test]
async fn original_documents_actions_and_lifetime() {
    let fixture = felan_json::parse(include_str!("../tests/ui.json")).unwrap();
    for row in fixture["rows"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let mut report = fixture["base"].clone();
        for (k, v) in row["patch"].as_object().unwrap() {
            report[k] = v.clone()
        }
        if name == "oversized" {
            report["modelLabel"] = json!("x".repeat(256 * 1024))
        }
        let (tx, rx) = oneshot::channel();
        let ui = Arc::new(Fake {
            calls: Default::default(),
            present: Mutex::new(Some(tx)),
            release: CancellationToken::new(),
            closing: CancellationToken::new(),
            finish: CancellationToken::new(),
            fail: name == "close-error",
        });
        let signal = CancellationToken::new();
        if name == "pre-abort" {
            signal.cancel()
        };
        if name != "abort-late" {
            ui.release.cancel();
            ui.finish.cancel();
        }
        let work = {
            let ui = ui.clone();
            let s = signal.clone();
            let unavailable = name == "unavailable";
            tokio::spawn(async move {
                let host: &dyn ExtensionUi = if unavailable { &UnavailableUi } else { &*ui };
                show(host, &report, 1, &s).await
            })
        };
        if row.get("doc").is_some() {
            let (doc, options) = rx.await.unwrap();
            assert_eq!(
                felan_json::to_string(&doc),
                felan_json::to_string(&row["doc"]),
                "{name}"
            );
            if name == "abort-late" {
                signal.cancel();
                ui.release.cancel();
                ui.closing.cancelled().await;
                assert!(!work.is_finished());
                ui.finish.cancel();
            } else {
                let action = options.on_action.unwrap();
                let ctx = || ActionContext {
                    request_id: "close".into(),
                    signal: signal.clone(),
                };
                let mut a = json!({"elementId":doc["id"],"revision":1,"actionId":"close","outcome":"cancel","values":{}});
                if name == "stale" {
                    for (k, v) in [
                        ("elementId", json!("wrong")),
                        ("revision", json!(2)),
                        ("actionId", json!("other")),
                        ("outcome", json!("submit")),
                        ("values", json!({"a":true})),
                        ("itemId", json!("x")),
                    ] {
                        let mut bad = a.clone();
                        bad[k] = v;
                        assert_eq!(
                            action(serde_json::from_value(bad).unwrap(), ctx())
                                .await
                                .unwrap_err(),
                            row["actionError"]
                        );
                    }
                }
                action(serde_json::from_value(a.take()).unwrap(), ctx())
                    .await
                    .unwrap();
            }
        }
        assert_eq!(json!(work.await.unwrap().err()), row["error"], "{name}");
        assert_eq!(json!(*ui.calls.lock().unwrap()), row["calls"], "{name}");
    }
}
