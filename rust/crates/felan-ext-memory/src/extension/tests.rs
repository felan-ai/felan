use super::*;
use crate::local::ui::open_directory;
use std::sync::atomic::{AtomicBool, Ordering};

use felan_extension::{
    Binding, Runner,
    hooks::Context,
    ui::{Audience, ElementHandle, PresentOptions, RequestOptions, UiForm, UiRequestResult},
};
use felan_models::Model;
use felan_protocol::UiActionSource;
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use serde_json::{Value, json};
use tokio::sync::Notify;

#[tokio::test]
async fn prompt_and_registration_match_typescript() {
    let fixture = felan_json::parse(include_str!("../../tests/lifecycle.json")).unwrap();
    for test in fixture["lifecycle"].as_array().unwrap() {
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let runtime = Arc::new(
            HostAgentRuntime::new(
                directory.path(),
                HostAgentRuntimeOptions::new(
                    directory.path().join("session"),
                    directory.path().join("agent"),
                ),
            )
            .unwrap(),
        );
        let probe = Arc::new(Probe {
            test: test.clone(),
            calls: Mutex::default(),
            visible: AtomicBool::new(false),
            fail_checkpoint: AtomicBool::new(test["name"] == "concurrent"),
            resolve_read: Notify::new(),
        });
        let role: MemoryRole = serde_json::from_value(test["role"].clone()).unwrap();
        let mut runner = Runner::new(|err| panic!("{err:?}"));
        let mut binding = Binding::new(runtime, probe.clone());
        binding.ui = probe.clone();
        runner
            .load(
                &MemoryExtension::with_host(role, probe.clone(), "Project"),
                &[],
                binding,
            )
            .await
            .unwrap();
        assert_eq!(
            json!(
                runner
                    .capabilities()
                    .iter()
                    .map(|c| json!({"id":c.id,"instructions":c.instructions}))
                    .collect::<Vec<_>>()
            ),
            test["capabilities"]
        );
        assert!(runner.commands().is_empty());
        assert!(!runner.has_handlers::<Context>());
        assert!(runner.tools().is_empty());
        assert_eq!(test["tools"], json!([]));
        assert!(
            runner.has_handlers::<SessionStart>()
                && runner.has_handlers::<SessionTree>()
                && runner.has_handlers::<SessionCompact>()
        );
        assert_eq!(
            runner.has_handlers::<AgentSettled>(),
            role == MemoryRole::Root
        );
        let ctx = MemoryContext {
            host: probe.clone(),
            actions: probe.clone(),
            ui: probe.clone(),
            label: "Project".into(),
            inflight: Mutex::new(None),
        };
        let visible = || Ok(probe.visible.load(Ordering::SeqCst));
        let checkpoint: SessionCheckpoint =
            serde_json::from_value(test["checkpoint"].clone()).unwrap();
        match test["name"].as_str().unwrap() {
            "concurrent" => {
                let a = ctx.ensure(visible);
                let b = ctx.ensure(visible);
                tokio::pin!(a, b);
                assert!(futures::poll!(&mut a).is_pending());
                assert!(futures::poll!(&mut b).is_pending());
                probe.resolve_read.notify_one();
                tokio::join!(a, b);
            }
            "root" => {
                ctx.ensure(visible).await;
                ctx.ensure(visible).await;
                probe.visible.store(false, Ordering::SeqCst);
                ctx.ensure(visible).await;
                probe.visible.store(false, Ordering::SeqCst);
                ctx.ensure(visible).await;
            }
            _ => ctx.ensure(visible).await,
        }
        if role == MemoryRole::Root {
            ctx.record(checkpoint.clone()).await;
        }
        if test["name"] == "concurrent" {
            ctx.record(checkpoint).await;
        }
        assert_eq!(
            felan_json::to_string(&json!(*probe.calls.lock().unwrap())),
            felan_json::to_string(&test["calls"]),
            "{}",
            test["name"]
        );
    }
}

#[test]
fn package_uses_core_service_requirements() {
    let extension = MemoryExtension::default();
    assert_eq!(extension.name(), "@felan-ai/ext-memory");
    let req = extension.service_requirements();
    let keys = |keys: Vec<felan_extension::services::ServiceKey>| {
        keys.iter()
            .map(|key| key.id().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(req.required), ["felan.models", "felan.sessions"]);
    assert_eq!(
        keys(req.optional),
        ["felan.host.workers", "felan.runtime.lifetime"]
    );
}

struct Probe {
    test: Value,
    calls: Mutex<Vec<Value>>,
    visible: AtomicBool,
    fail_checkpoint: AtomicBool,
    resolve_read: Notify,
}
impl Probe {
    fn record_call(&self, call: Value) {
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl MemoryHost for Probe {
    async fn read_current(&self) -> Result<Option<MemorySnapshot>> {
        self.record_call(json!({"kind":"read"}));
        match self.test["name"].as_str().unwrap() {
            "concurrent" => {
                self.resolve_read.notified().await;
                Ok(None)
            }
            "read error" | "unavailable UI" => Err("private provider error".into()),
            _ => Ok(Some(
                serde_json::from_value(self.test["snapshot"].clone()).unwrap(),
            )),
        }
    }
    async fn record_checkpoint(&self, checkpoint: SessionCheckpoint) -> Result<()> {
        self.record_call(json!({"kind":"checkpoint","checkpoint":checkpoint}));
        if self.fail_checkpoint.swap(false, Ordering::SeqCst) {
            return Err("private write error".into());
        }
        Ok(())
    }
    async fn status(&self) -> Result<MemoryStatus> {
        panic!("unexpected status read")
    }
}

#[async_trait]
impl HostActions for Probe {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
    }
    fn send_message(&self, message: CustomMessage, options: MessageOptions) -> Result<()> {
        self.record_call(json!({"kind":"message","message":message,"options":{"triggerTurn":options.trigger_turn}}));
        self.visible.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        panic!("unexpected tool selection")
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        panic!("unexpected model selection")
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        panic!("unexpected thinking selection")
    }
}

#[async_trait]
impl ExtensionUi for Probe {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, _: UiStatusSeverity, _: &str) -> Result<()> {
        panic!("unexpected notification")
    }
    async fn status(&self, item: UiStatus) -> Result<()> {
        self.record_call(json!({"kind":"status","item":item}));
        if self.test["name"] == "unavailable UI" {
            return Err("no client".into());
        }
        Ok(())
    }
    async fn remove_status(&self, id: &str) -> Result<()> {
        self.record_call(json!({"kind":"remove","id":id}));
        Ok(())
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        panic!("unexpected request")
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        panic!("unexpected element")
    }
}

#[tokio::test]
async fn open_directory_requires_host_console() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let runtime = HostAgentRuntime::new(
        directory.path(),
        HostAgentRuntimeOptions::new(
            directory.path().join("session"),
            directory.path().join("agent"),
        ),
    )
    .unwrap();
    open_directory(
        &felan_extension::ui::UnavailableUi,
        &runtime,
        directory.path(),
        None,
    )
    .await
    .unwrap();
}
