use super::*;
use felan_ext_memory::MemoryExtension;
use felan_extension::{
    Binding, ExtensionContext, HostActions, MessageOptions, Runner,
    hooks::{CustomMessage, SessionShutdown, SessionStart, ShutdownReason, StartReason},
    services::{
        Execution, ExecutionInput, HOST_WORKERS_SERVICE, MODELS_SERVICE, RUNTIME_LIFETIME_SERVICE,
        RuntimeLifecycle, RuntimeLifetime, SESSIONS_SERVICE, SessionsEvent, SessionsService,
    },
    ui::{
        Audience, ElementHandle, ExtensionUi, PresentOptions, RequestOptions, UiForm,
        UiRequestResult, UiStatus, UiStatusSeverity,
    },
};
use felan_protocol::UiActionSource;
use std::time::Duration;

#[tokio::test]
async fn control_commands_stay_detached_during_an_active_run() {
    let scratch = Scratch::new();
    let data = fixture();
    let case = data["journalCases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "control-active")
        .unwrap();
    let agent_dir = scratch.path.join("agent");
    let coordinator = LocalMemoryCoordinator::shared(agent_dir.clone()).unwrap();
    let hold = Arc::new(WorkerHold::default());
    let recorded = Arc::new(Mutex::new(json!({"requests":[]})));
    let model = Arc::new(ScriptedModel {
        model: serde_json::from_value(data["model"].clone()).unwrap(),
        result: recorded.clone(),
        journal_case: Some(false),
        classifier: None,
        hold: Some(hold.clone()),
    });
    let history = Arc::new(History {
        entries: case["journalEntries"].as_array().unwrap().clone(),
        ..Default::default()
    });
    let workers = Arc::new(Launcher);
    let factory = Arc::new(Factory {
        model: model.clone(),
    });
    let attachment = coordinator
        .attach(AttachmentOptions {
            runtime: scratch.runtime.clone(),
            sessions: history.clone(),
            workers: Some(workers.clone()),
            models: Some(model.clone()),
            worker_factory: Some(factory.clone()),
            persistent: false,
            scheduling: true,
            unavailable_reason: None,
            selected_model: None,
            scoped_models: None,
        })
        .unwrap();
    let ctx = ExtensionContext {
        cwd: scratch.path.to_string_lossy().into(),
        session_id: "a".into(),
        ..Default::default()
    };
    let ui = Arc::new(Probe {
        ctx: ctx.clone(),
        notifications: Mutex::default(),
        reported: CancellationToken::new(),
    });
    let mut binding = Binding::new(scratch.runtime.clone(), ui.clone());
    binding.agent_dir = agent_dir.to_string_lossy().into();
    binding.ui = ui.clone();
    binding.services.set(&SESSIONS_SERVICE, history).unwrap();
    binding.services.set(&MODELS_SERVICE, model).unwrap();
    binding
        .services
        .set(&HOST_WORKERS_SERVICE, workers)
        .unwrap();
    binding
        .services
        .set(&RUNTIME_LIFETIME_SERVICE, Arc::new(Lifetime))
        .unwrap();
    let mut runner = Runner::new(|err| panic!("{err:?}"));
    runner
        .load(&MemoryExtension::with_worker_factory(factory), &[], binding)
        .await
        .unwrap();
    runner
        .notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &ctx,
        )
        .await;
    let command = runner
        .commands()
        .into_iter()
        .find(|command| command.name == "memory")
        .unwrap()
        .command;
    let project = &scratch.path;
    attachment
        .record_checkpoint(
            project,
            serde_json::from_value(case["cursor"].clone()).unwrap(),
        )
        .await
        .unwrap();
    let running = attachment.run_now(project);
    tokio::pin!(running);
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::select! {
            _ = hold.entered.cancelled() => (),
            result = &mut running => panic!("Worker did not pause: {result:?}"),
        }
        (command.handler)("run", &ctx).await.unwrap();
        (command.handler)("disable", &ctx).await.unwrap();
        let current = attachment.status(project).await.status;
        let before = json!({"before": &*ui.notifications.lock().unwrap(), "state": current.state, "pending":current.pending_checkpoints});
        for (key, value) in before.as_object().unwrap() {
            assert_eq!(value, &case["activeControl"][key], "{key}");
        }
        hold.release.cancel();
        let status = running.await.unwrap();
        ui.reported.cancelled().await;
        let id = status.last_run_id.unwrap();
        let mut notifications = ui.notifications.lock().unwrap().clone();
        for event in &mut notifications {
            event["text"] = event["text"].as_str().unwrap().replace(&id, "<run>").into();
        }
        assert_eq!(json!(notifications), case["activeControl"]["notifications"]);
        assert_eq!(recorded.lock().unwrap()["requests"], case["requests"]);
    }).await.expect("Memory control case exceeded 30 seconds");
    runner
        .notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            &ctx,
        )
        .await;
    attachment.detach().await.unwrap();
}

struct Probe {
    ctx: ExtensionContext,
    notifications: Mutex<Vec<Value>>,
    reported: CancellationToken,
}

#[async_trait]
impl HostActions for Probe {
    fn context(&self) -> ExtensionContext {
        self.ctx.clone()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        Ok(())
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        Ok(vec![])
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        Ok(())
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        Ok(false)
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl ExtensionUi for Probe {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, severity: UiStatusSeverity, text: &str) -> Result<()> {
        self.notifications
            .lock()
            .unwrap()
            .push(json!({"text":text,"level":severity}));
        if text.starts_with("Local memory:") {
            self.reported.cancel();
        }
        Ok(())
    }
    async fn status(&self, _: UiStatus) -> Result<()> {
        Ok(())
    }
    async fn remove_status(&self, _: &str) -> Result<()> {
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
        panic!("unexpected view")
    }
}

struct Lifetime;
impl RuntimeLifetime for Lifetime {
    fn register(&self, _: Arc<dyn RuntimeLifecycle>) -> Result<Release> {
        Ok(Box::new(|| {}))
    }
}

#[async_trait]
impl SessionsService for History {
    async fn set_title_if_missing(
        &self,
        _: &str,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<bool> {
        panic!("unexpected title")
    }
    async fn create(
        &self,
        _: ExecutionInput,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        panic!("unexpected session creation")
    }
    async fn executions(&self, _: bool, _: PageOptions) -> SessionResult<Page<Execution>> {
        panic!("unexpected execution list")
    }
    async fn execution(
        &self,
        _: &str,
        _: bool,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        panic!("unexpected execution")
    }
    async fn steer(&self, _: &str, _: &str, _: Option<&CancellationToken>) -> SessionResult<()> {
        panic!("unexpected steer")
    }
    async fn cancel(
        &self,
        _: &str,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> SessionResult<()> {
        panic!("unexpected cancellation")
    }
    fn subscribe(&self, _: Arc<dyn Fn(SessionsEvent) + Send + Sync>) -> Release {
        panic!("unexpected subscription")
    }
}
