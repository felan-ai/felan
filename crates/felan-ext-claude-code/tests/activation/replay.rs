use super::*;
use felan_extension::{Extension, Init, ui::*};
use felan_models::{AssistantMessageEventStream, CancellationToken};
use std::sync::Mutex;

#[derive(Default)]
struct Notices(Mutex<Vec<Value>>);
#[async_trait]
impl ExtensionUi for Notices {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        false
    }
    async fn notify(&self, level: UiStatusSeverity, text: &str) -> Result<()> {
        let (sdk, details) = text.split_once('\n').unwrap();
        assert!(sdk.starts_with("Claude Agent SDK: unavailable ("));
        assert!(sdk.contains("/claude-code install"));
        self.0
            .lock()
            .unwrap()
            .push(json!({"text":details,"level":level}));
        Ok(())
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
}

fn oracle() -> Value {
    felan_json::parse(include_str!("../activation.json")).unwrap()
}

#[tokio::test]
async fn original_missing_sdk_activation() {
    let oracle = oracle();
    let ext = ClaudeCodeExtension::default();
    let config = ext.config_definition().unwrap();
    assert_eq!(
        json!({"id":config.id,"title":config.title,"optional":ext.service_requirements().optional.iter().map(|k|k.id()).collect::<Vec<_>>()}),
        oracle["requirements"]
    );
    for c in oracle["missing"].as_array().unwrap() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let root = temp.path();
        let agent = root.join("agent");
        let logs = Arc::new(Mutex::new(Vec::new()));
        let observed = logs.clone();
        let mut options = HostAgentRuntimeOptions::new(root.join("session"), &agent);
        options.logger = Some(rt::create_logger(rt::LoggerOptions {
            destination: Some(Arc::new(move |log| {
                observed.lock().unwrap().push(log);
                Ok(())
            })),
            ..Default::default()
        }));
        let runtime = Arc::new(FakeNpm {
            kind: if c["kind"] == "host" {
                rt::RuntimeKind::Host
            } else {
                rt::RuntimeKind::Docker
            },
            runtime: HostAgentRuntime::new(root, options).unwrap(),
            scenario: "unexpected-command",
            calls: Default::default(),
            storage_calls: Default::default(),
        });
        let notices = Arc::new(Notices::default());
        let mut binding = Binding::new(runtime.clone(), Arc::new(Actions));
        binding.ui = notices.clone();
        let mut runner = Runner::default();
        runner.load(&ext, &[], binding).await.unwrap();
        let cmds = runner.commands();
        assert_eq!(
            json!(cmds.iter().map(|cmd| &cmd.name).collect::<Vec<_>>()),
            c["commands"]
        );
        let reg = runner.model_registry(Arc::new(ModelRegistry::load(&agent)));
        assert_eq!(
            json!(
                reg.get_all()
                    .into_iter()
                    .filter(|m| m.provider == "claude-code")
                    .collect::<Vec<_>>()
            ),
            c["providers"]
        );
        assert!(!runner.has_handlers::<hooks::SessionStart>());
        assert!(!runner.has_handlers::<hooks::SessionBeforeCompact>());
        let activation_calls = runtime.storage_calls.lock().unwrap().len();
        (cmds[0].command.handler)("status", &Default::default())
            .await
            .unwrap();
        let storage = runtime.storage_calls.lock().unwrap();
        assert!(activation_calls > 0 && storage.len() > activation_calls);
        assert!(
            storage
                .iter()
                .all(|scope| *scope == rt::StorageScope::Agent)
        );
        assert_eq!(c["requests"], json!(["agent"]));
        assert!(runtime.calls.lock().unwrap().is_empty());
        assert!(!agent.join("claude-code").exists());
        assert_eq!(json!(*notices.0.lock().unwrap()), c["notifications"]);
        let logs = logs.lock().unwrap();
        let warnings=logs.iter().filter(|log|log.level==rt::LoggerLevel::Warn).map(|log|json!({"msg":log.msg,"installHint":log.fields["reason"].as_str().unwrap().contains("/claude-code install")})).collect::<Vec<_>>();
        assert_eq!(json!(warnings), c["warnings"]);
        assert!(logs.iter().all(|log| log.level != rt::LoggerLevel::Error));
    }
}

struct ExistingProvider;
impl StreamFn for ExistingProvider {
    fn stream(
        &self,
        _: &Model,
        _: &Context,
        _: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        Err("The previous provider should not be used".into())
    }
}
#[async_trait]
impl Extension for ExistingProvider {
    fn name(&self) -> &str {
        "existing-provider"
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        init.api.registration.register_provider_config(
            "claude-code",
            felan_extension::providers::ProviderConfig {
                models: vec![],
                api_key: None,
                stream_simple: Arc::new(ExistingProvider),
            },
        )
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn original_registration_and_passive_summary_hooks() {
    if !node() {
        return;
    }
    let oracle = oracle();
    let ext = ClaudeCodeExtension::default();
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path();
    let agent = root.join("agent");
    install(&agent);
    let rt = Arc::new(
        HostAgentRuntime::new(
            root,
            HostAgentRuntimeOptions::new(root.join("session"), &agent),
        )
        .unwrap(),
    );
    let host = Arc::new(ModelRegistry::load(&agent));
    for c in oracle["registrations"].as_array().unwrap() {
        let mut runner = Runner::default();
        if c["existing"] == true {
            runner
                .load(
                    &ExistingProvider,
                    &[],
                    Binding::new(rt.clone(), Arc::new(Actions)),
                )
                .await
                .unwrap();
        }
        runner
            .load(&ext, &[], Binding::new(rt.clone(), Arc::new(Actions)))
            .await
            .unwrap();
        let reg = runner.model_registry(host.clone());
        let registered = || {
            let models = reg
                .get_all()
                .into_iter()
                .filter(|m| m.provider == "claude-code")
                .map(|m| m.id)
                .collect::<Vec<_>>();
            json!([{"name":"claude-code","models":models}])
        };
        assert_eq!(registered(), c["before"]);
        let ctx = ExtensionContext {
            session_id: "activate".into(),
            cwd: root.to_string_lossy().into(),
            ..Default::default()
        };
        let compact = runner
            .session_before(
                &mut hooks::SessionBeforeCompact {
                    preparation: hooks::CompactionPreparation {
                        first_kept_entry_id: String::new(),
                        messages_to_summarize: vec![],
                        turn_prefix_messages: vec![],
                        is_split_turn: false,
                        tokens_before: 0.,
                        previous_summary: None,
                        file_ops: Default::default(),
                        settings: hooks::CompactionSettings {
                            enabled: true,
                            reserve_tokens: 0.,
                            keep_recent_tokens: 0.,
                        },
                    },
                    branch_entries: vec![],
                    custom_instructions: None,
                    reason: hooks::CompactReason::Manual,
                    will_retry: false,
                    signal: CancellationToken::new(),
                },
                &ctx,
            )
            .await;
        let tree = runner
            .session_before(
                &mut hooks::SessionBeforeTree {
                    preparation: hooks::TreePreparation {
                        target_id: String::new(),
                        old_leaf_id: None,
                        common_ancestor_id: None,
                        entries_to_summarize: vec![],
                        user_wants_summary: true,
                        custom_instructions: None,
                        replace_instructions: None,
                        label: None,
                    },
                    signal: CancellationToken::new(),
                },
                &ctx,
            )
            .await;
        assert!(compact.is_none() && tree.is_none());
        assert_eq!(json!([Value::Null, Value::Null]), c["passive"]);
        for reason in [hooks::StartReason::New, hooks::StartReason::Resume] {
            runner
                .notify(
                    &mut hooks::SessionStart {
                        reason,
                        previous_session_file: None,
                    },
                    &ctx,
                )
                .await;
        }
        runner
            .notify(
                &mut hooks::SessionShutdown {
                    reason: hooks::ShutdownReason::Quit,
                    target_session_file: None,
                },
                &ctx,
            )
            .await;
        assert_eq!(registered(), c["after"]);
    }
}
