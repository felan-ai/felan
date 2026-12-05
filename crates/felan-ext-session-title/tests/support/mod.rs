use async_trait::async_trait;
use felan_ext_session_title::*;
use felan_extension::{
    ExtensionContext, HostActions, MessageOptions, RegisteredTool, Result,
    hooks::{CustomMessage, PromptOptions},
    services::*,
    session::{CommandInfo, ContextUsage, ScopedModel, SessionAccess, UserMessage},
    ui::{ContextUi, Dialog, DialogAnswer, PresentationChange, RequestOptions},
};
use felan_models::{AssistantMessage, AssistantMessageEventStream, Context, Model, ModelReference};
use felan_runtime as runtime;
use felan_runtime::CancellationToken;
use felan_session::{SessionOptions, Transcript};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use uuid::Uuid;

pub struct Harness {
    pub fields: Value,
    defaults: Value,
    pub transcript: Mutex<Transcript>,
    pub events: Mutex<Vec<Value>>,
    pub available: Mutex<Value>,
    calls: Mutex<HashMap<&'static str, usize>>,
    ids: Mutex<Vec<String>>,
    completions: Mutex<HashSet<String>>,
    pub release: Mutex<Option<oneshot::Sender<()>>>,
    discovery_signal: Mutex<Option<CancellationToken>>,
    completion_signal: Mutex<Option<CancellationToken>>,
}

impl Harness {
    pub fn new(fields: Value, defaults: Value) -> Arc<Self> {
        let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut transcript = Transcript::in_memory(cwd).unwrap();
        transcript
            .new_session(SessionOptions {
                id: Some("session-1".into()),
                parent_session: fields["parent"].as_str().map(str::to_owned),
            })
            .unwrap();
        if let Some(name) = fields["name"].as_str() {
            transcript.append_session_info(name).unwrap();
        }
        if let Some(role) = fields["priorRole"].as_str() {
            transcript
                .append_message(json!({"role":role,"content":"Prior prompt","timestamp":0}))
                .unwrap();
        }
        let available = fields
            .get("models")
            .unwrap_or(&defaults["defaultAvailable"])
            .clone();
        Arc::new(Self {
            fields,
            defaults,
            transcript: Mutex::new(transcript),
            available: Mutex::new(available),
            events: Default::default(),
            calls: Default::default(),
            ids: Default::default(),
            completions: Default::default(),
            release: Default::default(),
            discovery_signal: Default::default(),
            completion_signal: Default::default(),
        })
    }

    pub fn runtime(self: &Arc<Self>) -> Arc<dyn runtime::AgentRuntime> {
        let trace = self.clone();
        let logger = runtime::create_logger(runtime::LoggerOptions {
            level: runtime::LoggerLevel::Debug,
            destination: Some(Arc::new(move |mut log| {
                if let Some(id) = log.fields.get_mut("requestId") {
                    *id = trace.id(id.as_str().unwrap()).into();
                }
                trace.record(
                    json!({"op":"log","level":log.level,"fields":log.fields,"message":log.msg}),
                );
                Ok(())
            })),
            ..Default::default()
        });
        Arc::new(TestRuntime(logger))
    }

    pub fn context(self: &Arc<Self>) -> ExtensionContext {
        use felan_extension::Mode;
        let mode = match self.fields["mode"].as_str().unwrap_or("tui") {
            "tui" => Mode::Tui,
            "rpc" => Mode::Rpc,
            "json" => Mode::Json,
            "print" => Mode::Print,
            mode => panic!("Unknown mode: {mode}"),
        };
        let model = if self.fields.get("current") == Some(&Value::Null) {
            None
        } else {
            let mut model = self.defaults["defaultModel"].clone();
            if let Some(current) = self.fields["current"].as_object() {
                model.as_object_mut().unwrap().extend(current.clone());
            }
            Some(serde_json::from_value(model).unwrap())
        };
        ExtensionContext {
            mode,
            model,
            session_access: Some(self.clone()),
            ui: Some(self.clone()),
            session_id: "session-1".into(),
            ..Default::default()
        }
    }

    pub fn record(&self, event: Value) {
        self.events.lock().unwrap().push(event);
    }

    pub fn prompt(&self) -> &str {
        self.defaults["defaultPrompt"].as_str().unwrap()
    }

    fn next(&self, key: &'static str) -> &Value {
        let mut calls = self.calls.lock().unwrap();
        let i = calls.entry(key).or_default();
        let spec = &self.fields[key][*i];
        *i += 1;
        spec
    }

    fn id(&self, raw: &str) -> String {
        assert_eq!(Uuid::parse_str(raw).unwrap().get_version_num(), 7);
        let mut ids = self.ids.lock().unwrap();
        let index = ids.iter().position(|id| id == raw).unwrap_or_else(|| {
            ids.push(raw.into());
            ids.len() - 1
        });
        format!("<request-{}>", index + 1)
    }

    pub fn signals(&self) -> Value {
        json!({"op":"signals",
            "discovery": self.discovery_signal.lock().unwrap().as_ref().map(CancellationToken::is_cancelled),
            "complete": self.completion_signal.lock().unwrap().as_ref().map(CancellationToken::is_cancelled),
        })
    }

    fn capture_discovery_signal(&self, signal: &CancellationToken) {
        assert!(!signal.is_cancelled());
        self.discovery_signal
            .lock()
            .unwrap()
            .replace(signal.clone());
        self.completion_signal.lock().unwrap().take();
    }

    fn capture_completion(
        &self,
        context: Context,
        options: ModelCallOptions,
    ) -> (Value, Value, CancellationToken) {
        let raw_id = options.session_id.unwrap();
        assert!(self.completions.lock().unwrap().insert(raw_id.clone()));
        let id = self.id(&raw_id);
        let signal = options.signal.unwrap();
        assert_eq!(
            self.discovery_signal
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_cancelled(),
            signal.is_cancelled()
        );
        self.completion_signal
            .lock()
            .unwrap()
            .replace(signal.clone());
        let mut context = serde_json::to_value(context).unwrap();
        for message in context["messages"].as_array_mut().unwrap() {
            assert!(message["timestamp"].as_i64().is_some_and(|t| t > 0));
            message["timestamp"] = "<timestamp>".into();
        }
        let options = json!({"cacheRetention":options.cache_retention,"maxRetries":options.max_retries,
            "maxTokens":options.max_tokens,"reasoning":options.reasoning,"sessionId":id,
            "timeoutMs":options.timeout_ms,"signal":signal.is_cancelled()});
        (context, options, signal)
    }

    async fn gate(&self, spec: &Value, signal: Option<&CancellationToken>) -> Result<()> {
        match spec["wait"].as_str() {
            Some("resolve") => {
                let (send, receive) = oneshot::channel();
                assert!(self.release.lock().unwrap().replace(send).is_none());
                receive.await.unwrap();
            }
            Some("abort") => {
                signal.unwrap().cancelled().await;
                return Err("aborted by fake provider".into());
            }
            Some(other) => panic!("Unknown gate: {other}"),
            None => {}
        }
        spec["error"]
            .as_str()
            .map_or(Ok(()), |error| Err(error.into()))
    }

    async fn response(&self, spec: &Value, signal: &CancellationToken) -> Result<AssistantMessage> {
        self.gate(spec, Some(signal)).await?;
        let mut response = self.defaults["defaultResponse"].clone();
        if let Some(content) = spec.get("content") {
            response["content"] = content.clone();
        } else if let Some(text) = spec["text"].as_str().map(str::to_owned).or_else(|| {
            spec["textUtf16"].as_array().map(|units| {
                let units: Vec<_> = units.iter().map(|u| u.as_u64().unwrap() as u16).collect();
                String::from_utf16_lossy(&units)
            })
        }) {
            response["content"] = json!([{"type":"text","text":text}]);
        }
        if let Some(stop_reason) = spec.get("stopReason") {
            response["stopReason"] = stop_reason.clone();
        }
        Ok(serde_json::from_value(response).unwrap())
    }
}

fn text_model(value: &Value) -> TextModelInfo {
    let mut value = value.clone();
    value["baseUrl"] = "".into();
    let m: Model = serde_json::from_value(value).unwrap();
    TextModelInfo {
        id: m.id,
        name: m.name,
        api: m.api,
        provider: m.provider,
        input: m.input,
        cost: m.cost,
        reasoning: m.reasoning,
        context_window: m.context_window,
        max_tokens: m.max_tokens,
        thinking_level_map: m.thinking_level_map,
    }
}

fn model_json(m: &TextModelInfo) -> Value {
    let mut result = json!({"id":m.id,"name":m.name,"api":m.api,"provider":m.provider,"input":m.input,
        "cost":m.cost,"reasoning":m.reasoning,"contextWindow":m.context_window,"maxTokens":m.max_tokens});
    if let Some(map) = &m.thinking_level_map {
        result["thinkingLevelMap"] = json!(map);
    }
    result
}

#[async_trait]
impl SessionTitleHost for Harness {
    async fn prepare(
        &self,
        request: SessionTitlePreparationRequest<'_>,
    ) -> Result<Option<SessionTitlePreparation>> {
        assert!(request.parent_session.is_none());
        self.capture_discovery_signal(request.signal);
        let current = request.current_model.unwrap();
        let mode = match request.mode {
            SessionTitleMode::Tui => "tui",
            SessionTitleMode::Rpc => "rpc",
            SessionTitleMode::Json => "json",
            SessionTitleMode::Print => "print",
        };
        self.record(
            json!({"op":"prepare","sessionId":request.session_id,"prompt":request.prompt,
            "mode":mode,"currentModel":model_json(current),"signal":request.signal.is_cancelled()}),
        );
        let spec = self.next("prepare");
        self.gate(spec, Some(request.signal)).await?;
        if spec["decline"] == true {
            return Ok(None);
        }
        Ok(Some(SessionTitlePreparation {
            prompt: spec["prompt"].as_str().unwrap_or(request.prompt).into(),
            provider: spec["provider"]
                .as_str()
                .unwrap_or(&current.provider)
                .into(),
            models: self
                .available
                .lock()
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(text_model)
                .collect(),
            preferred_model: self.fields.get("preferred").map(text_model),
        }))
    }

    async fn complete(
        &self,
        request: SessionTitleCompletionRequest<'_>,
    ) -> Result<AssistantMessage> {
        assert_eq!(
            request.options.session_id.as_deref(),
            Some(request.request_id)
        );
        let (context, options, signal) = self.capture_completion(request.context, request.options);
        self.record(json!({"op":"complete","sessionId":request.session_id,"requestId":self.id(request.request_id),
            "model":model_json(request.model),"context":context,"options":options}));
        self.response(self.next("complete"), &signal).await
    }

    async fn set_title_if_missing(
        &self,
        request: SessionTitlePersistenceRequest<'_>,
    ) -> Result<bool> {
        if self.fields.get("persist").is_none() {
            return Ok(true);
        }
        self.record(
            json!({"op":"persist","sessionId":request.session_id,"title":request.title,
            "requestId":self.id(request.request_id),"response":request.response}),
        );
        let spec = self.next("persist");
        self.gate(spec, None).await?;
        Ok(spec["decline"] != true)
    }

    async fn report_error(&self, failure: SessionTitleFailure<'_>) -> Option<Result<()>> {
        if self.fields["reportError"] == "absent" {
            return None;
        }
        self.record(json!({"op":"error","sessionId":failure.session_id,"stage":failure.stage.as_str(),"error":failure.error}));
        Some(if self.fields["reportError"] == "throw" {
            Err("failed to report error".into())
        } else {
            Ok(())
        })
    }

    async fn report_skip(&self, skip: SessionTitleSkip<'_>) -> Result<()> {
        let mut event =
            json!({"op":"skip","sessionId":skip.session_id,"reason":skip.reason.as_str()});
        if let Some(detail) = skip.detail {
            event["detail"] = detail.into();
        }
        self.record(event);
        if self.fields["reportSkip"] == "throw" {
            Err("failed to report skip".into())
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl ModelsService for Harness {
    async fn get_available(
        &self,
        provider: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> Result<Vec<TextModelInfo>> {
        let signal = signal.unwrap();
        self.capture_discovery_signal(signal);
        self.record(json!({"op":"discovery","provider":provider,"signal":signal.is_cancelled()}));
        let spec = self.next("discovery");
        self.gate(spec, Some(signal)).await?;
        let mut available = self.available.lock().unwrap();
        let result = available
            .as_array()
            .unwrap()
            .iter()
            .map(text_model)
            .collect();
        if spec["revoke"] == true {
            *available = json!([]);
        }
        Ok(result)
    }

    async fn complete_simple(
        &self,
        reference: &ModelReference,
        context: Context,
        options: ModelCallOptions,
    ) -> Result<AssistantMessage> {
        let (context, options, signal) = self.capture_completion(context, options);
        self.record(
            json!({"op":"complete","reference":reference,"context":context,"options":options}),
        );
        if !self
            .available
            .lock()
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["provider"] == reference.provider && m["id"] == reference.id)
        {
            return Err("Model is outside current authenticated scope".into());
        }
        self.record(json!({"op":"dispatch","reference":reference}));
        self.response(self.next("complete"), &signal).await
    }

    fn stream_simple(
        &self,
        _: &ModelReference,
        _: Context,
        _: ModelCallOptions,
    ) -> AssistantMessageEventStream {
        unexpected()
    }
    async fn get_available_images(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> Result<Vec<ImageModelInfo>> {
        unexpected()
    }
    async fn generate_images(
        &self,
        _: &ModelReference,
        _: ImagesContext,
        _: Option<&CancellationToken>,
    ) -> Result<AssistantImages> {
        unexpected()
    }
}

fn unexpected<T>() -> T {
    panic!("Unexpected host call")
}

#[async_trait]
impl SessionAccess for Harness {
    fn visit_transcript(&self, read: &mut (dyn FnMut(&Transcript) + Send)) -> Result<()> {
        read(&self.transcript.lock().unwrap());
        Ok(())
    }
    async fn set_session_name(&self, title: &str) -> Result<()> {
        self.record(json!({"op":"rename","title":title}));
        if let Some(error) = self.next("rename")["error"].as_str() {
            return Err(error.into());
        }
        self.transcript
            .lock()
            .unwrap()
            .append_session_info(title)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn scoped_models(&self) -> Result<Vec<ScopedModel>> {
        unexpected()
    }
    fn all_tools(&self) -> Result<Vec<RegisteredTool>> {
        unexpected()
    }
    fn commands(&self) -> Result<Vec<CommandInfo>> {
        unexpected()
    }
    fn settings(&self) -> Result<Value> {
        unexpected()
    }
    fn system_prompt_options(&self) -> Result<PromptOptions> {
        unexpected()
    }
    fn context_usage(&self) -> Result<Option<ContextUsage>> {
        unexpected()
    }
    fn is_idle(&self) -> Result<bool> {
        unexpected()
    }
    fn has_pending_messages(&self) -> Result<bool> {
        unexpected()
    }
    async fn wait_for_idle(&self) -> Result<()> {
        unexpected()
    }
    async fn send_user_message(&self, _: UserMessage) -> Result<()> {
        unexpected()
    }
    fn append_entry(&self, _: &str, _: Option<Value>) -> Result<()> {
        unexpected()
    }
    fn set_label(&self, _: &str, _: Option<&str>) -> Result<()> {
        unexpected()
    }
}

#[async_trait]
impl ContextUi for Harness {
    fn present(&self, change: PresentationChange<'_>) -> Result<()> {
        let PresentationChange::Notify(level, message) = change else {
            return unexpected();
        };
        self.record(json!({"op":"notify","level":level,"message":message}));
        if self.fields["notifyError"] == true {
            Err("no UI".into())
        } else {
            Ok(())
        }
    }
    fn tools_expanded(&self) -> Result<bool> {
        unexpected()
    }
    async fn dialog(&self, _: Dialog, _: RequestOptions) -> Result<Option<DialogAnswer>> {
        unexpected()
    }
}

pub struct TestActions;
#[async_trait]
impl HostActions for TestActions {
    fn context(&self) -> ExtensionContext {
        unexpected()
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
        unexpected()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unexpected()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unexpected()
    }
}

struct TestRuntime(Arc<dyn runtime::Logger>);
#[async_trait]
impl runtime::AgentRuntime for TestRuntime {
    fn kind(&self) -> runtime::RuntimeKind {
        runtime::RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }
    fn logger(&self) -> &dyn runtime::Logger {
        self.0.as_ref()
    }
    fn storage(&self, _: runtime::StorageScope) -> &dyn runtime::AgentRuntimeStorage {
        unexpected()
    }
    async fn exec(
        &self,
        _: &str,
        _: &[String],
        _: &runtime::ExecOptions,
    ) -> runtime::Result<runtime::ExecResult> {
        unexpected()
    }
    async fn shell(
        &self,
        _: &str,
        _: &runtime::ShellOptions,
    ) -> runtime::Result<runtime::ExecResult> {
        unexpected()
    }
    async fn read_file(&self, _: &Path, _: &runtime::FileReadOptions) -> runtime::Result<Vec<u8>> {
        unexpected()
    }
    async fn write_file(
        &self,
        _: &Path,
        _: &[u8],
        _: &runtime::FileWriteOptions,
    ) -> runtime::Result<()> {
        unexpected()
    }
    async fn list_files(
        &self,
        _: &Path,
        _: &runtime::ListFilesOptions,
    ) -> runtime::Result<Vec<PathBuf>> {
        unexpected()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> runtime::Result<()> {
        unexpected()
    }
    async fn remove(&self, _: &Path, _: bool) -> runtime::Result<()> {
        unexpected()
    }
    async fn read_agent_file(&self, _: &Path) -> runtime::Result<Vec<u8>> {
        unexpected()
    }
    fn get_environment_variable(&self, _: &str) -> runtime::Result<Option<String>> {
        unexpected()
    }
}
