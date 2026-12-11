#![cfg(unix)]

#[path = "processing/control.rs"]
mod control;
#[path = "processing/scheduler.rs"]
mod scheduler;
mod worker_support;

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use felan_ext_memory::{
    contracts::{MemoryProcessingState, MemorySnapshot, SessionCheckpoint},
    local::{
        coordinator::{AttachmentOptions, CoordinatorOptions, LocalMemoryCoordinator},
        dreamer::{
            MaterializeInput, MemoryWorkerFactory, MemoryWorkerRequest, materialize_memory_input,
        },
        lease::{LocalMemoryLeaseOptions, acquire_local_memory_lease},
        run::{LocalMemoryRun, RunLocation, memory_run_usage},
        run_retention::prune_memory_runs,
    },
};
use felan_extension::{
    Mode, Result,
    automation::Release,
    services::{
        AssistantImages, Checkpoint, HistoryInfo, HistoryPage, HistoryScope, HostWorker,
        ImageModelInfo, ImagesContext, ModelCallOptions, ModelsService, Page, PageOptions,
        Revision, SessionRef, SessionResult, SessionsHistory, SettleMode, TextModelInfo,
        WorkerLauncher, WorkerOptions,
    },
};
use felan_models::{
    AssistantMessage, AssistantMessageEvent, AssistantMessageEventStream, CancellationToken,
    ContentBlock, Context, InputContent, Message, Model, ModelReference, StopReason, StreamFn,
    StreamOptions, SystemMessage, UserMessage, build_request,
};
use felan_runtime::{
    AgentRuntime, Classifier, ClassifierEvaluation, ClassifierQuestions, FileReadOptions,
    FileWriteOptions, HostAgentRuntime, HostAgentRuntimeOptions, PathAccess,
};
use serde_json::{Value, json};
use time::{OffsetDateTime, macros::datetime};
use worker_support::TestTranscript;

fn now() -> OffsetDateTime {
    datetime!(2026-01-02 03:04:05 UTC)
}
fn millis() -> i64 {
    now().unix_timestamp() * 1000
}
fn fixture() -> Value {
    felan_json::parse(include_str!("processing.json")).unwrap()
}

struct Scratch {
    path: PathBuf,
    runtime: Arc<dyn AgentRuntime>,
    _temp: tempfile::TempDir,
}
impl Scratch {
    fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("felan-memory-processing-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = temp.path().canonicalize().unwrap();
        let mut options = HostAgentRuntimeOptions::new(path.join("session"), path.join("agent"));
        options.path_access = PathAccess::Host;
        let runtime = Arc::new(HostAgentRuntime::new(&path, options).unwrap());
        Self {
            path,
            runtime,
            _temp: temp,
        }
    }
    fn location(&self, name: &str) -> RunLocation {
        RunLocation {
            project_directory: self.path.join(name).join("project"),
            session_directory: self.path.join(name).join("sessions"),
            project_key: "a".repeat(64),
            protected_run_ids: Vec::new(),
        }
    }
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recorded_processing_cases_match_live_typescript() {
    let oracle = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/processing-oracle.mjs");
    match Command::new("node").arg(oracle).status() {
        Ok(status) => assert!(status.success() || status.code() == Some(77)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: Node is absent")
        }
        Err(error) => panic!("Node: {error}"),
    }
}

#[derive(Default)]
struct History {
    entries: Vec<Value>,
    calls: Mutex<Vec<Value>>,
}
impl History {
    fn revision(&self, id: &str) -> Revision {
        Revision {
            session_id: id.into(),
            revision: "fixed".into(),
            branch: self
                .entries
                .last()
                .and_then(|entry| entry["id"].as_str())
                .map(str::to_owned),
        }
    }
}
#[async_trait]
impl SessionsHistory for History {
    fn current(&self) -> SessionRef {
        SessionRef {
            id: "a".into(),
            root: "a".into(),
            parent: None,
        }
    }
    async fn list(&self, _: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        Ok(Page {
            items: Vec::new(),
            next_cursor: None,
        })
    }
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        options: PageOptions,
    ) -> SessionResult<HistoryPage> {
        let at_wire = at
            .map(|at| json!({"sessionId":at.session_id,"revision":at.revision,"branch":at.branch}));
        self.calls
            .lock()
            .unwrap()
            .push(json!(["history", id, at_wire, options.limit]));
        Ok(HistoryPage {
            at: self.revision(id),
            entries: self.entries.clone(),
            started_at: None,
            next_cursor: None,
        })
    }
    async fn checkpoint(
        &self,
        id: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        self.calls.lock().unwrap().push(json!(["checkpoint", id]));
        Ok(Checkpoint {
            at: self.revision(id),
            byte_length: 0,
            transcript_digest: String::new(),
        })
    }
}

fn tree(path: &Path) -> Value {
    let mut result = json!({});
    for entry in fs::read_dir(path)
        .unwrap()
        .collect::<std::io::Result<Vec<_>>>()
        .unwrap()
    {
        let name = entry.file_name().into_string().unwrap();
        let kind = entry.file_type().unwrap();
        result[name] = if kind.is_dir() {
            tree(&entry.path())
        } else if kind.is_symlink() {
            json!("<symlink>")
        } else {
            json!(fs::read_to_string(entry.path()).unwrap())
        };
    }
    result
}

#[tokio::test]
async fn staged_evidence_matches_typescript() {
    let data = fixture();
    let base: MemorySnapshot = serde_json::from_value(data["base"].clone()).unwrap();
    let scratch = Scratch::new();
    for case in data["materialize"].as_array().unwrap() {
        let config = &case["config"];
        let directory = scratch.path.join(config["name"].as_str().unwrap());
        fs::create_dir(&directory).unwrap();
        let service = History {
            entries: data["entries"].as_array().unwrap().clone(),
            ..Default::default()
        };
        let checkpoints: Vec<SessionCheckpoint> =
            serde_json::from_value(config["checkpoints"].clone()).unwrap();
        let previous = config
            .get("previousCheckpoints")
            .cloned()
            .map(serde_json::from_value)
            .map(std::result::Result::unwrap)
            .unwrap_or_else(HashMap::new);
        let signal = CancellationToken::new();
        if config["cancelled"] == true {
            signal.cancel();
        }
        let result = materialize_memory_input(
            scratch.runtime.as_ref(),
            &service,
            MaterializeInput {
                staging_directory: &directory,
                checkpoints: &checkpoints,
                previous_checkpoints: &previous,
                base_snapshot: &base,
                max_input_bytes: config["maxInputBytes"].as_u64().unwrap_or(10 * 1024 * 1024)
                    as usize,
                max_transcript_bytes: config["maxTranscriptBytes"]
                    .as_u64()
                    .map(|limit| limit as usize),
                max_sessions: config["maxSessions"]
                    .as_u64()
                    .map_or(usize::MAX, |limit| limit as usize),
                signal: &signal,
                now: now(),
            },
        )
        .await;
        let actual = match result {
            Ok(value) => json!({"value":value}),
            Err(error) => json!({"error":error.to_string()}),
        };
        assert_eq!(
            felan_json::to_string(&actual),
            felan_json::to_string(&case["result"]),
            "{}",
            config["name"]
        );
        assert_eq!(
            json!(*service.calls.lock().unwrap()),
            case["calls"],
            "{}",
            config["name"]
        );
        assert_eq!(tree(&directory), case["files"], "{}", config["name"]);
    }
}

fn normalize_journal(text: &str, root: &Path, run_id: &str) -> String {
    let mut result = text
        .replace(root.to_str().unwrap(), "<root>")
        .replace(run_id, "<run>");
    for (index, line) in text.lines().skip(1).enumerate() {
        let entry = felan_json::parse(line).unwrap();
        let raw_id = entry["id"].as_str().unwrap();
        for field in ["id", "parentId"] {
            result = result.replace(
                &format!("\"{field}\":\"{raw_id}\""),
                &format!("\"{field}\":\"entry-{}\"", index + 1),
            );
        }
    }
    result
}

#[tokio::test]
async fn run_records_and_reconciliation_match_typescript() {
    let data = fixture();
    let checkpoint: SessionCheckpoint =
        serde_json::from_value(data["materialize"][0]["config"]["checkpoints"][0].clone()).unwrap();
    let scratch = Scratch::new();
    for case in data["runs"].as_array().unwrap() {
        let operation = case["operation"].as_str().unwrap();
        let location = scratch.location(operation);
        let mut run = LocalMemoryRun::create(
            scratch.runtime.clone(),
            location.clone(),
            &scratch.path.join(operation),
            vec![checkpoint.clone()],
            data["base"]["fingerprint"].as_str().unwrap(),
            now,
        )
        .await
        .unwrap();
        run.record(json!({"phase":"validate"})).await.unwrap();
        match operation {
            "finish" => run
                .finish(
                    "failed",
                    Some("Broken link: pages/a.md; apiKey=sample-value Bearer sample-access-token"),
                    now(),
                )
                .await
                .unwrap(),
            "abandoned" => {
                LocalMemoryRun::reconcile_abandoned(scratch.runtime.as_ref(), &location, &[], now())
                    .await
                    .unwrap()
            }
            operation => {
                let status = match operation {
                    "success-reconcile" => "success",
                    "failed-reconcile" => "failure",
                    _ => "cancelled",
                };
                let outcome = json!({"runId":run.session_id(),"status":status,"at":data["now"]});
                for _ in 0..2 {
                    LocalMemoryRun::reconcile(scratch.runtime.as_ref(), &location, &outcome, now())
                        .await
                        .unwrap();
                }
            }
        }
        let manifest = fs::read_to_string(run.directory.join("manifest.json"))
            .unwrap()
            .replace(scratch.path.to_str().unwrap(), "<root>")
            .replace(run.session_id(), "<run>");
        assert_eq!(manifest, case["manifest"].as_str().unwrap(), "{operation}");
        assert_eq!(
            normalize_journal(
                &fs::read_to_string(&run.session_path).unwrap(),
                &scratch.path,
                run.session_id()
            ),
            case["journal"].as_str().unwrap(),
            "{operation}"
        );
        assert_eq!(entries(&run.directory), case["files"], "{operation}");
    }
    let usage = memory_run_usage(data["usageEntries"].as_array().unwrap());
    assert_eq!(
        felan_json::serialize(&usage).unwrap(),
        felan_json::to_string(&data["usage"])
    );
    assert!(memory_run_usage(&[]).is_none());
}

#[tokio::test]
async fn run_reconciliation_and_append_failures_match_typescript() {
    let data = fixture();
    let scratch = Scratch::new();
    for case in data["unsafeRuns"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let location = scratch.location(name);
        let mut run = LocalMemoryRun::create(
            scratch.runtime.clone(),
            location.clone(),
            &scratch.path.join(name),
            vec![
                serde_json::from_value(data["materialize"][0]["config"]["checkpoints"][0].clone())
                    .unwrap(),
            ],
            data["base"]["fingerprint"].as_str().unwrap(),
            now,
        )
        .await
        .unwrap();
        let manifest = run.directory.join("manifest.json");
        let path = &run.session_path;
        let before = fs::read(&manifest).unwrap();
        let outcome = json!({"runId":run.session_id(),"status":"failure","at":data["now"]});
        let reconcile =
            || LocalMemoryRun::reconcile(scratch.runtime.as_ref(), &location, &outcome, now());
        let result = match name {
            "ownership" => {
                let content = fs::read_to_string(path).unwrap();
                let header = content.lines().next().unwrap();
                let mut results = Vec::new();
                for replacement in [header.to_owned(), format!("{header}\n")] {
                    fs::write(path, &replacement).unwrap();
                    let error = reconcile().await.unwrap_err();
                    results.push(json!({"error":error.to_string(),"unchanged":fs::read_to_string(path).unwrap() == replacement}));
                }
                json!(results)
            }
            "oversized" => {
                fs::OpenOptions::new()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .set_len(17 * 1024 * 1024)
                    .unwrap();
                let error = reconcile().await.unwrap_err();
                json!({"error":error.to_string(),"size":fs::metadata(path).unwrap().len()})
            }
            "append-failure" => {
                let path = path.clone();
                let saved = path.with_extension("saved");
                let content = fs::read(&path).unwrap();
                fs::rename(&path, &saved).unwrap();
                fs::create_dir(&path).unwrap();
                let first = run.record(json!({"phase":"validate"})).await.unwrap_err();
                fs::remove_dir(&path).unwrap();
                fs::rename(&saved, &path).unwrap();
                let second = run.record(json!({"phase":"publish"})).await.unwrap_err();
                json!({"rejected":true,"sticky":first.to_string() == second.to_string(),"noAppend":fs::read(&path).unwrap() == content})
            }
            _ => panic!("unknown case: {name}"),
        };
        assert_eq!(
            json!({"result":result,"manifestUnchanged":fs::read(manifest).unwrap() == before}),
            json!({"result":case["result"],"manifestUnchanged":case["manifestUnchanged"]}),
            "{name}"
        );
    }
}

fn entries(path: &Path) -> Value {
    fs::read_dir(path).map_or(Value::Null, |entries| {
        let mut names = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        json!(names)
    })
}

#[tokio::test]
async fn run_retention_matches_typescript() {
    let scratch = Scratch::new();
    let id = |index: usize| format!("00000000-0000-4000-8000-{index:012}");
    for case in fixture()["retention"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let mut location = scratch.location(name);
        location.protected_run_ids =
            serde_json::from_value(case["protectedRunIds"].clone()).unwrap();
        let runs = location.project_directory.join("runs");
        if name != "missing" {
            fs::create_dir_all(&location.session_directory).unwrap();
            let ordinary = [
                "completed",
                "failed",
                "blocked",
                "cancelled",
                "interrupted",
                "started",
                "worker_completed",
                "completed",
                "completed",
            ];
            let statuses = if name == "default-limit" {
                &vec!["completed"; 54][..]
            } else {
                &ordinary[..]
            };
            for (index, status) in statuses.iter().enumerate() {
                let id = id(index);
                let directory = runs.join(&id);
                fs::create_dir_all(directory.join("workspace")).unwrap();
                fs::write(directory.join("workspace/saved.md"), "staged").unwrap();
                let filename = format!("{id}.jsonl");
                let key = if index == 8 {
                    "foreign"
                } else {
                    &location.project_key
                };
                let time = "2026-01-02T03:04:05.000Z";
                let metadata = json!({"version":1,"kind":"memory","sessionId":id,"projectKey":key,"sessionFile":filename,
                    "startedAt":time,"finishedAt":format!("2026-01-02T03:04:05.{index:03}Z"),"status":status});
                let manifest = if name == "malformed-manifest" && index == 0 {
                    "{malformed".to_owned()
                } else {
                    felan_json::to_string(&metadata) + "\n"
                };
                fs::write(directory.join("manifest.json"), manifest).unwrap();
                if name == "removed-workspace" && index == 0 {
                    fs::remove_dir_all(directory.join("workspace")).unwrap();
                }
                let mut journal = felan_json::to_string(
                    &json!({"type":"session","id":id,"timestamp":time,"version":3,"cwd":"/fixture"}),
                ) + "\n";
                if index != 7 || name == "default-limit" {
                    journal += &felan_json::to_string(
                        &json!({"type":"custom","id":"entry","parentId":null,"timestamp":time,"customType":"felan-memory-run","data":metadata}),
                    );
                    journal += "\n";
                }
                fs::write(location.session_directory.join(filename), journal).unwrap();
            }
            if name == "unsafe-entry" {
                std::os::unix::fs::symlink(
                    location.session_directory.join(format!("{}.jsonl", id(0))),
                    runs.join(id(0)).join("link"),
                )
                .unwrap();
            }
        }
        let actual = prune_memory_runs(
            scratch.runtime.as_ref(),
            &location,
            case["maxCompletedRuns"].as_u64().unwrap_or(50) as usize,
        )
        .await
        .unwrap();
        assert_eq!(json!(actual), case["result"], "{name}");
        assert_eq!(entries(&runs), case["runs"], "{name}");
        assert_eq!(
            entries(&location.session_directory),
            case["sessions"],
            "{name}"
        );
    }
}

struct ScriptedModel {
    model: Model,
    result: Arc<Mutex<Value>>,
    journal_case: Option<bool>,
    classifier: Option<ScriptedClassifier>,
    hold: Option<Arc<WorkerHold>>,
}

#[derive(Default)]
struct WorkerHold {
    entered: CancellationToken,
    release: CancellationToken,
}

struct ScriptedClassifier {
    case: String,
    calls: Mutex<Vec<Value>>,
}

#[async_trait]
impl Classifier for ScriptedClassifier {
    fn can_evaluate(&self, state: &Value, questions: &ClassifierQuestions) -> bool {
        self.calls
            .lock()
            .unwrap()
            .push(json!(["capacity", state, questions]));
        let items = state["items"].as_array().unwrap();
        if self.case == "guided-edge" {
            items.len() <= 16 && !items.iter().any(|item| item["content"] == "unfit")
        } else {
            items.len() <= 2
        }
    }

    async fn classify(
        &self,
        state: &Value,
        questions: &ClassifierQuestions,
        _: Option<&CancellationToken>,
    ) -> felan_runtime::Result<ClassifierEvaluation> {
        self.calls
            .lock()
            .unwrap()
            .push(json!(["classify", state, questions]));
        if self.case == "classifier-offline" {
            return Err(felan_runtime::Error::message("Offline"));
        }
        let choice = if self.case == "all-inspect" {
            "inspect"
        } else {
            "noise"
        };
        let answers = questions
            .keys()
            .enumerate()
            .map(|(index, key)| {
                let answer = match state["items"][index]["content"].as_str() {
                    Some("unexpected") => json!({"type":"bool","probability":0.99}),
                    Some("uncertain") => json!({"type":"choice","choice":choice,"confidence":0.5}),
                    _ => json!({"type":"choice","choice":choice,"confidence":0.99}),
                };
                (key.clone(), answer)
            })
            .collect::<serde_json::Map<_, _>>();
        Ok(serde_json::from_value(json!({"answers":answers,"metadata":{"usage":{"requests":1,"inputTokens":10,"outputTokens":2,"costUsd":0.001},"elapsedMs":16}})).unwrap())
    }
}
impl StreamFn for ScriptedModel {
    fn stream(
        &self,
        model: &Model,
        context: &Context,
        options: StreamOptions,
    ) -> Result<AssistantMessageEventStream> {
        let body = felan_json::to_string(&build_request(model, context, &options)?);
        let mut result = self.result.lock().unwrap();
        let first = if self.journal_case.is_some() {
            let requests = result["requests"].as_array_mut().unwrap();
            requests.push(body.into());
            requests.len() == 1
        } else {
            result["body"] = body.into();
            false
        };
        let failed = !first && result["provider-error"] == true;
        let (send, receive) = AssistantMessageEventStream::channel();
        let message = AssistantMessage {
            role: Default::default(),
            content: vec![ContentBlock::Text {
                text: if first { "Check notes." } else { "Ready." }.into(),
                text_signature: None,
            }],
            api: model.api.clone(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            usage: Default::default(),
            stop_reason: if failed {
                StopReason::Error
            } else {
                StopReason::Stop
            },
            timestamp: millis(),
            response_id: None,
            response_model: None,
            raw_stop_reason: None,
            provider_thinking_level: None,
            thinking_level: None,
            diagnostics: None,
            deferred: None,
            error_message: failed
                .then(|| "Provider failed apiKey=sample-value Bearer sample-access-token".into()),
            end_turn: None,
            duration_ms: None,
        };
        send.push(AssistantMessageEvent::Done {
            reason: StopReason::Stop,
            message,
        });
        Ok(receive)
    }
}

#[async_trait]
impl ModelsService for ScriptedModel {
    fn classifier(&self) -> Option<&dyn Classifier> {
        self.classifier
            .as_ref()
            .map(|classifier| classifier as &dyn Classifier)
    }

    async fn get_available(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        let models = self
            .result
            .lock()
            .unwrap()
            .get("available")
            .map(|list| serde_json::from_value::<Vec<Model>>(list.clone()).unwrap());
        Ok(models
            .as_deref()
            .unwrap_or(std::slice::from_ref(&self.model))
            .iter()
            .map(|model| TextModelInfo {
                id: model.id.clone(),
                name: model.name.clone(),
                api: model.api.clone(),
                provider: model.provider.clone(),
                input: model.input.clone(),
                cost: model.cost.clone(),
                reasoning: model.reasoning,
                thinking_level_map: None,
                context_window: model.context_window,
                max_tokens: model.max_tokens,
            })
            .collect())
    }

    async fn complete_simple(
        &self,
        reference: &ModelReference,
        ctx: Context,
        opts: ModelCallOptions,
    ) -> Result<AssistantMessage> {
        self.stream_simple(reference, ctx, opts).result().await
    }
    fn stream_simple(
        &self,
        _: &ModelReference,
        ctx: Context,
        _: ModelCallOptions,
    ) -> AssistantMessageEventStream {
        self.stream(&self.model, &ctx, StreamOptions::default())
            .unwrap()
    }
    async fn get_available_images(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>> {
        Ok(vec![])
    }
    async fn generate_images(
        &self,
        _: &ModelReference,
        _: ImagesContext,
        _: Option<&CancellationToken>,
    ) -> Result<AssistantImages> {
        Err("Images unavailable".into())
    }
}

struct Launcher;
#[async_trait]
impl WorkerLauncher for Launcher {
    async fn open(&self, _: WorkerOptions) -> Result<Arc<dyn HostWorker>> {
        Err("The test worker factory opens the scripted worker directly".into())
    }
}
struct Factory {
    model: Arc<ScriptedModel>,
}
#[async_trait]
impl MemoryWorkerFactory for Factory {
    async fn open(
        &self,
        _: &dyn WorkerLauncher,
        req: MemoryWorkerRequest,
    ) -> Result<Arc<dyn HostWorker>> {
        if self.model.journal_case.is_some() {
            self.model.result.lock().unwrap()["staging"] =
                tree(&req.runtime.cwd().join(".dreaming/input"));
        }
        if self.model.journal_case.is_none() {
            let cases = fixture();
            let cwd = req.runtime.cwd();
            fs::write(cwd.join(".memory/inside.md"), "inside marker").unwrap();
            let outside = cwd.parent().unwrap().join("outside.md");
            fs::write(&outside, "outside marker").unwrap();
            for (name, target, recorded) in [
                ("internal", Path::new("inside.md"), "inside marker"),
                ("external", outside.as_path(), "outside marker"),
            ] {
                let relative = format!(".memory/{name}.md");
                let path = cwd.join(&relative);
                std::os::unix::fs::symlink(target, &path).unwrap();
                assert_eq!(cases["symlinks"][name]["value"], recorded);
                assert_eq!(
                    req.runtime
                        .read_file(Path::new(&relative), &FileReadOptions::default())
                        .await
                        .unwrap_err()
                        .to_string(),
                    "Memory dream paths cannot include symlinks"
                );
                fs::remove_file(path).unwrap();
            }
            fs::remove_file(cwd.join(".memory/inside.md")).unwrap();
            fs::remove_file(outside).unwrap();
        }
        let stale = Path::new(".memory/pages/project/stale.md");
        req.runtime
            .mkdir(stale.parent().unwrap(), true)
            .await
            .map_err(|error| error.to_string())?;
        req.runtime
            .write_file(stale, b"obsolete", &Default::default())
            .await
            .map_err(|error| error.to_string())?;
        let tool = &req.custom_tools[0].tool;
        let result = tool
            .execute("remove", json!({"path":stale}), &req.signal, &|_| {})
            .await?;
        let denied = req
            .runtime
            .read_file(Path::new("outside.md"), &FileReadOptions::default())
            .await
            .unwrap_err();
        self.model
            .result
            .lock()
            .unwrap()
            .as_object_mut()
            .unwrap()
            .extend(
                json!({"settings":req.settings,"allowed":req.allowed_tools,"model":req.model,
            "thinking":req.thinking_level,"tool":result,"denied":{"error":denied.to_string()}})
                .as_object()
                .unwrap()
                .clone(),
            );
        Ok(Arc::new(Worker {
            transcript: TestTranscript::new(&req, "off", now),
            req,
            model: self.model.clone(),
            active: Mutex::default(),
            messages: Mutex::default(),
            listener: Arc::default(),
        }))
    }
}
type Listener = Arc<dyn Fn(&Value) + Send + Sync>;

struct Worker {
    transcript: TestTranscript,
    req: MemoryWorkerRequest,
    model: Arc<ScriptedModel>,
    active: Mutex<Vec<String>>,
    messages: Mutex<Vec<Value>>,
    listener: Arc<Mutex<Option<Listener>>>,
}
#[async_trait]
impl HostWorker for Worker {
    async fn abort(&self) -> Result<()> {
        Ok(())
    }
    async fn bind_extensions(&self, mode: Mode) -> Result<()> {
        assert!(matches!(mode, Mode::Print));
        self.model.result.lock().unwrap()["mode"] = "print".into();
        Ok(())
    }
    fn active_tools(&self) -> Result<Vec<String>> {
        Ok(self.active.lock().unwrap().clone())
    }
    fn set_active_tools(&self, names: Vec<String>) -> Result<()> {
        *self.active.lock().unwrap() = names;
        Ok(())
    }
    fn messages(&self) -> Result<Vec<Value>> {
        Ok(self.messages.lock().unwrap().clone())
    }
    fn transcript_entries(&self) -> Result<Arc<Vec<Arc<Value>>>> {
        self.transcript.entries()
    }
    fn append_custom_entry(&self, custom_type: &str, data: Option<Value>) -> Result<()> {
        self.transcript.append_custom(custom_type, data)
    }
    fn thinking_level(&self) -> Result<String> {
        Ok("off".into())
    }
    async fn prompt(&self, prompt: &str) -> Result<()> {
        let user = UserMessage {
            role: Default::default(),
            content: InputContent::Text(prompt.into()),
            timestamp: millis(),
        };
        let mut ctx = Context {
            messages: vec![
                Message::System(SystemMessage {
                    role: Default::default(),
                    content: InputContent::Text(self.req.append_system_prompt.join("\n")),
                    sections: None,
                    tools_added: Some(
                        self.req
                            .custom_tools
                            .iter()
                            .map(|tool| tool.tool.declaration().clone())
                            .collect(),
                    ),
                    tools_removed: None,
                    timestamp: millis(),
                }),
                Message::User(user.clone()),
            ],
            ..Default::default()
        };
        let system = json!({"role":"system","content":self.req.append_system_prompt.join("\n"),
            "timestamp":millis(),"toolsAdded":self.req.custom_tools.iter().map(|t| t.tool.declaration()).collect::<Vec<_>>()});
        let user = json!(user);
        self.transcript.append_message(system.clone());
        self.transcript.append_message(user.clone());
        self.messages.lock().unwrap().extend([system, user]);
        let response = self
            .model
            .stream(&self.model.model, &ctx, StreamOptions::default())?
            .result()
            .await?;
        self.turn(&response);
        if let Some(interrupted) = self.model.journal_case {
            tokio::task::yield_now().await;
            self.model.result.lock().unwrap()["midRun"] =
                fs::read_to_string(&self.req.transcript_path)
                    .unwrap()
                    .into();
            if let Some(hold) = &self.model.hold {
                hold.entered.cancel();
                hold.release.cancelled().await;
            }
            if interrupted {
                return Err("Memory worker stopped between turns".into());
            }
            ctx.messages.push(Message::Assistant(Box::new(response)));
            let response = self
                .model
                .stream(&self.model.model, &ctx, StreamOptions::default())?
                .result()
                .await?;
            self.turn(&response);
        }
        self.req
            .runtime
            .write_file(
                Path::new(".memory/summary.md"),
                b"# Memory summary\n\nPublished summary.\n",
                &FileWriteOptions::default(),
            )
            .await
            .map_err(|error| error.to_string())
    }
    fn subscribe(&self, listener: Listener) -> Result<Release> {
        *self.listener.lock().unwrap() = Some(listener);
        let slot = self.listener.clone();
        Ok(Box::new(move || {
            slot.lock().unwrap().take();
        }))
    }
    async fn dispose(&self) -> Result<()> {
        self.model.result.lock().unwrap()["disposed"] = true.into();
        Ok(())
    }
}

impl Worker {
    fn turn(&self, response: &AssistantMessage) {
        let response = json!(response);
        self.transcript.append_message(response.clone());
        self.messages.lock().unwrap().push(response);
        let listener = self.listener.lock().unwrap().clone().unwrap();
        listener(&json!({"type":"turn_end"}));
    }
}

#[tokio::test]
async fn scripted_dream_requests_match_typescript_and_publish() {
    let data = fixture();
    let model: Model = serde_json::from_value(data["model"].clone()).unwrap();
    for case in data["dreams"].as_array().unwrap() {
        let scratch = Scratch::new();
        let agent_dir = scratch.path.join("agent");
        let mut options = CoordinatorOptions::new(agent_dir);
        options.recover = false;
        options.now = now;
        let coordinator = LocalMemoryCoordinator::new(options).unwrap();
        let recorded = Arc::new(Mutex::new(match case.get("selection") {
            Some(config) => json!({"available":config["available"]}),
            None => json!({}),
        }));
        let script = Arc::new(ScriptedModel {
            model: model.clone(),
            result: recorded.clone(),
            journal_case: None,
            classifier: None,
            hold: None,
        });
        let no_model = case["name"] == "empty-scope";
        let attachment = coordinator
            .attach(AttachmentOptions {
                runtime: scratch.runtime.clone(),
                sessions: Arc::new(History {
                    entries: data["entries"].as_array().unwrap().clone(),
                    ..Default::default()
                }),
                workers: Some(Arc::new(Launcher)),
                models: Some(script.clone()),
                worker_factory: Some(Arc::new(Factory { model: script })),
                persistent: false,
                scheduling: true,
                unavailable_reason: None,
                selected_model: case.get("selection").map(|selection| {
                    serde_json::from_value(selection["selected"].clone()).unwrap()
                }),
                scoped_models: no_model.then(Vec::new),
            })
            .unwrap();
        let project = &scratch.path;
        let checkpoint: SessionCheckpoint =
            serde_json::from_value(data["materialize"][0]["config"]["checkpoints"][0].clone())
                .unwrap();
        attachment
            .record_checkpoint(project, checkpoint)
            .await
            .unwrap();
        if !no_model {
            let directory = attachment.canonical_directory(project).await.unwrap();
            let mut other = acquire_local_memory_lease(
                scratch.runtime.clone(),
                directory.parent().unwrap(),
                LocalMemoryLeaseOptions::default(),
            )
            .await
            .unwrap()
            .unwrap();
            let status = attachment.run_now(project).await.unwrap();
            assert_eq!(status.status.state, MemoryProcessingState::Blocked);
            assert_eq!(
                status.status.message.as_deref(),
                Some("Another Felan Code process owns the memory writer")
            );
            assert_eq!(status.consecutive_failures, Some(0));
            assert_eq!(status.status.pending_checkpoints, 1);
            other.release().await.unwrap();
        }
        let status = attachment.run_now(project).await.unwrap();
        if no_model {
            assert_eq!(status.status.state, MemoryProcessingState::Blocked);
            assert_eq!(
                status.status.message.as_deref(),
                Some("Low-tier memory model is unavailable; evidence remains pending")
            );
            assert_eq!(status.status.pending_checkpoints, 1);
        } else {
            assert_eq!(
                status.status.state,
                MemoryProcessingState::Idle,
                "{status:?}"
            );
            assert_eq!(status.status.pending_checkpoints, 0, "{status:?}");
            let directory = attachment.canonical_directory(project).await.unwrap();
            assert!(
                fs::read_to_string(directory.join("summary.md"))
                    .unwrap()
                    .contains("Published summary.")
            );
        }
        assert_eq!(status.consecutive_failures, Some(0));
        let actual = recorded.lock().unwrap().clone();
        for (key, value) in case["recorded"].as_object().unwrap() {
            assert_eq!(&actual[key], value, "{}: {key}", case["name"]);
        }
        coordinator.settle(SettleMode::Force).await.unwrap();
        attachment.detach().await.unwrap();
    }
}

#[tokio::test]
async fn worker_turns_flush_and_classifier_guidance_matches_typescript() {
    let data = fixture();
    let model: Model = serde_json::from_value(data["model"].clone()).unwrap();
    for case in data["journalCases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if name == "control-active" {
            continue;
        }
        let scratch = Scratch::new();
        let project = scratch.path.join(format!("journal-{name}"));
        fs::create_dir(&project).unwrap();
        let agent_dir = project.join("agent");
        let mut options = CoordinatorOptions::new(agent_dir.clone());
        options.recover = false;
        options.now = now;
        let coordinator = LocalMemoryCoordinator::new(options).unwrap();
        let recorded = Arc::new(Mutex::new(
            json!({"requests":[], "provider-error":name == "provider-error"}),
        ));
        let model = Arc::new(ScriptedModel {
            model: model.clone(),
            result: recorded.clone(),
            journal_case: Some(name == "interrupted"),
            classifier: (!matches!(
                name,
                "complete" | "interrupted" | "stale-holder" | "provider-error"
            ))
            .then(|| ScriptedClassifier {
                case: name.into(),
                calls: Mutex::default(),
            }),
            hold: None,
        });
        let attachment = coordinator
            .attach(AttachmentOptions {
                runtime: scratch.runtime.clone(),
                sessions: Arc::new(History {
                    entries: case["journalEntries"].as_array().unwrap().clone(),
                    ..Default::default()
                }),
                workers: Some(Arc::new(Launcher)),
                models: Some(model.clone()),
                worker_factory: Some(Arc::new(Factory {
                    model: model.clone(),
                })),
                persistent: false,
                scheduling: true,
                unavailable_reason: None,
                selected_model: None,
                scoped_models: None,
            })
            .unwrap();
        let checkpoint = serde_json::from_value(case["cursor"].clone()).unwrap();
        attachment
            .record_checkpoint(&project, checkpoint)
            .await
            .unwrap();
        let lease = if name == "stale-holder" {
            let canonical = attachment.canonical_directory(&project).await.unwrap();
            let root = canonical.parent().unwrap();
            let lease = acquire_local_memory_lease(
                scratch.runtime.clone(),
                root,
                LocalMemoryLeaseOptions::default(),
            )
            .await
            .unwrap()
            .unwrap();
            let blocked = attachment.run_now(&project).await.unwrap().status;
            assert_eq!(
                json!({"state":blocked.state,"message":blocked.message,"pending":blocked.pending_checkpoints,"oldCurrent":lease.verify().await.unwrap()}),
                case["takeover"]["before"]
            );
            let stale = (OffsetDateTime::now_utc().unix_timestamp() - 86400) as f64 * 1000.0;
            for file in ["writer.lock", "writer.gate.lock"] {
                scratch
                    .runtime
                    .files()
                    .unwrap()
                    .touch(&root.join(file), stale)
                    .await
                    .unwrap();
            }
            Some(lease)
        } else {
            None
        };
        let status = attachment.run_now(&project).await.unwrap();
        if let Some(mut lease) = lease {
            assert_eq!(
                !lease.verify().await.unwrap(),
                case["takeover"]["oldFenced"]
            );
            lease.release().await.unwrap();
        }
        assert_eq!(
            json!(status.status.state),
            case["state"],
            "{name}: {status:?}"
        );
        assert_eq!(
            json!(status.status.pending_checkpoints),
            case["pending"],
            "{name}"
        );
        coordinator.settle(SettleMode::Force).await.unwrap();
        attachment.detach().await.unwrap();
        let run_id = status.last_run_id.unwrap();
        assert_eq!(uuid::Uuid::parse_str(&run_id).unwrap().get_version_num(), 7);
        let memory = agent_dir.join("sessions/memory");
        let mut paths = fs::read_dir(memory).unwrap();
        let path = paths.next().unwrap().unwrap().path();
        assert!(paths.next().is_none());
        let key = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
            project.as_os_str().as_encoded_bytes(),
        ));
        let journal =
            |text| normalize_journal(text, &scratch.path, &run_id).replace(&key, "<project>");
        let recorded = recorded.lock().unwrap();
        let calls = model
            .classifier
            .as_ref()
            .map(|classifier| classifier.calls.lock().unwrap().clone())
            .unwrap_or_default();
        let actual_calls = if name == "guided-edge" {
            json!(hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
                felan_json::to_string(&json!(calls))
            )))
        } else {
            json!(calls)
        };
        assert_eq!(
            felan_json::to_string(&actual_calls),
            felan_json::to_string(&case["classifierCalls"]),
            "{name}: classifier calls"
        );
        assert_eq!(
            recorded["staging"], case["staging"],
            "{name}: evidence files"
        );
        assert_eq!(recorded["requests"], case["requests"], "{name}: requests");
        assert_eq!(
            journal(recorded["midRun"].as_str().unwrap()),
            case["midRun"].as_str().unwrap(),
            "{name}: between turns"
        );
        let actual_journal = journal(&fs::read_to_string(path).unwrap());
        let expected_journal = case["journal"].as_str().unwrap();
        assert!(
            actual_journal == expected_journal,
            "{name}: final journal differs at line {}",
            actual_journal
                .split('\n')
                .zip(expected_journal.split('\n'))
                .take_while(|(a, b)| a == b)
                .count()
                + 1
        );
        let manifest = fs::read_to_string(
            agent_dir
                .join("memory/v1/projects")
                .join(&key)
                .join("runs")
                .join(&run_id)
                .join("manifest.json"),
        )
        .unwrap();
        assert_eq!(
            manifest
                .replace(scratch.path.to_str().unwrap(), "<root>")
                .replace(&run_id, "<run>")
                .replace(&key, "<project>"),
            case["manifest"].as_str().unwrap(),
            "{name}: manifest"
        );
    }
}
