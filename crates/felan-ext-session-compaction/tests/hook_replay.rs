use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_ext_session_compaction::SessionCompactionExtension;
use felan_extension::{
    Binding, ExtensionContext, HostActions, LoadResult, MessageOptions, RegisteredTool, Result,
    Runner,
    config::ConfigOverride,
    hooks::{
        AgentSettled, CompactReply, Compaction, CompactionPreparation, CompactionSettings,
        CustomMessage, FileOperations, PromptOptions, SessionBeforeCompact,
    },
    providers::ModelProvider,
    session::{CommandInfo, ContextUsage, ScopedModel, SessionAccess, UserMessage},
    ui::{ContextUi, Dialog, DialogAnswer, PresentationChange, RequestOptions},
};
use felan_models::{
    AssistantMessage, AssistantMessageEvent, AssistantMessageEventStream, Context, Model,
    ModelRegistry, RequestAuth, StopReason, StreamFn, StreamOptions,
};
use felan_runtime::{
    Classifier, ClassifierEvaluation, ClassifierQuestions, HostAgentRuntime,
    HostAgentRuntimeOptions, LoggerLevel, LoggerOptions, create_logger,
};
use felan_session::{SessionOptions, SystemSources, Transcript};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::{
    future::pending,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Notify;
use uuid::Uuid;

#[tokio::test(start_paused = true)]
async fn session_before_compact_matches_typescript() {
    let fixture = felan_json::parse(&fixture_json()).unwrap();
    let scratch = tempfile::tempdir_in("/tmp").unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    let mut failures = Vec::new();
    for case in cases {
        let spec = &case["spec"];
        let name = spec["name"].as_str().unwrap();
        let variant = spec["variant"].as_str().unwrap_or_default();
        let actual = replay(&fixture, spec, scratch.path()).await;
        let expected = &case["trace"];
        if felan_json::to_string(&actual) != felan_json::to_string(expected) {
            failures.push(format!(
                "{name} {variant}: {}",
                difference(expected, &actual, "trace").unwrap()
            ));
        }
    }
    let compared = cases.len();
    assert!(compared > 0, "No compaction hook cases");
    assert!(
        failures.is_empty(),
        "{} of {compared} cases differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn fixture_json() -> String {
    let mut fixture = String::new();
    GzDecoder::new(include_bytes!("hook-fixture.json.gz").as_slice())
        .read_to_string(&mut fixture)
        .unwrap();
    fixture
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn hook_fixture_matches_built_typescript() {
    let Some(recorded) = record_typescript() else {
        return;
    };
    let saved = fixture_json();
    if saved != recorded {
        let saved = felan_json::parse(&saved).unwrap();
        let recorded = felan_json::parse(&recorded).unwrap();
        panic!(
            "Compaction hook fixture is stale. Run node tests/hook-generate.mjs --write. {}",
            difference(&recorded, &saved, "fixture").unwrap_or_default()
        );
    }
}

fn record_typescript() -> Option<String> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/hook-generate.mjs");
    let output = match Command::new("node").arg(script).output() {
        Ok(output) => output,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("SKIP: Node is missing. Cannot record the TypeScript compaction hook.");
            return None;
        }
        Err(error) => panic!("Could not run the compaction hook generator: {error}"),
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.code() == Some(77) {
        eprint!("{stderr}");
        return None;
    }
    assert!(
        output.status.success(),
        "Compaction hook generator failed: {stderr}"
    );
    Some(String::from_utf8(output.stdout).unwrap())
}

async fn replay(fixture: &Value, spec: &Value, root: &Path) -> Value {
    let trace = Arc::new(Trace::default());
    let errors = trace.clone();
    let mut runner = Runner::new(move |error| {
        errors.push(json!({"op":"hookError","error":error.error,"event":error.event}));
    });
    let session = Arc::new(FakeSession {
        trace: trace.clone(),
        settings: spec.get("settings").cloned().unwrap_or_else(|| json!({})),
        settings_error: spec["settingsError"].as_str().map(str::to_owned),
        branch: spec
            .get("branch")
            .unwrap_or(&fixture["branch"])
            .as_array()
            .unwrap()
            .clone(),
        expiry_messages: (spec["expiry"] == true)
            .then(|| fixture["expiryMessages"].as_array().unwrap().clone()),
        context_tokens: spec["contextTokens"].as_f64().unwrap_or(200_000.),
        firing: AtomicBool::new(false),
        root: root.into(),
        scoped: list(&spec["scoped"])
            .iter()
            .map(|m| ScopedModel {
                model: model(m),
                thinking_level: None,
            })
            .collect(),
    });
    let actions = Arc::new(FakeActions(Mutex::new(None)));
    let mut options = HostAgentRuntimeOptions::new(root.join("sessions"), root.join("storage"));
    let logs = trace.clone();
    let logger_fails = spec["loggerFails"] == true;
    options.logger = Some(create_logger(LoggerOptions {
        level: LoggerLevel::Debug,
        destination: Some(Arc::new(move |log| {
            if logger_fails {
                return Err(felan_runtime::Error::message("logger failed"));
            }
            let expiry_done = log.msg.as_deref() == Some("session compaction cache expiry")
                && !matches!(log.fields["reason"].as_str(), Some("scheduled" | "compact"));
            logs.push(json!({"op":"log","level":log.level,"time":"<timestamp>","fields":log.fields,"msg":log.msg}));
            if expiry_done {
                logs.expiry_done.notify_one();
            }
            Ok(())
        })),
        ..Default::default()
    }));
    options.classifier = spec.get("classifier").map(|classifier| {
        Arc::new(FakeClassifier {
            trace: trace.clone(),
            spec: classifier.clone(),
        }) as Arc<dyn Classifier>
    });
    let runtime = Arc::new(HostAgentRuntime::new(root, options).unwrap());
    let config = ConfigOverride {
        extension_id: "sessionCompaction".into(),
        source: "hook fixture".into(),
        values: spec["config"].as_object().cloned().unwrap_or_default(),
    };
    assert!(matches!(
        runner
            .load(
                &SessionCompactionExtension,
                &[config],
                Binding::new(runtime, actions.clone())
            )
            .await
            .unwrap(),
        LoadResult::Loaded
    ));
    assert!(runner.has_handlers::<SessionBeforeCompact>());
    let mut active = fixture["activeModel"].clone();
    overlay(&mut active, &spec["model"]);
    let active = if spec["noModel"] == true {
        None
    } else {
        Some(model(&active))
    };
    let provider_models: Vec<_> = list(&spec["available"]).iter().map(model).collect();
    let providers = runner.add_group("fake-models").unwrap();
    let mut provider_ids = vec!["test"];
    for m in active
        .iter()
        .chain(provider_models.iter())
        .chain(session.scoped.iter().map(|m| &m.model))
    {
        if !provider_ids.contains(&m.provider.as_str()) {
            provider_ids.push(&m.provider);
        }
    }
    for id in provider_ids {
        providers
            .register_provider(Arc::new(FakeModel {
                id: id.into(),
                models: provider_models
                    .iter()
                    .filter(|m| m.provider == id)
                    .cloned()
                    .collect(),
                response: serde_json::from_value(
                    spec.get("response")
                        .unwrap_or(&fixture["defaultResponse"])
                        .clone(),
                )
                .unwrap(),
                error: spec["modelError"].as_str().map(str::to_owned),
                trace: trace.clone(),
                latency: Duration::from_millis(spec["latencyMs"].as_u64().unwrap_or(0)),
            }))
            .unwrap();
    }
    let mut context = ExtensionContext {
        session_id: "session-1".into(),
        model: active,
        thinking_level: Some("off".into()),
        model_registry: Some(Arc::new(
            runner.model_registry(Arc::new(ModelRegistry::load(root))),
        )),
        session_access: Some(session.clone()),
        ui: Some(session.clone()),
        ..Default::default()
    };
    if spec["expiry"] == true {
        *actions.0.lock().unwrap() = Some(context.clone());
        runner
            .notify(&mut AgentSettled { aborted: false }, &context)
            .await;
        session.firing.store(true, Ordering::Relaxed);
        tokio::time::advance(Duration::from_secs(280)).await;
        if runner.has_handlers::<AgentSettled>() {
            tokio::time::timeout(Duration::from_secs(5), trace.expiry_done.notified())
                .await
                .unwrap();
        }
        if spec["noModelAfterSchedule"] == true {
            context.model = None;
        }
    }
    if spec["onlySchedule"] != true {
        let mut prep = fixture["prepared"].clone();
        overlay(&mut prep, &spec["preparation"]);
        let mut event = SessionBeforeCompact {
            preparation: preparation(&prep),
            branch_entries: session.branch(),
            custom_instructions: None,
            reason: serde_json::from_value(
                spec.get("reason")
                    .cloned()
                    .unwrap_or_else(|| json!("manual")),
            )
            .unwrap(),
            will_retry: spec["willRetry"] == true,
            signal: CancellationToken::new(),
        };
        if spec["aborted"] == true {
            event.signal.cancel();
        }
        let reply = runner.session_before(&mut event, &context).await;
        trace.reply(reply);
        if spec["repeat"] == true {
            event.signal = CancellationToken::new();
            let reply = runner.session_before(&mut event, &context).await;
            trace.reply(reply);
        }
    }
    let actual = json!(*trace.events.lock().unwrap());
    actual
}

fn preparation(input: &Value) -> CompactionPreparation {
    let files = |key| {
        list(&input["fileOps"][key])
            .iter()
            .map(|v| v.as_str().unwrap().into())
            .collect::<Vec<String>>()
    };
    CompactionPreparation {
        first_kept_entry_id: input["firstKeptEntryId"].as_str().unwrap().into(),
        messages_to_summarize: list(&input["messagesToSummarize"]).to_vec(),
        turn_prefix_messages: list(&input["turnPrefixMessages"]).to_vec(),
        is_split_turn: !list(&input["turnPrefixMessages"]).is_empty(),
        tokens_before: input["tokensBefore"].as_f64().unwrap(),
        previous_summary: input["previousSummary"].as_str().map(str::to_owned),
        file_ops: FileOperations {
            read: files("read").into_iter().collect(),
            written: files("written").into_iter().collect(),
            edited: files("edited").into_iter().collect(),
        },
        settings: CompactionSettings {
            enabled: input["settings"]["enabled"].as_bool().unwrap(),
            reserve_tokens: input["settings"]["reserveTokens"].as_f64().unwrap(),
            keep_recent_tokens: input["settings"]["keepRecentTokens"].as_f64().unwrap(),
        },
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn model(value: &Value) -> Model {
    serde_json::from_value(value.clone()).unwrap()
}

fn overlay(base: &mut Value, overrides: &Value) {
    if let Some(fields) = overrides.as_object() {
        base.as_object_mut().unwrap().extend(fields.clone());
    }
}

#[derive(Default)]
struct Trace {
    events: Mutex<Vec<Value>>,
    ids: Mutex<Vec<Uuid>>,
    expiry_done: Notify,
}

impl Trace {
    fn push(&self, value: Value) {
        self.events.lock().unwrap().push(value);
    }

    fn id(&self, value: &str) -> String {
        let id = Uuid::parse_str(value).unwrap();
        assert_eq!(id.get_version_num(), 7);
        let mut ids = self.ids.lock().unwrap();
        let index = ids.iter().position(|v| v == &id).unwrap_or_else(|| {
            ids.push(id);
            ids.len() - 1
        });
        format!("<attempt-{}>", index + 1)
    }

    fn normalize_attempt(&self, value: &mut Value) {
        if let Some(id) = value.get_mut("attemptId") {
            *id = self.id(id.as_str().unwrap()).into();
        }
    }

    fn reply(&self, reply: Option<CompactReply>) {
        let value = reply.map(|reply| {
            let mut value = json!({});
            if let Some(cancel) = reply.cancel {
                value["cancel"] = cancel.into();
            }
            if let Some(compaction) = reply.compaction {
                let mut result = json!({"summary":compaction.summary,"firstKeptEntryId":compaction.first_kept_entry_id,"tokensBefore":compaction.tokens_before});
                if let Some(estimated) = compaction.estimated_tokens_after {
                    result["estimatedTokensAfter"] = json!(estimated);
                }
                if let Some(usage) = compaction.usage {
                    result["usage"] = json!(usage);
                }
                if let Some(mut details) = compaction.details {
                    self.normalize_attempt(&mut details);
                    result["details"] = details;
                }
                value["compaction"] = result;
            }
            value
        });
        self.push(json!({"op":"reply","value":value}));
    }
}

struct FakeSession {
    trace: Arc<Trace>,
    settings: Value,
    settings_error: Option<String>,
    branch: Vec<Value>,
    expiry_messages: Option<Vec<Value>>,
    context_tokens: f64,
    firing: AtomicBool,
    root: PathBuf,
    scoped: Vec<ScopedModel>,
}

impl FakeSession {
    fn branch(&self) -> Vec<Value> {
        let Some(messages) = &self.expiry_messages else {
            return self.branch.clone();
        };
        // The scheduler uses wall time for cache age. Shift input timestamps with the paused timer.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let refreshed_at = now
            - if self.firing.load(Ordering::Relaxed) {
                280_000
            } else {
                0
            };
        messages
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, mut message)| {
                message["timestamp"] = json!(refreshed_at - [3_000, 2_000, 0][index]);
                let id = ["earlier", "keep-1", "reply"][index];
                let parent = [None, Some("earlier"), Some("keep-1")][index];
                json!({"type":"message","id":id,"parentId":parent,"timestamp":"","message":message})
            })
            .collect()
    }
}

fn unexpected<T>() -> T {
    panic!("Unexpected host call in compaction hook fixture")
}

#[async_trait]
impl SessionAccess for FakeSession {
    fn visit_transcript(&self, visitor: &mut (dyn FnMut(&Transcript) + Send)) -> Result<()> {
        let transcript = Transcript::in_memory_with(
            &self.root,
            SessionOptions::default(),
            self.branch(),
            Box::new(SystemSources),
        )
        .map_err(|error| error.to_string())?;
        visitor(&transcript);
        Ok(())
    }
    fn scoped_models(&self) -> Result<Vec<ScopedModel>> {
        Ok(self.scoped.clone())
    }
    fn all_tools(&self) -> Result<Vec<RegisteredTool>> {
        unexpected()
    }
    fn commands(&self) -> Result<Vec<CommandInfo>> {
        unexpected()
    }
    fn settings(&self) -> Result<Value> {
        self.settings_error
            .as_ref()
            .map_or_else(|| Ok(self.settings.clone()), |e| Err(e.clone()))
    }
    fn system_prompt_options(&self) -> Result<PromptOptions> {
        unexpected()
    }
    fn context_usage(&self) -> Result<Option<ContextUsage>> {
        Ok(Some(ContextUsage {
            context_window: 250_000.,
            tokens: Some(self.context_tokens),
            percent: None,
        }))
    }
    fn is_idle(&self) -> Result<bool> {
        Ok(true)
    }
    fn has_pending_messages(&self) -> Result<bool> {
        Ok(false)
    }
    async fn wait_for_idle(&self) -> Result<()> {
        unexpected()
    }
    async fn send_user_message(&self, _: UserMessage) -> Result<()> {
        unexpected()
    }
    fn append_entry(&self, custom_type: &str, data: Option<Value>) -> Result<()> {
        let mut data = data.unwrap();
        self.trace.normalize_attempt(&mut data);
        self.trace
            .push(json!({"op":"diagnostic","customType":custom_type,"data":data}));
        Ok(())
    }
    async fn set_session_name(&self, _: &str) -> Result<()> {
        unexpected()
    }
    fn set_label(&self, _: &str, _: Option<&str>) -> Result<()> {
        unexpected()
    }
    async fn compact(&self, _: Option<&str>) -> Result<Compaction> {
        self.trace.push(json!({"op":"compact"}));
        self.trace.expiry_done.notify_one();
        pending().await
    }
}

#[async_trait]
impl ContextUi for FakeSession {
    fn present(&self, change: PresentationChange<'_>) -> Result<()> {
        let PresentationChange::Notify(level, message) = change else {
            return unexpected();
        };
        self.trace
            .push(json!({"op":"notify","message":message,"type":level}));
        Ok(())
    }
    fn tools_expanded(&self) -> Result<bool> {
        unexpected()
    }
    async fn dialog(&self, _: Dialog, _: RequestOptions) -> Result<Option<DialogAnswer>> {
        unexpected()
    }
}

struct FakeActions(Mutex<Option<ExtensionContext>>);
#[async_trait]
impl HostActions for FakeActions {
    fn context(&self) -> ExtensionContext {
        self.0.lock().unwrap().clone().unwrap()
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unexpected()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unexpected()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unexpected()
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unexpected()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unexpected()
    }
}

struct FakeClassifier {
    trace: Arc<Trace>,
    spec: Value,
}
#[async_trait]
impl Classifier for FakeClassifier {
    async fn classify(
        &self,
        state: &Value,
        questions: &ClassifierQuestions,
        signal: Option<&CancellationToken>,
    ) -> felan_runtime::Result<ClassifierEvaluation> {
        let signal = signal.unwrap();
        self.trace.push(json!({"op":"classify","state":state,"questions":questions,"signal":signal.is_cancelled()}));
        if self.spec["abort"] == true {
            signal.cancel();
        }
        if let Some(error) = self.spec["error"].as_str() {
            return Err(felan_runtime::Error::message(error));
        }
        let answers = self
            .spec
            .get("answer")
            .map_or_else(Default::default, |answer| {
                questions
                    .keys()
                    .map(|key| (key.clone(), serde_json::from_value(answer.clone()).unwrap()))
                    .collect()
            });
        let metadata = self
            .spec
            .get("metadata")
            .map(|m| serde_json::from_value(m.clone()).unwrap());
        Ok(ClassifierEvaluation { answers, metadata })
    }
}

struct FakeModel {
    id: String,
    models: Vec<Model>,
    response: AssistantMessage,
    error: Option<String>,
    trace: Arc<Trace>,
    latency: Duration,
}
#[async_trait]
impl ModelProvider for FakeModel {
    fn id(&self) -> &str {
        &self.id
    }
    fn models(&self) -> &[Model] {
        &self.models
    }
    async fn configured(&self) -> Result<bool> {
        Ok(true)
    }
    async fn resolve_auth(&self, _: &Model, _: &StreamOptions) -> Result<RequestAuth> {
        unexpected()
    }
}
impl StreamFn for FakeModel {
    fn stream(
        &self,
        model: &Model,
        ctx: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        let mut context = json!(ctx);
        for message in context["messages"].as_array_mut().unwrap() {
            assert!(message["timestamp"].as_i64().is_some_and(|t| t > 0));
            message["timestamp"] = "<timestamp>".into();
        }
        let mut request =
            json!({"signal":options.signal.is_cancelled(),"maxTokens":options.max_tokens});
        if let Some(timeout) = options.timeout_ms {
            request["timeoutMs"] = timeout.into();
        }
        request["maxRetries"] = json!(options.max_retries);
        request["cacheRetention"] = json!(options.cache_retention);
        request["sessionId"] = self.trace.id(options.session_id.as_deref().unwrap()).into();
        if let Some(reasoning) = options.reasoning {
            request["reasoning"] = reasoning.into();
        }
        self.trace
            .push(json!({"op":"complete","model":model,"context":context,"options":request}));
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let (sender, stream) = AssistantMessageEventStream::channel();
        let reason = self.response.stop_reason;
        let response = self.response.clone();
        let event = if matches!(reason, StopReason::Error | StopReason::Aborted) {
            AssistantMessageEvent::Error {
                reason,
                error: response,
            }
        } else {
            AssistantMessageEvent::Done {
                reason,
                message: response,
            }
        };
        if self.latency.is_zero() {
            sender.push(event);
        } else {
            let latency = self.latency;
            tokio::spawn(async move {
                tokio::time::advance(latency).await;
                sender.push(event);
            });
        }
        Ok(stream)
    }
}

fn difference(expected: &Value, actual: &Value, at: &str) -> Option<String> {
    match (expected, actual) {
        (Value::Object(a), Value::Object(b)) => {
            if a.keys().ne(b.keys()) {
                return Some(format!(
                    "{at}: expected keys {:?}, actual {:?}",
                    a.keys().collect::<Vec<_>>(),
                    b.keys().collect::<Vec<_>>()
                ));
            }
            a.iter()
                .find_map(|(k, v)| difference(v, &b[k], &format!("{at}.{k}")))
        }
        (Value::Array(a), Value::Array(b)) => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(i, (x, y))| difference(x, y, &format!("{at}[{i}]")))
            .or_else(|| {
                (a.len() != b.len())
                    .then(|| format!("{at}: expected {} items, actual {}", a.len(), b.len()))
            }),
        (_, _) => {
            let expected = felan_json::to_string(expected);
            let actual = felan_json::to_string(actual);
            if expected == actual {
                return None;
            }
            let offset = expected
                .chars()
                .zip(actual.chars())
                .take_while(|(a, b)| a == b)
                .count();
            let excerpt = |s: &str| {
                s.chars()
                    .skip(offset.saturating_sub(40))
                    .take(120)
                    .collect::<String>()
            };
            Some(format!(
                "{at} at character {offset}: expected {:?}, actual {:?}",
                excerpt(&expected),
                excerpt(&actual)
            ))
        }
    }
}
