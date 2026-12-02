use super::*;
use async_trait::async_trait;
use felan_extension::{
    Binding, Extension, HostActions, LoggerOptions, MessageOptions, RegisteredTool, Runner,
    config::{ConfigDefinition, ConfigOverride},
    create_logger,
    hooks::*,
    session::{CommandInfo, ContextUsage, ScopedModel, SessionAccess, UserMessage},
    ui::{ContextUi, Dialog, DialogAnswer, RequestOptions},
};
use felan_models::Model;
use felan_runtime::{
    Classifier, ClassifierEvaluation, ClassifierQuestions, HostAgentRuntime,
    HostAgentRuntimeOptions,
};
use felan_session::{SystemSources, Transcript};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
};
use tokio::sync::oneshot;

const START_MS: u64 = 1_767_225_600_000;

struct Probe {
    clock: Arc<AtomicU64>,
    takes: Arc<Mutex<Vec<bool>>>,
}

#[async_trait]
impl Extension for Probe {
    fn name(&self) -> &str {
        "expiry-probe"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(crate::config::definition())
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let clock = Arc::clone(&self.clock);
        let expiry = register_with_clock(init, move || clock.load(Ordering::Relaxed) as f64)?;
        let takes = Arc::clone(&self.takes);
        init.api
            .registration
            .on::<SessionBeforeCompact>(move |_, _| {
                takes.lock().unwrap().push(expiry.take_trigger());
                Box::pin(async { Ok(None) })
            })?;
        Ok(())
    }
}

struct EligibilityClassifier;
#[async_trait]
impl Classifier for EligibilityClassifier {
    async fn classify(
        &self,
        _: &Value,
        _: &ClassifierQuestions,
        _: Option<&felan_agent::CancellationToken>,
    ) -> felan_runtime::Result<ClassifierEvaluation> {
        unreachable!("eligibility must not call classifier")
    }
}

struct Actions(ExtensionContext);
#[async_trait]
impl HostActions for Actions {
    fn context(&self) -> ExtensionContext {
        self.0.clone()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}

struct FakeSession {
    cwd: PathBuf,
    transcript: Mutex<Transcript>,
    settings: Mutex<Value>,
    attempts: Mutex<VecDeque<oneshot::Sender<Result<Compaction>>>>,
    notifications: Mutex<Vec<Value>>,
    starts: AtomicUsize,
}

#[async_trait]
impl ContextUi for FakeSession {
    fn present(&self, change: PresentationChange<'_>) -> Result<()> {
        let PresentationChange::Notify(level, message) = change else {
            unreachable!()
        };
        self.notifications
            .lock()
            .unwrap()
            .push(json!([message, level]));
        Ok(())
    }
    fn tools_expanded(&self) -> Result<bool> {
        unreachable!()
    }
    async fn dialog(&self, _: Dialog, _: RequestOptions) -> Result<Option<DialogAnswer>> {
        unreachable!()
    }
}

#[async_trait]
impl SessionAccess for FakeSession {
    fn visit_transcript(&self, read: &mut (dyn FnMut(&Transcript) + Send)) -> Result<()> {
        read(&self.transcript.lock().unwrap());
        Ok(())
    }
    fn scoped_models(&self) -> Result<Vec<ScopedModel>> {
        if self.settings.lock().unwrap()["eligible"] == false {
            Err("model unavailable".into())
        } else {
            Ok(vec![])
        }
    }
    fn all_tools(&self) -> Result<Vec<RegisteredTool>> {
        unreachable!()
    }
    fn commands(&self) -> Result<Vec<CommandInfo>> {
        unreachable!()
    }
    fn settings(&self) -> Result<Value> {
        Ok(json!({"compaction":{"enabled":self.settings.lock().unwrap()["auto"]}}))
    }
    fn system_prompt_options(&self) -> Result<PromptOptions> {
        unreachable!()
    }
    fn context_usage(&self) -> Result<Option<ContextUsage>> {
        Ok(Some(ContextUsage {
            context_window: 100_000.,
            tokens: self.settings.lock().unwrap()["tokens"].as_f64(),
            percent: None,
        }))
    }
    fn is_idle(&self) -> Result<bool> {
        Ok(self.settings.lock().unwrap()["idle"] == true)
    }
    fn has_pending_messages(&self) -> Result<bool> {
        Ok(self.settings.lock().unwrap()["pending"] == true)
    }
    async fn wait_for_idle(&self) -> Result<()> {
        unreachable!()
    }
    async fn send_user_message(&self, _: UserMessage) -> Result<()> {
        unreachable!()
    }
    fn append_entry(&self, _: &str, _: Option<Value>) -> Result<()> {
        unreachable!()
    }
    async fn set_session_name(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    fn set_label(&self, _: &str, _: Option<&str>) -> Result<()> {
        unreachable!()
    }
    async fn compact(&self, instructions: Option<&str>) -> Result<Compaction> {
        assert_eq!(instructions, None);
        self.starts.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.attempts.lock().unwrap().push_back(sender);
        receiver.await.map_err(|e| e.to_string())?
    }
}

fn transcript(cwd: &Path, entries: &Value) -> Transcript {
    Transcript::in_memory_with(
        cwd,
        Default::default(),
        entries.as_array().unwrap().clone(),
        Box::new(SystemSources),
    )
    .unwrap()
}

fn compacted() -> Compaction {
    Compaction {
        summary: "shorter".into(),
        first_kept_entry_id: "reply".into(),
        tokens_before: 30_000.,
        estimated_tokens_after: None,
        details: None,
        usage: None,
    }
}

fn before_compact() -> SessionBeforeCompact {
    SessionBeforeCompact {
        preparation: CompactionPreparation {
            first_kept_entry_id: "reply".into(),
            messages_to_summarize: Vec::new(),
            turn_prefix_messages: Vec::new(),
            is_split_turn: false,
            tokens_before: 30_000.,
            previous_summary: None,
            file_ops: Default::default(),
            settings: CompactionSettings {
                enabled: true,
                reserve_tokens: 0.,
                keep_recent_tokens: 0.,
            },
        },
        branch_entries: Vec::new(),
        custom_instructions: None,
        reason: CompactReason::Manual,
        will_retry: false,
        signal: felan_agent::CancellationToken::new(),
    }
}

async fn emit(name: &str, runner: &Runner, ctx: &ExtensionContext) {
    match name {
        "session_start" => {
            runner
                .notify(
                    &mut SessionStart {
                        reason: StartReason::Startup,
                        previous_session_file: None,
                    },
                    ctx,
                )
                .await
        }
        "agent_settled" => {
            runner
                .notify(&mut AgentSettled { aborted: false }, ctx)
                .await
        }
        "session_tree" => {
            runner
                .notify(
                    &mut SessionTree {
                        new_leaf_id: None,
                        old_leaf_id: None,
                        summary_entry: None,
                        from_extension: None,
                    },
                    ctx,
                )
                .await
        }
        "model_select" => {
            runner
                .notify(
                    &mut ModelSelect {
                        model: ctx.model.clone().unwrap(),
                        previous_model: None,
                        source: ModelSelectSource::Set,
                    },
                    ctx,
                )
                .await
        }
        "agent_start" => runner.notify(&mut AgentStart {}, ctx).await,
        "session_compact" => {
            runner
                .notify(
                    &mut SessionCompact {
                        compaction_entry: json!({}),
                        from_extension: false,
                        reason: CompactReason::Manual,
                        will_retry: false,
                    },
                    ctx,
                )
                .await
        }
        "session_shutdown" => {
            runner
                .notify(
                    &mut SessionShutdown {
                        reason: ShutdownReason::Quit,
                        target_session_file: None,
                    },
                    ctx,
                )
                .await
        }
        "session_before_switch" => {
            runner
                .session_before(
                    &mut SessionBeforeSwitch {
                        reason: SwitchReason::New,
                        target_session_file: None,
                    },
                    ctx,
                )
                .await;
        }
        "session_before_fork" => {
            runner
                .session_before(
                    &mut SessionBeforeFork {
                        entry_id: "reply".into(),
                        position: ForkPosition::At,
                    },
                    ctx,
                )
                .await;
        }
        _ => unreachable!("unrecognized hook {name}"),
    }
}

#[tokio::test(start_paused = true)]
async fn expiry_hooks_match_typescript() {
    let records = felan_json::parse(include_str!("../expiry_cases.json")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for case in records.as_array().unwrap() {
        let name = &case["name"];
        let session = Arc::new(FakeSession {
            cwd: dir.path().to_owned(),
            transcript: Mutex::new(transcript(dir.path(), &case["initial"])),
            settings: Mutex::new(json!({"auto":true,"idle":true,"pending":false,"tokens":30_000})),
            attempts: Mutex::default(),
            notifications: Mutex::default(),
            starts: AtomicUsize::new(0),
        });
        let ctx = ExtensionContext {
            session_id: "session-1".into(),
            session_access: Some(session.clone()),
            ui: Some(session.clone()),
            model: serde_json::from_value(case["model"].clone()).unwrap(),
            ..Default::default()
        };
        let logs = Arc::new(Mutex::new(Vec::new()));
        let clock = Arc::new(AtomicU64::new(
            START_MS + case["initialTime"].as_u64().unwrap_or_default(),
        ));
        let takes = Arc::new(Mutex::new(Vec::new()));
        let mut options =
            HostAgentRuntimeOptions::new(dir.path().join("session"), dir.path().join("agent"));
        if case["eligible"] != false {
            options.classifier = Some(Arc::new(EligibilityClassifier));
        }
        options.logger = Some(create_logger(LoggerOptions {
            level: LoggerLevel::Debug,
            destination: Some(Arc::new({
                let logs = logs.clone();
                move |record| {
                    logs.lock().unwrap().push(
                        json!({"level":record.level,"fields":record.fields,"message":record.msg}),
                    );
                    Ok(())
                }
            })),
            ..Default::default()
        }));
        let runtime = Arc::new(HostAgentRuntime::new(dir.path(), options).unwrap());
        let config = ConfigOverride {
            extension_id: "sessionCompaction".into(), source: "expiry replay".into(),
            values: json!({"minContextTokens":30_000, "method":"classifier", "model":"low", "compactBeforeCacheExpiry":case["enabled"].as_bool().unwrap_or(true)}).as_object().unwrap().clone(),
        };
        let mut runner = Runner::new(|err| panic!("{}: {}", err.event, err.error));
        runner
            .load(
                &Probe {
                    clock: clock.clone(),
                    takes: takes.clone(),
                },
                &[config],
                Binding::new(runtime, Arc::new(Actions(ctx.clone()))),
            )
            .await
            .unwrap();

        for step in case["steps"].as_array().unwrap() {
            if let Some(event) = step["event"].as_str() {
                emit(event, &runner, &ctx).await;
            }
            if let Some(patch) = step["patch"].as_object() {
                session
                    .settings
                    .lock()
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .extend(patch.clone());
            }
            if step["entries"].is_array() {
                *session.transcript.lock().unwrap() = transcript(&session.cwd, &step["entries"]);
            }
            if let Some(jump) = step["jump"].as_u64() {
                clock.fetch_add(jump, Ordering::Relaxed);
            }
            if step["take"] == true {
                runner.session_before(&mut before_compact(), &ctx).await;
            }
            if let Some(outcome) = step["finish"].as_str() {
                let sender = session
                    .attempts
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| panic!("no active attempt in {name}"));
                let result = if outcome == "success" {
                    Ok(compacted())
                } else {
                    Err(outcome.into())
                };
                assert!(sender.send(result).is_ok(), "{name}");
                tokio::task::yield_now().await;
            }
            if let Some(delta) = step["tick"].as_u64() {
                clock.fetch_add(delta, Ordering::Relaxed);
                tokio::time::advance(Duration::from_millis(delta)).await;
                tokio::task::yield_now().await;
            }
        }
        let replay = json!({ "logs":*logs.lock().unwrap(), "notifications":*session.notifications.lock().unwrap(),
            "starts":session.starts.load(Ordering::Relaxed), "takes":*takes.lock().unwrap() });
        assert_eq!(
            felan_json::to_string(&replay),
            felan_json::to_string(&case["expected"]),
            "{name}"
        );
        emit("session_shutdown", &runner, &ctx).await;
        session.attempts.lock().unwrap().clear();
        tokio::task::yield_now().await;
    }
}
