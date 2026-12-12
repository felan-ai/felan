#![cfg(unix)]

use async_trait::async_trait;
use felan_ext_output_style::{
    CustomOutputStyleSource, DEFAULT_OUTPUT_STYLE, OUTPUT_STYLES, OutputStyle,
    OutputStyleExtension, format_output_style_section, load_output_style_instructions,
    parse_output_style, resolve_custom_output_style_source,
};
use felan_extension::{
    Binding, Extension, ExtensionContext, HostActions, LoadResult, MessageOptions, Result, Runner,
    automation::{
        ComparisonKind, SavingsCategory, SavingsMeasurement, SavingsOutcome, SavingsReporter,
    },
    config::{CliName, ConfigDefinition, ConfigOverride, FieldType},
    hooks::{
        BeforeAgentStart, BoundaryPreview, CustomMessage, Outcome, PromptOptions, Trigger, TurnEnd,
    },
};
use felan_models::Model;
use felan_runtime::{
    AgentRuntime, AgentRuntimeStorage, Error, ExecOptions, ExecResult, FileReadOptions,
    FileWriteOptions, ListFilesOptions, Logger, RuntimeKind, ShellOptions, StorageScope,
};
use serde_json::{Map, Value, json};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

fn reference() -> Value {
    felan_json::parse(include_str!("reference.json")).unwrap()
}

fn eq(actual: &Value, expected: &Value, name: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{name}"
    );
}

fn captured(result: Result<Value>) -> Value {
    match result {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"error":error}),
    }
}

fn expected(case: &Value) -> Value {
    case.get("error").map_or_else(
        || json!({"value":case["value"]}),
        |error| json!({"error":error}),
    )
}

fn definition(def: ConfigDefinition) -> Value {
    let fields = def.fields.into_iter().map(|(name, field)| {
        assert!(field.kind == FieldType::String);
        assert!(!field.optional && !field.sensitive);
        let CliName::Named(cli_name) = field.cli_name else { panic!("missing CLI name for {name}") };
        let mut data = json!({"type":"string","default":field.default,"description":field.description,"cliName":cli_name});
        if let Some(values) = field.values {
            data["values"] = json!(values);
        }
        (name, data)
    }).collect::<Map<_,_>>();
    json!({"id":def.id,"title":def.title,"fields":fields})
}

#[test]
fn configuration_metadata() {
    let root = OutputStyleExtension::default();
    let inline = OutputStyleExtension::inline_config();
    let fixed = OutputStyleExtension::with_style(DEFAULT_OUTPUT_STYLE, None).unwrap();
    let requirements = root.service_requirements();
    assert!(requirements.required.is_empty() && requirements.optional.is_empty());
    let root = definition(root.config_definition().unwrap());
    let inline = definition(inline.config_definition().unwrap());
    let actual = json!({
        "styles":OUTPUT_STYLES.map(|style| style.as_str()),
        "default":DEFAULT_OUTPUT_STYLE.as_str(),
        "definition":root,
        "requirements":{},
        "sharedDefinition":root == inline,
        "fixedDefinition":fixed.config_definition().map(definition),
    });
    eq(&actual, &reference()["metadata"], "outputStyle metadata");
}

#[test]
fn parsing_formatting_and_factory_validation() {
    for case in reference()["api"].as_array().unwrap() {
        let args = case["args"].as_array().unwrap();
        let result = match case["op"].as_str().unwrap() {
            "parse" => parse_output_style(args.first()).map(|style| json!(style.as_str())),
            "source" => {
                resolve_custom_output_style_source(args.first(), args.get(1)).map(|source| {
                    match source {
                        CustomOutputStyleSource::Inline(instructions) => {
                            json!({"kind":"inline","instructions":instructions})
                        }
                        CustomOutputStyleSource::File(path) => json!({"kind":"file","path":path}),
                    }
                })
            }
            "format" => parse_output_style(args.first())
                .and_then(|style| format_output_style_section(style, args.get(1)))
                .map(Value::String),
            "factory" => make_fixed(args).map(|_| Value::Null),
            op => panic!("unknown reference operation: {op}"),
        };
        eq(
            &captured(result),
            &expected(case),
            &felan_json::to_string(case),
        );
    }
}

fn make_fixed(args: &[Value]) -> Result<OutputStyleExtension> {
    OutputStyleExtension::with_style(
        parse_output_style(args.first())?,
        args.get(1).and_then(Value::as_str),
    )
}

#[tokio::test]
async fn activation_and_runtime_file_requests() {
    for case in reference()["activation"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let mut runner = Runner::new(|err| panic!("unexpected hook error: {}", err.error));
        let runtime = Arc::new(Runtime {
            case: case.clone(),
            reads: Mutex::default(),
        });
        let mode = case["mode"].as_str();
        let mut binding = Binding::new(runtime.clone(), Arc::new(Host));
        binding.agent_dir = case["agentDir"].as_str().unwrap_or("/agent").into();
        let actual = if mode == Some("raw") {
            let path = case["config"]["instructionsFile"].as_str().unwrap();
            load_output_style_instructions(runtime.as_ref(), &binding.agent_dir, path)
                .await
                .map(Value::String)
        } else {
            let extension = match mode {
                Some("portable") => OutputStyleExtension::inline_config(),
                Some("factory") => make_fixed(case["args"].as_array().unwrap()).unwrap(),
                _ => OutputStyleExtension::default(),
            };
            let overrides = [ConfigOverride {
                extension_id: "outputStyle".into(),
                values: case["config"].as_object().cloned().unwrap_or_default(),
                source: "settings.json.outputStyle".into(),
            }];
            match runner.load(&extension, &overrides, binding).await {
                Ok(LoadResult::Loaded) => {
                    let options = PromptOptions {
                        sections: case["sections"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .map(|(name, text)| (name.clone(), text.as_str().unwrap().to_owned()))
                            .collect(),
                        ..Default::default()
                    };
                    let mut event = BeforeAgentStart::new(
                        Trigger::User {
                            prompt: String::new(),
                            images: None,
                        },
                        options,
                        Arc::new(|_| Ok("Base".into())),
                    );
                    let original = event.system_prompt().unwrap();
                    let messages = runner
                        .before_agent_start(&mut event, &ExtensionContext::default())
                        .await;
                    assert!(messages.is_empty(), "{name}");
                    assert_eq!(event.system_prompt().unwrap(), original, "{name}");
                    assert!(event.options().force_system_prompt.is_none(), "{name}");
                    Ok(json!({"sections":event.options().sections,"reply":null}))
                }
                Ok(LoadResult::MissingService(_)) => {
                    panic!("unexpected service requirement: {name}")
                }
                Err(error) => Err(error),
            }
        };
        let mut hooks = vec![];
        if runner.has_handlers::<BeforeAgentStart>() {
            hooks.push("before_agent_start");
        }
        if runner.has_handlers::<TurnEnd>() {
            hooks.push("turn_end");
        }
        eq(&captured(actual), &expected(case), name);
        eq(&json!(hooks), &case["hooks"], name);
        eq(&json!(*runtime.reads.lock().unwrap()), &case["reads"], name);
    }
}

#[tokio::test(start_paused = true)]
async fn concise_savings_and_fail_open_reporters() {
    for case in reference()["savings"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let style = parse_output_style(case.get("style")).unwrap();
        let extension =
            OutputStyleExtension::with_style(style, Some("Custom response rules.")).unwrap();
        let mut runner = Runner::new(|err| panic!("unexpected hook error: {}", err.error));
        let mut binding = Binding::new(Arc::new(Runtime::default()), Arc::new(Host));
        let (sender, mut received) = mpsc::unbounded_channel();
        let reporter = case["reporter"].as_str();
        if reporter != Some("missing") {
            binding.automation.savings = Some(Arc::new(Reporter {
                sender,
                behavior: reporter.unwrap_or_default().into(),
            }));
        }
        assert!(matches!(
            runner.load(&extension, &[], binding).await.unwrap(),
            LoadResult::Loaded
        ));
        let mut event = TurnEnd {
            state: Default::default(),
            outcome: Outcome::Completed,
            turn_index: 0,
            message: case["message"].clone(),
            tool_results: vec![],
            message_entry_id: "entry".into(),
            tool_result_entry_ids: vec![],
        };
        let context = ExtensionContext {
            model: model(&case["model"]),
            ..Default::default()
        };
        let result = timeout(
            Duration::from_secs(60),
            runner.boundary(&mut event, &context, |_| {
                Box::pin(async { Ok(BoundaryPreview::default()) })
            }),
        )
        .await;
        let result = result
            .unwrap_or_else(|_| panic!("turn hook waited for reporter: {name}"))
            .unwrap();
        assert!(
            result.valid && result.state.entries.is_empty() && !result.state.should_continue,
            "{name}"
        );
        eq(&captured(Ok(Value::Null)), &expected(case), name);
        let reports = case["reports"].as_array().unwrap();
        for report in reports {
            let measurement = timeout(Duration::from_secs(60), received.recv())
                .await
                .unwrap_or_else(|_| panic!("missing report: {name}"))
                .unwrap();
            eq(&measurement, report, name);
        }
        assert!(
            timeout(Duration::from_secs(60), received.recv())
                .await
                .ok()
                .flatten()
                .is_none(),
            "unexpected extra report: {name}"
        );
    }
}

#[test]
fn two_session_runtimes_return_from_the_hook_before_shared_savings_finish() {
    use tokio::{runtime::Handle, sync::Semaphore};

    struct GatedReporter {
        start: std::sync::mpsc::Sender<tokio::runtime::Id>,
        permit: Semaphore,
        reports: Reporter,
    }
    #[async_trait]
    impl SavingsReporter for GatedReporter {
        async fn report(&self, m: SavingsMeasurement) -> Result<()> {
            self.start.send(Handle::current().id()).unwrap();
            self.permit.acquire().await.unwrap().forget();
            self.reports.report(m).await
        }
    }

    let all_cases = reference();
    let case = all_cases["savings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["reports"].as_array().unwrap().len() == 1)
        .unwrap();
    let (observed, starts) = std::sync::mpsc::channel();
    let (returned, hooks) = std::sync::mpsc::channel();
    let (sender, mut reports) = mpsc::unbounded_channel();
    let reporter = Arc::new(GatedReporter {
        start: observed,
        permit: Semaphore::new(0),
        reports: Reporter {
            sender,
            behavior: String::new(),
        },
    });
    let (stop_a, a_done) = tokio::sync::oneshot::channel();
    let (stop_b, b_done) = tokio::sync::oneshot::channel();
    let cap = Duration::from_secs(15);
    let threads = [a_done, b_done].map(|done| {
        let reporter = reporter.clone();
        let returned = returned.clone();
        let case = case.clone();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    timeout(cap, async {
                        let extension =
                            OutputStyleExtension::with_style(OutputStyle::Concise, None).unwrap();
                        let mut runner = Runner::new(|err| panic!("{}", err.error));
                        let mut binding =
                            Binding::new(Arc::new(Runtime::default()), Arc::new(Host));
                        binding.automation.savings = Some(reporter);
                        runner.load(&extension, &[], binding).await.unwrap();
                        let mut event = TurnEnd {
                            state: Default::default(),
                            outcome: Outcome::Completed,
                            turn_index: 0,
                            message: case["message"].clone(),
                            tool_results: vec![],
                            message_entry_id: "entry".into(),
                            tool_result_entry_ids: vec![],
                        };
                        let ctx = ExtensionContext {
                            model: model(&case["model"]),
                            ..Default::default()
                        };
                        runner
                            .boundary(&mut event, &ctx, |_| {
                                Box::pin(async { Ok(BoundaryPreview::default()) })
                            })
                            .await
                            .unwrap();
                        returned.send(Handle::current().id()).unwrap();
                        done.await.unwrap();
                    })
                    .await
                    .expect("savings must not stall the hook or outlive the test runtime");
                });
        })
    });
    let [a, b] = [(); 2].map(|()| hooks.recv_timeout(cap).unwrap());
    assert_ne!(a, b);
    let reported = [(); 2].map(|()| starts.recv_timeout(cap).unwrap());
    assert!(reported.contains(&a) && reported.contains(&b));
    assert!(matches!(
        reports.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    reporter.permit.add_permits(2);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            for _ in 0..2 {
                let report = timeout(cap, reports.recv()).await.unwrap().unwrap();
                eq(&report, &case["reports"][0], "two runtimes");
            }
        });
    stop_a.send(()).unwrap();
    stop_b.send(()).unwrap();
    for thread in threads {
        thread.join().unwrap();
    }
}

fn model(value: &Value) -> Option<Model> {
    let model = value.as_object()?;
    Some(serde_json::from_value(json!({
        "provider":model["provider"],"id":model["id"],"api":"test","name":"test model","baseUrl":"",
        "reasoning":false,"input":["text"],"contextWindow":4096,"maxTokens":1024,
        "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}
    })).unwrap())
}

struct Reporter {
    sender: mpsc::UnboundedSender<Value>,
    behavior: String,
}

#[async_trait]
impl SavingsReporter for Reporter {
    async fn report(&self, m: SavingsMeasurement) -> Result<()> {
        fn outcome(o: SavingsOutcome) -> Value {
            let t = o.tokens.unwrap();
            assert!(
                o.cost_usd.is_none()
                    && t.cache_read.is_none()
                    && t.cache_write.is_none()
                    && t.cache_write_1h.is_none()
            );
            json!({"model":o.model,"tokens":{"input":t.input,"output":t.output}})
        }
        assert!(matches!(m.category, SavingsCategory::OutputOptimization));
        assert!(matches!(m.kind, ComparisonKind::EstimatedBaseline));
        assert!(m.calls.is_none() && m.tool.is_none());
        self.sender.send(json!({"category":"output-optimization","operation":m.operation,
            "baseline":outcome(m.baseline),"actual":outcome(m.actual),
            "basis":{"kind":"estimated-baseline","method":m.method},"dimensions":{"techniques":m.techniques}
        })).unwrap();
        match self.behavior.as_str() {
            "pending" => std::future::pending().await,
            "reject" => {
                tokio::task::yield_now().await;
                Err("unavailable".into())
            }
            "throw" => Err("unavailable".into()),
            _ => Ok(()),
        }
    }
}

#[test]
fn package_metadata_and_attribution() {
    assert_eq!(env!("CARGO_PKG_NAME"), "felan-ext-output-style");
    assert_eq!(env!("CARGO_PKG_LICENSE"), "MIT");
    assert_eq!(
        env!("CARGO_PKG_REPOSITORY"),
        "https://github.com/felan-ai/felan"
    );
    assert_eq!(
        OutputStyleExtension::default().name(),
        "@felan-ai/ext-output-style"
    );
    let license = include_str!("../LICENSE");
    let notice = include_str!("../NOTICE");
    assert!(license.contains("MIT License"));
    assert!(notice.contains("original Felan code"));
    assert!(notice.contains("https://github.com/JuliusBrussee/caveman"));
    for text in [license, notice] {
        assert!(text.contains("Copyright (c) 2026 Julius Brussee"));
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn node_reference_is_current() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
    match Command::new("node").arg(script).status() {
        Ok(status) => assert!(status.success()),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            eprintln!("Skipping live output-style reference: Node is unavailable.")
        }
        Err(error) => panic!("could not run Node: {error}"),
    }
}

#[derive(Default)]
struct Runtime {
    case: Value,
    reads: Mutex<Vec<String>>,
}

#[async_trait]
impl AgentRuntime for Runtime {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        Path::new("/project")
    }
    fn logger(&self) -> &dyn Logger {
        unreachable!()
    }
    fn storage(&self, _: StorageScope) -> &dyn AgentRuntimeStorage {
        unreachable!()
    }
    async fn exec(
        &self,
        _: &str,
        _: &[String],
        _: &ExecOptions,
    ) -> felan_runtime::Result<ExecResult> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> felan_runtime::Result<ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, path: &Path, _: &FileReadOptions) -> felan_runtime::Result<Vec<u8>> {
        self.reads
            .lock()
            .unwrap()
            .push(path.to_str().unwrap().into());
        match self.case["failure"].as_str() {
            Some("missing") => Err(Error::System {
                code: "ENOENT".into(),
                message: "missing".into(),
            }),
            Some("denied") => Err(Error::message("Read denied by runtime")),
            _ => Ok(self.case["bytes"]
                .as_array()
                .map(|bytes| {
                    bytes
                        .iter()
                        .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
                        .collect()
                })
                .unwrap_or_else(|| b"  Runtime instructions.  ".to_vec())),
        }
    }
    async fn write_file(
        &self,
        _: &Path,
        _: &[u8],
        _: &FileWriteOptions,
    ) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn list_files(
        &self,
        _: &Path,
        _: &ListFilesOptions,
    ) -> felan_runtime::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> felan_runtime::Result<Vec<u8>> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> felan_runtime::Result<Option<String>> {
        unreachable!()
    }
}

struct Host;

#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        ExtensionContext::default()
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
