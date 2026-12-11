use std::{
    env, fs,
    future::pending,
    io::{Write, stdout},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use super::worker_support::TestTranscript;
use async_trait::async_trait;
use felan_ext_memory::{
    contracts::{MemoryProcessingState, SessionCheckpoint},
    local::{
        coordinator::{AttachmentOptions, CoordinatorOptions, LocalMemoryCoordinator},
        dreamer::{MemoryWorkerFactory, MemoryWorkerRequest},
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
    AssistantMessage, AssistantMessageEventStream, CancellationToken, Context, Model,
    ModelReference,
};
use felan_runtime::{FileWriteOptions, HostAgentRuntime, HostAgentRuntimeOptions, PathAccess};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

#[path = "runtime.rs"]
mod runtime;

const FIRST_TURN: &str = "First fixture turn.";
const SECOND_TURN: &str = "Second fixture turn.";
static NOW: OnceLock<OffsetDateTime> = OnceLock::new();

fn now() -> OffsetDateTime {
    *NOW.get().unwrap()
}

#[derive(Deserialize)]
struct Input {
    checkpoint: SessionCheckpoint,
    entries: Vec<Value>,
    model: Model,
    summary: String,
}

pub async fn run() {
    let root = PathBuf::from(env::var_os("FELAN_CRASH_PROJECT").unwrap());
    let agent = PathBuf::from(env::var_os("FELAN_AGENT_DIR").unwrap());
    let sandbox = env::current_dir().unwrap();
    assert!(sandbox.starts_with("/tmp") || sandbox.starts_with("/private/tmp"));
    assert!(root.starts_with(&sandbox) && agent.starts_with(&sandbox));
    let input = fs::read_to_string(env::var_os("FELAN_CRASH_INPUT").unwrap()).unwrap();
    let input: Arc<Input> =
        Arc::new(serde_json::from_value(felan_json::parse(&input).unwrap()).unwrap());
    let action = env::var("FELAN_CRASH_ACTION").unwrap();
    let boundary = env::var("FELAN_CRASH_BOUNDARY").unwrap();
    let seconds = env::var("FELAN_CRASH_NOW").unwrap().parse().unwrap();
    NOW.set(OffsetDateTime::from_unix_timestamp(seconds).unwrap())
        .unwrap();
    let mut options = HostAgentRuntimeOptions::new(agent.join("storage"), &agent);
    options.path_access = PathAccess::Host;
    options.agent_dir = Some(agent.clone());
    let runtime = Arc::new(runtime::CrashRuntime {
        host: HostAgentRuntime::new(&root, options).unwrap(),
        boundary: if action == "crash" {
            boundary
        } else {
            String::new()
        },
    });
    let mut options = CoordinatorOptions::new(agent);
    options.recover = false;
    options.now = now;
    let coordinator = LocalMemoryCoordinator::new(options).unwrap();
    let attachment = coordinator
        .attach(AttachmentOptions {
            runtime,
            sessions: input.clone(),
            workers: Some(input.clone()),
            models: Some(input.clone()),
            worker_factory: Some(input.clone()),
            persistent: false,
            scheduling: action != "recover",
            unavailable_reason: None,
            selected_model: None,
            scoped_models: None,
        })
        .unwrap();
    match action.as_str() {
        "crash" | "seed-failure" => attachment
            .record_checkpoint(&root, input.checkpoint.clone())
            .await
            .unwrap(),
        "recover" => {
            attachment.canonical_directory(&root).await.unwrap();
            attachment.detach().await.unwrap();
            return;
        }
        "complete" | "fail" | "inspect" | "retry" => (),
        _ => panic!("unexpected fixture action: {action}"),
    }
    let status = match action.as_str() {
        "inspect" => attachment.status(&root).await,
        "retry" => attachment.retry_project(&root).await.unwrap(),
        _ => attachment.run_now(&root).await.unwrap(),
    };
    if matches!(
        action.as_str(),
        "seed-failure" | "fail" | "inspect" | "retry"
    ) {
        println!(
            "CONTROL_STATUS {}",
            felan_json::to_string(&serde_json::to_value(status).unwrap())
        );
        attachment.detach().await.unwrap();
        coordinator.settle(SettleMode::Force).await.unwrap();
        return;
    }
    assert_eq!(
        action, "complete",
        "crash boundary was not reached: {status:?}"
    );
    assert_eq!(
        status.status.state,
        MemoryProcessingState::Idle,
        "{status:?}"
    );
    assert_eq!(status.status.pending_checkpoints, 0, "{status:?}");
    coordinator.settle(SettleMode::Force).await.unwrap();
    attachment.detach().await.unwrap();
}

async fn stop_at_boundary() {
    stdout().write_all(b"CRASH_READY\n").unwrap();
    stdout().flush().unwrap();
    pending::<()>().await;
}

impl Input {
    fn revision(&self) -> Revision {
        Revision {
            session_id: self.checkpoint.session_id.clone(),
            revision: "fixed".into(),
            branch: self.checkpoint.leaf_id.clone(),
        }
    }
}

#[async_trait]
impl SessionsHistory for Input {
    fn current(&self) -> SessionRef {
        let id = self.checkpoint.session_id.clone();
        SessionRef {
            id: id.clone(),
            root: id,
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
        _: &str,
        _: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        Ok(HistoryPage {
            at: self.revision(),
            entries: self.entries.clone(),
            started_at: None,
            next_cursor: None,
        })
    }
    async fn checkpoint(
        &self,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        Ok(Checkpoint {
            at: self.revision(),
            byte_length: 0,
            transcript_digest: self.checkpoint.transcript_digest.clone(),
        })
    }
}

#[async_trait]
impl ModelsService for Input {
    async fn get_available(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        let model = &self.model;
        Ok(vec![TextModelInfo {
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
        }])
    }
    async fn complete_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> Result<AssistantMessage> {
        Err("The fixture provides scripted turns".into())
    }
    fn stream_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> AssistantMessageEventStream {
        panic!("The fixture provides scripted turns")
    }
    async fn get_available_images(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>> {
        Ok(Vec::new())
    }
    async fn generate_images(
        &self,
        _: &ModelReference,
        _: ImagesContext,
        _: Option<&CancellationToken>,
    ) -> Result<AssistantImages> {
        Err("The fixture has no image model".into())
    }
}

#[async_trait]
impl WorkerLauncher for Input {
    async fn open(&self, _: WorkerOptions) -> Result<Arc<dyn HostWorker>> {
        Err("The fixture worker factory opens the scripted worker".into())
    }
}

#[async_trait]
impl MemoryWorkerFactory for Input {
    async fn open(
        &self,
        _: &dyn WorkerLauncher,
        request: MemoryWorkerRequest,
    ) -> Result<Arc<dyn HostWorker>> {
        Ok(Arc::new(Worker {
            transcript: TestTranscript::new(&request, "off", now),
            request,
            summary: self.summary.clone(),
            model: self.model.clone(),
            active: Mutex::default(),
            messages: Mutex::default(),
            listener: Mutex::default(),
        }))
    }
}

type Listener = Arc<dyn Fn(&Value) + Send + Sync>;

struct Worker {
    transcript: TestTranscript,
    request: MemoryWorkerRequest,
    summary: String,
    model: Model,
    active: Mutex<Vec<String>>,
    messages: Mutex<Vec<Value>>,
    listener: Mutex<Option<Listener>>,
}

#[async_trait]
impl HostWorker for Worker {
    async fn abort(&self) -> Result<()> {
        Ok(())
    }
    async fn bind_extensions(&self, _: Mode) -> Result<()> {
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
        if matches!(
            env::var("FELAN_CRASH_ACTION").unwrap().as_str(),
            "seed-failure" | "fail"
        ) {
            return Err("Fixture model request failed".into());
        }
        let millis = now().unix_timestamp() * 1000;
        let user = json!({"role":"user","content":prompt,"timestamp":millis});
        self.transcript.append_message(user.clone());
        self.messages.lock().unwrap().push(user);
        for text in [FIRST_TURN, SECOND_TURN] {
            let response = json!({
                "role":"assistant", "content":[{"type":"text","text":text}],
                "api":self.model.api, "provider":self.model.provider, "model":self.model.id,
                "usage": {"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,
                    "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},
                "stopReason":"stop", "timestamp":millis,
            });
            self.transcript.append_message(response.clone());
            self.messages.lock().unwrap().push(response);
            let listener = self.listener.lock().unwrap().clone().unwrap();
            listener(&json!({"type":"turn_end"}));
            tokio::task::yield_now().await;
        }
        self.request
            .runtime
            .write_file(
                Path::new(".memory/summary.md"),
                self.summary.as_bytes(),
                &FileWriteOptions::default(),
            )
            .await
            .map_err(|error| error.to_string())
    }
    fn subscribe(&self, listener: Listener) -> Result<Release> {
        *self.listener.lock().unwrap() = Some(listener);
        Ok(Box::new(|| {}))
    }
    async fn dispose(&self) -> Result<()> {
        Ok(())
    }
}
