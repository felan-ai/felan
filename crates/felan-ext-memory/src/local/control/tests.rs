use super::*;
use crate::{
    checkpoint::create_session_checkpoint,
    local::coordinator::{AttachmentOptions, CoordinatorOptions, LocalMemoryCoordinator},
};
use async_trait::async_trait;
use felan_extension::{
    services::{
        Checkpoint, HistoryInfo, HistoryPage, HistoryScope, Page, PageOptions, Revision,
        SessionRef, SessionResult,
    },
    ui::{Audience, ElementHandle, PresentOptions, RequestOptions, UiForm, UiRequestResult},
};
use felan_protocol::UiActionSource;
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions, PathAccess};
use serde_json::{Value, json};

#[tokio::test]
async fn control_clears_footer_before_joining_the_old_view() {
    let data = felan_json::parse(include_str!("../../../tests/control.json")).unwrap();
    let expected = data["cases"]["pending-view-shutdown"].as_array().unwrap();
    let temporary = tempfile::tempdir_in("/tmp").unwrap();
    let cwd = temporary.path().canonicalize().unwrap();
    let agent_dir = cwd.join("agent");
    let mut options = HostAgentRuntimeOptions::new(cwd.join("sessions"), &agent_dir);
    options.path_access = PathAccess::Host;
    options.agent_dir = Some(agent_dir.clone());
    let runtime = Arc::new(HostAgentRuntime::new(&cwd, options).unwrap());
    let mut options = CoordinatorOptions::new(agent_dir.clone());
    options.recover = false;
    let coordinator = LocalMemoryCoordinator::new(options).unwrap();
    let probe = Arc::new(ViewProbe::default());
    let attachment = coordinator
        .attach(AttachmentOptions {
            runtime: runtime.clone(),
            sessions: probe.clone(),
            workers: None,
            models: None,
            worker_factory: None,
            persistent: false,
            scheduling: true,
            unavailable_reason: None,
            selected_model: None,
            scoped_models: None,
        })
        .unwrap();
    let checkpoint = |id| {
        create_session_checkpoint(
            id,
            Some(id),
            Some("entry"),
            data["entries"].as_array().unwrap(),
        )
        .unwrap()
    };
    attachment
        .record_checkpoint(&cwd, checkpoint("one"))
        .await
        .unwrap();
    let control = Arc::new(Control {
        coordinator: attachment.clone(),
        ui: probe.clone(),
        runtime,
        sessions: probe.clone(),
        agent_dir,
        publishing: AsyncMutex::default(),
        state: Mutex::default(),
    });
    control.start("old", &cwd).await;
    let history = lock(&control.state)
        .active
        .as_ref()
        .unwrap()
        .history
        .clone();
    let view = history.show_history(cwd.clone(), cwd.join("sessions"), "status fixture");
    tokio::pin!(view);
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        tokio::select! {
            _ = probe.presented.cancelled() => (),
            result = &mut view => panic!("View did not stay open: {result:?}"),
        }
        let shutdown = control.shutdown("old", &cwd);
        tokio::pin!(shutdown);
        assert!(futures::poll!(&mut shutdown).is_pending());
        assert!(futures::poll!(&mut view).is_pending());
        assert!(probe.closing.is_cancelled());
        assert_eq!(&*lock(&probe.events), &expected[..2]);

        attachment
            .record_checkpoint(&cwd, checkpoint("two"))
            .await
            .unwrap();
        control.start("replacement", &cwd).await;
        probe.release.cancel();
        view.await.unwrap();
        shutdown.await;
        control.shutdown("replacement", &cwd).await;
    })
    .await
    .expect("Memory view shutdown did not finish in 30 seconds");
    assert_eq!(&*lock(&probe.events), expected);
    attachment.detach().await.unwrap();
}

#[derive(Default)]
struct ViewProbe {
    events: Mutex<Vec<Value>>,
    presented: CancellationToken,
    closing: CancellationToken,
    release: CancellationToken,
}

#[async_trait]
impl ExtensionUi for ViewProbe {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, severity: UiStatusSeverity, text: &str) -> Result<()> {
        lock(&self.events).push(json!(["notify", severity, text]));
        Ok(())
    }
    async fn status(&self, item: UiStatus) -> Result<()> {
        lock(&self.events).push(json!(["status", item.fallback]));
        Ok(())
    }
    async fn remove_status(&self, id: &str) -> Result<()> {
        lock(&self.events).push(json!(["remove", id]));
        Ok(())
    }
    async fn request(&self, _: UiForm, _: RequestOptions) -> Result<UiRequestResult> {
        panic!("unexpected form")
    }
    async fn present(
        &self,
        _: UiActionSource,
        options: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        self.presented.cancel();
        Ok(Arc::new(HeldView {
            options,
            closing: self.closing.clone(),
            release: self.release.clone(),
        }))
    }
}

struct HeldView {
    options: PresentOptions,
    closing: CancellationToken,
    release: CancellationToken,
}

#[async_trait]
impl ElementHandle for HeldView {
    async fn update(&self, _: UiActionSource) -> Result<()> {
        panic!("unexpected view update")
    }
    async fn close(&self) -> Result<()> {
        assert!(self.options.signal.as_ref().unwrap().is_cancelled());
        self.closing.cancel();
        self.release.cancelled().await;
        Ok(())
    }
}

#[async_trait]
impl SessionsHistory for ViewProbe {
    fn current(&self) -> SessionRef {
        panic!("unexpected session lookup")
    }
    async fn list(&self, _: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        panic!("unexpected history listing")
    }
    async fn history(
        &self,
        _: &str,
        _: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        panic!("unexpected history read")
    }
    async fn checkpoint(
        &self,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        panic!("unexpected checkpoint lookup")
    }
}
