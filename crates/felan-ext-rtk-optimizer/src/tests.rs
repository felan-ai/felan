use super::*;
use felan_extension::{
    Binding, CompletionItem, HostActions, LoadResult, MessageOptions, Runner,
    config::{ConfigOverride, FieldType, resolve_configs},
    hooks::{CustomMessage, Hook, PromptOptions, ShutdownReason, StartReason, Trigger},
    services::InstallResult,
    ui::{
        Audience, ContextUi, Dialog, DialogAnswer, ElementHandle, PresentOptions, RequestOptions,
        UiActionSource, UiForm, UiRequestResult, UiStatus,
    },
};
use felan_models::Model;
use felan_runtime::{
    self as rt, AgentRuntimeStorage, ExecOptions, ExecResult, FileReadOptions, FileWriteOptions,
    ListFilesOptions, RuntimeKind, ShellOptions, StorageScope,
};
use regex::Regex;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};

fn rows() -> impl Iterator<Item = Value> {
    include_str!("../tests/oracle.jsonl")
        .lines()
        .map(|line| felan_json::parse(line).unwrap())
}

fn same(actual: &Value, expected: &Value) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected)
    );
}

fn string(v: &Value) -> &str {
    v.as_str().unwrap()
}
fn object(v: &Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}
fn over(values: &Value) -> ConfigOverride {
    ConfigOverride {
        extension_id: "rtkOptimizer".into(),
        values: object(values),
        source: "settings".into(),
    }
}

#[test]
fn configuration_matches_typescript() {
    let oracle = rows().next().unwrap();
    let definition = RtkOptimizerExtension.config_definition().unwrap();
    let mut fields = Map::new();
    for (name, f) in &definition.fields {
        let kind = match f.kind {
            FieldType::Boolean => "boolean",
            FieldType::Number => "number",
            FieldType::String => "string",
            FieldType::Json => "json",
        };
        let mut field = json!({"type":kind,"default":f.default,"description":f.description});
        if let Some(values) = &f.values {
            field["values"] = json!(values);
        }
        fields.insert(name.clone(), field);
    }
    same(
        &json!({"id":definition.id,"title":definition.title,"fields":fields}),
        &oracle["config"],
    );
    let defs = [definition];
    let defaults = resolve_configs(&defs, &[]).unwrap();
    same(
        &settings_shape(&Config::from(&defaults["rtkOptimizer"])),
        &oracle["defaults"],
    );
    let resolved = resolve_configs(&defs, &[over(&oracle["override"]["settings"])]).unwrap();
    same(
        &settings_shape(&Config::from(&resolved["rtkOptimizer"])),
        &oracle["override"]["resolved"],
    );
    for invalid in oracle["invalid"].as_array().unwrap() {
        assert_eq!(
            resolve_configs(&defs, &[over(&invalid["values"])]).unwrap_err(),
            string(&invalid["error"])
        );
    }
}

fn settings_shape(config: &Config) -> Value {
    let o = &config.output;
    json!({"enabled":config.enabled,"mode":if config.suggest {"suggest"} else {"rewrite"},"guardWhenRtkMissing":config.guard,"showRewriteNotifications":config.rewrite_notifications,"outputCompaction":{
        "enabled":o.enabled,"stripAnsi":o.strip_ansi,"readCompaction":{"enabled":o.read_compaction},"truncate":{"enabled":o.truncate,"maxChars":o.truncate_max_chars},
        "sourceCodeFilteringEnabled":o.source_code_filtering_enabled,"preserveExactSkillReads":o.preserve_exact_skill_reads,"sourceCodeFiltering":o.source_filtering,"smartTruncate":{"enabled":o.smart_truncate,"maxLines":o.smart_truncate_max_lines},
        "aggregateTestOutput":o.aggregate_test_output,"filterBuildOutput":o.filter_build_output,"compactGitOutput":o.compact_git_output,"aggregateLinterOutput":o.aggregate_linter_output,"groupSearchOutput":o.group_search_output,"trackSavings":config.track_savings,
    }})
}

fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn package_metadata_and_attribution() {
    assert_eq!(env!("CARGO_PKG_NAME"), "felan-ext-rtk-optimizer");
    assert_eq!(RtkOptimizerExtension.name(), "@felan-ai/ext-rtk-optimizer");
    assert_eq!(env!("CARGO_PKG_LICENSE"), "MIT");
    assert_eq!(
        env!("CARGO_PKG_REPOSITORY"),
        "https://github.com/felan-ai/felan"
    );
    assert_eq!(
        include_str!("../LICENSE"),
        repository_text("original/packages/ext-rtk-optimizer/LICENSE")
    );
    assert_eq!(
        include_str!("../NOTICE"),
        repository_text("original/packages/ext-rtk-optimizer/NOTICE")
    );
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn live_typescript_oracle() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    match Command::new("node").arg(script).output() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => eprintln!("SKIP: Node is missing."),
        Err(e) => panic!("Node: {e}"),
        Ok(result) => {
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(result.status.success(), "{stderr}");
            if !stderr.is_empty() {
                eprint!("{stderr}");
            }
        }
    }
}

struct Store {
    files: Mutex<Vec<(PathBuf, Vec<u8>)>>,
    log: Arc<Mutex<Vec<Value>>>,
    refuse: bool,
}
impl Store {
    fn new(log: &Arc<Mutex<Vec<Value>>>, refuse: bool) -> Self {
        Self {
            files: Mutex::default(),
            log: log.clone(),
            refuse,
        }
    }
}
#[async_trait]
impl AgentRuntimeStorage for Store {
    fn root(&self) -> &Path {
        Path::new("/agent-storage")
    }
    async fn read_file(&self, path: &Path, _: &FileReadOptions) -> rt::Result<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .iter()
            .find(|f| f.0 == path)
            .map(|f| f.1.clone())
            .ok_or_else(|| rt::Error::message("missing"))
    }
    async fn write_file(&self, path: &Path, content: &[u8]) -> rt::Result<()> {
        if self.refuse {
            return Err(rt::Error::message("read-only"));
        }
        self.log
            .lock()
            .unwrap()
            .push(json!([path, String::from_utf8_lossy(content)]));
        let mut files = self.files.lock().unwrap();
        if let Some(entry) = files.iter_mut().find(|f| f.0 == path) {
            entry.1 = content.to_vec();
        } else {
            files.push((path.into(), content.to_vec()));
        }
        Ok(())
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(
        &self,
        path: &Path,
        options: &ListFilesOptions,
    ) -> rt::Result<Vec<PathBuf>> {
        let prefix = path.strip_prefix(self.root()).unwrap_or(path);
        Ok(self
            .files
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f.0.starts_with(prefix))
            .take(options.limit.unwrap_or(usize::MAX))
            .map(|f| f.0.clone())
            .collect())
    }
    async fn mkdir(&self, _: &Path, _: bool) -> rt::Result<()> {
        Ok(())
    }
    async fn remove(&self, path: &Path, _: bool) -> rt::Result<()> {
        self.files
            .lock()
            .unwrap()
            .retain(|f| !f.0.starts_with(path));
        Ok(())
    }
}

struct TestRuntime {
    agent: Store,
    session: Store,
    execs: Mutex<VecDeque<Value>>,
    logger: Arc<dyn rt::Logger>,
    writes: Arc<Mutex<Vec<Value>>>,
}
impl TestRuntime {
    fn new(refuse: bool) -> Self {
        let writes = Arc::new(Mutex::new(Vec::new()));
        Self {
            agent: Store::new(&writes, refuse),
            session: Store::new(&writes, refuse),
            execs: Mutex::default(),
            logger: rt::create_silent_logger(),
            writes,
        }
    }
}
#[async_trait]
impl AgentRuntime for TestRuntime {
    fn cwd(&self) -> &Path {
        Path::new("/workspace")
    }
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn logger(&self) -> &dyn rt::Logger {
        self.logger.as_ref()
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        match scope {
            StorageScope::Agent => &self.agent,
            StorageScope::Session => &self.session,
        }
    }
    async fn exec(
        &self,
        program: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> rt::Result<ExecResult> {
        let row = self
            .execs
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected exec {program}: {args:?}"));
        assert_eq!(program, string(&row["program"]));
        same(&json!(args), &row["args"]);
        assert_eq!(json!(options.timeout), row["options"]["timeout"]);
        assert_eq!(json!(options.cwd), row["options"]["cwd"]);
        assert_eq!(
            json!(options.max_output_bytes),
            row["options"]["maxOutputBytes"]
        );
        assert_eq!(json!(options.max_buffer), row["options"]["maxBuffer"]);
        assert!(options.signal.is_none());
        Ok(serde_json::from_value(row["reply"].clone()).unwrap())
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> rt::Result<ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> rt::Result<Vec<u8>> {
        unreachable!()
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> rt::Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> rt::Result<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> rt::Result<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> rt::Result<Option<String>> {
        unreachable!()
    }
}

#[derive(Default)]
struct Host {
    notifications: Mutex<Vec<Value>>,
    saves: Mutex<Vec<Value>>,
}
impl Host {
    fn notice(&self, source: &str, level: UiStatusSeverity, text: &str) {
        self.notifications
            .lock()
            .unwrap()
            .push(json!([source, text, level]));
    }
}
#[async_trait]
impl ContextUi for Host {
    fn present(&self, change: PresentationChange<'_>) -> Result<()> {
        let PresentationChange::Notify(level, text) = change else {
            panic!("unexpected presentation");
        };
        self.notice("context", level, text);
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
impl ExtensionUi for Host {
    fn can_request(&self, _: &UiForm, _: Option<Audience>) -> bool {
        unreachable!()
    }
    async fn notify(&self, level: UiStatusSeverity, text: &str) -> Result<()> {
        self.notice("portable", level, text);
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
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        unreachable!()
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
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}
#[async_trait]
impl SavingsReporter for Host {
    async fn report(&self, measurement: SavingsMeasurement) -> Result<()> {
        let kind = match measurement.kind {
            ComparisonKind::EstimatedBaseline => "estimated-baseline",
            ComparisonKind::ObservedComparison => "observed-comparison",
        };
        assert!(matches!(
            measurement.category,
            SavingsCategory::OutputOptimization
        ));
        let encode = |v: SavingsOutcome| {
            assert!(v.cost_usd.is_none());
            let mut out = json!({});
            if let Some(model) = v.model {
                out["model"] = json!(model);
            }
            let tokens = v.tokens.unwrap();
            assert!(
                tokens.cache_read.is_none()
                    && tokens.cache_write.is_none()
                    && tokens.cache_write_1h.is_none()
            );
            out["tokens"] = json!({"input":tokens.input,"output":tokens.output});
            out
        };
        let mut row = json!({"category":"output-optimization","operation":measurement.operation,"baseline":encode(measurement.baseline),"actual":encode(measurement.actual),"basis":{"kind":kind,"method":measurement.method}});
        if let Some(calls) = measurement.calls {
            row["calls"] = json!(calls);
        }
        if let Some(tool) = measurement.tool {
            let mut dimensions = json!({"tool":tool});
            if let Some(techniques) = measurement.techniques {
                dimensions["techniques"] = json!(techniques);
            }
            row["dimensions"] = dimensions;
        }
        self.saves.lock().unwrap().push(row);
        Ok(())
    }
}

struct InstallPlan {
    outcomes: Vec<Value>,
    calls: Mutex<Vec<Value>>,
    pending: std::sync::atomic::AtomicBool,
    checks: Mutex<Vec<Value>>,
}
#[async_trait]
impl RuntimeDependenciesService for InstallPlan {
    async fn installing(&self, id: &str) -> bool {
        self.checks.lock().unwrap().push(json!({"id":id}));
        self.pending.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn install(&self, id: &str, signal: Option<&CancellationToken>) -> Result<InstallResult> {
        let mut calls = self.calls.lock().unwrap();
        let outcome = string(&self.outcomes[calls.len()]);
        calls.push(json!({"request":{"id":id},"aborted":signal.unwrap().is_cancelled()}));
        match outcome {
            "installed" => Ok(InstallResult::Installed),
            "cancelled" => Ok(InstallResult::Cancelled("Host denied setup.".into())),
            "unavailable" => Ok(InstallResult::Unavailable("Host denied setup.".into())),
            "error" => Err("Provider failed".into()),
            _ => panic!("unknown setup outcome {outcome}"),
        }
    }
}

#[tokio::test]
async fn replay_typescript_host_cases() {
    for row in rows().skip(1) {
        let spec = &row["spec"];
        let timeline = &row["traces"];
        let runtime = Arc::new(TestRuntime::new(spec["refuseWrite"] == true));
        let host = Arc::new(Host::default());
        let mut runner =
            Runner::new(|err| panic!("unexpected hook error: {}: {}", err.event, err.error));
        let mut binding = Binding::new(runtime.clone(), host.clone());
        binding.agent_dir = "/agent".into();
        binding.ui = host.clone();
        if spec["savings"] == true {
            binding.automation.savings = Some(host.clone());
        }
        let install = (spec["installs"].is_array() || spec["hostSetup"] == true).then(|| {
            Arc::new(InstallPlan {
                outcomes: spec["installs"].as_array().cloned().unwrap_or_default(),
                calls: Mutex::default(),
                pending: (spec["hostSetup"] == true).into(),
                checks: Mutex::default(),
            })
        });
        if let Some(plan) = &install {
            binding
                .services
                .set(&RUNTIME_DEPENDENCIES_SERVICE, plan.clone())
                .unwrap();
        }
        let overrides = spec.get("config").map(over).into_iter().collect::<Vec<_>>();
        assert!(matches!(
            runner
                .load(&RtkOptimizerExtension, &overrides, binding)
                .await
                .unwrap(),
            LoadResult::Loaded
        ));
        assert!(
            RtkOptimizerExtension
                .service_requirements()
                .required
                .is_empty()
        );
        assert_eq!(
            RtkOptimizerExtension.service_requirements().optional,
            [RUNTIME_DEPENDENCIES_SERVICE.key()]
        );
        let commands = runner.commands();
        let mut hooks = Vec::new();
        macro_rules! hook_names { ($($h:ty),*) => { $(if runner.has_handlers::<$h>() { hooks.push(<$h>::NAME); })* } }
        hook_names!(
            SessionStart,
            SessionShutdown,
            AgentEnd,
            BeforeAgentStart,
            ToolCall,
            ToolExecutionStart,
            ToolExecutionUpdate,
            ToolExecutionEnd,
            ToolResult
        );
        same(
            &json!({"hooks":hooks,"commands":commands.iter().map(|c| json!([c.name,c.command.description])).collect::<Vec<_>>(),"tools":runner.tools().keys().cloned().collect::<Vec<_>>(),"capabilities":runner.capabilities().iter().map(|c| &c.id).collect::<Vec<_>>()}),
            &row["registration"],
        );
        let mut ctx = ExtensionContext {
            cwd: "/workspace".into(),
            has_ui: spec["hasUI"].as_bool().unwrap_or(true),
            ui: Some(host.clone()),
            ..Default::default()
        };
        let mut guidelines = Vec::new();
        let mut paths = NormalizedPaths::default();
        for (index, step) in spec["steps"].as_array().unwrap().iter().enumerate() {
            let trace = &timeline[index];
            if !step["hostSetup"].is_null() {
                install
                    .as_ref()
                    .unwrap()
                    .pending
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
            *runtime.execs.lock().unwrap() = trace["exec"].as_array().unwrap().clone().into();
            ctx.model = step.get("model").map(|m| {
                let mut model = json!({"id":"unused","provider":"unused","name":"unused","api":"unused","baseUrl":"","reasoning":false,"input":[],"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},"contextWindow":0,"maxTokens":0});
                model["provider"] = m["provider"].clone();
                model["id"] = m["id"].clone();
                serde_json::from_value(model).unwrap()
            });
            let cmd = &commands[0];
            let op = string(&step["op"]);
            let tool = || ToolId {
                tool_call_id: string(&step["toolCallId"]).into(),
                tool_name: string(&step["toolName"]).into(),
                parent_tool_call_id: None,
            };
            let reply = match op {
                "session_start" => {
                    runner
                        .notify(
                            &mut SessionStart {
                                reason: StartReason::Startup,
                                previous_session_file: None,
                            },
                            &ctx,
                        )
                        .await;
                    Value::Null
                }
                "session_shutdown" => {
                    runner.notify(&mut shutdown(), &ctx).await;
                    Value::Null
                }
                "agent_end" => {
                    runner
                        .notify(&mut AgentEnd { messages: vec![] }, &ctx)
                        .await;
                    Value::Null
                }
                "before_agent_start" => {
                    let mut e = BeforeAgentStart::new(
                        Trigger::User {
                            prompt: "test".into(),
                            images: None,
                        },
                        PromptOptions {
                            prompt_guidelines: if step["usePrevious"] == true {
                                guidelines.clone()
                            } else {
                                vec!["base".into()]
                            },
                            ..Default::default()
                        },
                        Arc::new(|_| Ok(String::new())),
                    );
                    assert!(runner.before_agent_start(&mut e, &ctx).await.is_empty());
                    guidelines = e.options().prompt_guidelines;
                    json!(guidelines)
                }
                "command" => match (cmd.command.handler)(string(&step["args"]), &ctx).await {
                    Ok(()) => Value::Null,
                    Err(error) => json!({"error":error}),
                },
                "completion" => {
                    let out: Option<Vec<CompletionItem>> =
                        cmd.get_argument_completions.as_ref().unwrap()(string(&step["prefix"]))
                            .await
                            .unwrap();
                    json!(out)
                }
                "tool_call" => {
                    let mut e = ToolCall {
                        tool: tool(),
                        input: object(&step["input"]),
                    };
                    let reply = runner.tool_call(&mut e, &ctx).await.unwrap();
                    json!({"reply":reply,"input":e.input})
                }
                "tool_execution_start" => {
                    runner
                        .notify(
                            &mut ToolExecutionStart {
                                tool: tool(),
                                args: step["args"].clone(),
                            },
                            &ctx,
                        )
                        .await;
                    Value::Null
                }
                "tool_execution_update" => {
                    let mut e = ToolExecutionUpdate {
                        tool: tool(),
                        args: step["args"].clone(),
                        partial_result: object(&step["partialResult"]),
                    };
                    runner.notify(&mut e, &ctx).await;
                    Value::Object(e.partial_result)
                }
                "tool_execution_end" => {
                    let mut e = ToolExecutionEnd {
                        tool: tool(),
                        result: object(&step["result"]),
                        is_error: step["isError"] == true,
                        duration_ms: None,
                    };
                    runner.notify(&mut e, &ctx).await;
                    Value::Object(e.result)
                }
                "tool_result" => {
                    let e = ToolResult {
                        tool: tool(),
                        input: object(&step["input"]),
                        content: serde_json::from_value(step["content"].clone()).unwrap(),
                        details: step.get("details").cloned(),
                        is_error: step["isError"] == true,
                        structured_content: None,
                        usage: None,
                    };
                    if let Some(result) = runner.tool_result(e, &ctx).await {
                        let mut v = json!({"content":result.content});
                        if let Some(details) = result.details {
                            v["details"] = details;
                        }
                        v["isError"] = json!(result.is_error);
                        v
                    } else {
                        Value::Null
                    }
                }
                _ => panic!("unexpected step {op}"),
            };
            tokio::task::yield_now().await;
            assert!(
                runtime.execs.lock().unwrap().is_empty(),
                "{} {index}: missing execs",
                spec["id"]
            );
            let writes =
                paths.normalize(json!(std::mem::take(&mut *runtime.writes.lock().unwrap())));
            let reply = paths.normalize(reply);
            let notifications = json!(std::mem::take(&mut *host.notifications.lock().unwrap()));
            let saves = json!(std::mem::take(&mut *host.saves.lock().unwrap()));
            if spec["hostSetup"] == true {
                let checks = std::mem::take(&mut *install.as_ref().unwrap().checks.lock().unwrap());
                assert_eq!(
                    json!(checks),
                    trace["installing"],
                    "{} {index} {op} installing",
                    spec["id"]
                );
            }
            for (key, value) in [
                ("reply", reply),
                ("notifications", notifications),
                ("saves", saves),
                ("writes", writes),
            ] {
                assert_eq!(
                    felan_json::to_string(&value),
                    felan_json::to_string(&trace[key]),
                    "{} {index} {op} {key}",
                    spec["id"]
                );
            }
        }
        let setups = install.map_or_else(Vec::new, |p| p.calls.lock().unwrap().clone());
        same(&json!(setups), &row["setup"]);
    }
}

fn shutdown() -> SessionShutdown {
    SessionShutdown {
        reason: ShutdownReason::Quit,
        target_session_file: None,
    }
}

#[derive(Default)]
struct NormalizedPaths {
    files: HashMap<String, String>,
}
impl NormalizedPaths {
    fn normalize(&mut self, value: Value) -> Value {
        static RECOVERY: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"[0-9]{13}-[0-9a-f-]{36}\.txt").unwrap());
        static GAIN_TIMESTAMP: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#""updatedAt":[0-9]{13}"#).unwrap());
        match value {
            Value::String(s) => {
                let normalized = RECOVERY.replace_all(&s, |m: &regex::Captures<'_>| {
                    let n = self.files.len() + 1;
                    self.files
                        .entry(m[0].into())
                        .or_insert_with(|| {
                            format!("1712345678901-00000000-0000-4000-8000-{n:012}.txt")
                        })
                        .clone()
                });
                Value::String(
                    GAIN_TIMESTAMP
                        .replace_all(&normalized, "\"updatedAt\":1712345678901")
                        .into_owned(),
                )
            }
            Value::Array(values) => {
                Value::Array(values.into_iter().map(|v| self.normalize(v)).collect())
            }
            Value::Object(values) => Value::Object(
                values
                    .into_iter()
                    .map(|(k, v)| (k, self.normalize(v)))
                    .collect(),
            ),
            other => other,
        }
    }
}

struct GateInstall {
    result: Mutex<Option<tokio::sync::oneshot::Receiver<Result<InstallResult>>>>,
    signal: Mutex<Option<CancellationToken>>,
}
#[async_trait]
impl RuntimeDependenciesService for GateInstall {
    async fn install(&self, id: &str, signal: Option<&CancellationToken>) -> Result<InstallResult> {
        assert_eq!(id, "rtk");
        *self.signal.lock().unwrap() = signal.cloned();
        let wait = self
            .result
            .lock()
            .unwrap()
            .take()
            .expect("only one install");
        wait.await.unwrap()
    }
}

#[tokio::test]
async fn shutdown_cancels_setup_and_waits_for_host_settlement() {
    for abort_error in [false, true] {
        let host = Arc::new(Host::default());
        let mut runner = Runner::new(|err| panic!("{}", err.error));
        let binding = Binding::new(Arc::new(TestRuntime::new(false)), host.clone());
        let binding = Binding {
            ui: host.clone(),
            ..binding
        };
        let (finish, wait) = tokio::sync::oneshot::channel();
        let provider = Arc::new(GateInstall {
            signal: Mutex::default(),
            result: Mutex::new(Some(wait)),
        });
        binding
            .services
            .set(&RUNTIME_DEPENDENCIES_SERVICE, provider.clone())
            .unwrap();
        runner
            .load(&RtkOptimizerExtension, &[], binding)
            .await
            .unwrap();
        let cmd = runner.commands().remove(0).command;
        let ctx = ExtensionContext::default();
        let mut installing = (cmd.handler)("install", &ctx);
        assert!(futures::poll!(&mut installing).is_pending());
        (cmd.handler)("install", &ctx).await.unwrap();
        let signal = provider.signal.lock().unwrap().clone().unwrap();
        assert!(!signal.is_cancelled());
        let mut event = shutdown();
        let stopping = runner.notify(&mut event, &ctx);
        tokio::pin!(stopping);
        assert!(futures::poll!(&mut stopping).is_pending());
        assert!(signal.is_cancelled());
        finish
            .send(if abort_error {
                Err("This operation was aborted".into())
            } else {
                Ok(InstallResult::Cancelled("Cancelled by host.".into()))
            })
            .unwrap_or_else(|_| panic!("provider result receiver dropped"));
        installing.await.unwrap();
        stopping.await;
        assert_eq!(
            host.notifications.lock().unwrap().as_slice(),
            [
                json!([
                    "portable",
                    "RTK installation is already in progress.",
                    "warning"
                ]),
                json!([
                    "portable",
                    if abort_error {
                        "RTK setup request cancelled."
                    } else {
                        "Cancelled by host."
                    },
                    "warning"
                ]),
            ]
        );
        assert_eq!(
            (cmd.handler)("install", &ctx).await.unwrap_err(),
            "This operation was aborted"
        );
    }
}
