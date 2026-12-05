use super::*;
use felan_extension::services::*;
use felan_models::ModelRegistry;
use felan_runtime as rt;
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(super) struct Host {
    pub c: Value,
    pub saved: Mutex<serde_json::Map<String, Value>>,
    pub io: Mutex<Vec<Value>>,
    pub logs: Arc<Mutex<Vec<Value>>>,
    pub prepared: std::sync::atomic::AtomicBool,
    pub ctx: Mutex<ExtensionContext>,
    pub calls: Mutex<Vec<Value>>,
    pub contribution: Mutex<Option<Arc<dyn ClassificationContribution>>>,
    pub signal: CancellationToken,
    log: Arc<dyn rt::Logger>,
}
impl Host {
    pub fn new(c: &Value) -> Arc<Self> {
        let session_id = if c["child"] == true { "child" } else { "root" };
        let logs = Arc::new(Mutex::new(Vec::new()));
        let records = Arc::clone(&logs);
        let log = rt::create_logger(rt::LoggerOptions {
            level: rt::LoggerLevel::Debug,
            destination: Some(Arc::new(move |r| {
                records
                    .lock()
                    .unwrap()
                    .push(json!({"level":r.level,"fields":r.fields,"msg":r.msg}));
                Ok(())
            })),
            ..Default::default()
        });
        Arc::new(Self {
            saved: Default::default(),
            io: Mutex::default(),
            logs,
            prepared: false.into(),
            c: c.clone(),
            signal: CancellationToken::new(),
            ctx: Mutex::new(ExtensionContext {
                session_id: session_id.into(),
                mode: match c["mode"].as_str() {
                    Some("json") => Mode::Json,
                    Some("print") => Mode::Print,
                    _ => Mode::Tui,
                },
                thinking_level: Some(c["parentThinking"].as_str().unwrap_or("high").into()),
                ..Default::default()
            }),
            calls: Mutex::default(),
            contribution: Mutex::default(),
            log,
        })
    }
    pub fn models(&self, runner: &Runner, dir: &Path) {
        let mut providers = json!({});
        for m in TOOLS["models"].as_array().unwrap() {
            let p = m["provider"].as_str().unwrap();
            if !providers[p].is_object() {
                providers[p] = json!({"api":"openai-completions","baseUrl":"http://example.invalid","apiKey":"test","models":[]});
            }
            providers[p]["models"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":m["id"]}));
        }
        std::fs::write(
            dir.join("models.json"),
            felan_json::to_string(&json!({"providers":providers})),
        )
        .unwrap();
        let registry = ModelRegistry::load(dir);
        assert!(
            registry.diagnostics().is_empty(),
            "{:?}",
            registry.diagnostics()
        );
        let mut ctx = self.ctx.lock().unwrap();
        if self.c["noParent"] != true {
            ctx.model = registry.find("anthropic", "claude-opus-4-6").cloned();
            assert!(ctx.model.is_some());
        }
        if self.c["noModels"] != true {
            ctx.model_registry = Some(Arc::new(runner.model_registry(Arc::new(registry))));
        }
    }
    pub fn push(&self, v: Value) {
        self.calls.lock().unwrap().push(v)
    }
    fn row(&self) -> Execution {
        execution(self.c.get("row").unwrap_or(&TOOLS["execution"]))
    }
    fn check(&self) -> SessionResult<()> {
        let Some(code) = self.c["error"].as_str() else {
            return Ok(());
        };
        Err(SessionError::new(
            match code {
                "inaccessible" => SessionErrorCode::Inaccessible,
                "unavailable" => SessionErrorCode::Unavailable,
                "stale" => SessionErrorCode::Stale,
                "oversize" => SessionErrorCode::Oversize,
                "unsupported" => SessionErrorCode::Unsupported,
                "invalid" => SessionErrorCode::Invalid,
                _ => panic!("unknown case error"),
            },
            Some("service rejected".into()),
        ))
    }
}
fn execution(v: &Value) -> Execution {
    let val = |k: &str| v[k].as_str().map(str::to_owned);
    Execution {
        id: val("id").unwrap(),
        label: val("label"),
        description: val("description"),
        parent: val("parent"),
        created_at: val("createdAt"),
        started_at: val("startedAt"),
        completed_at: val("completedAt"),
        model: None,
        usage: None,
        completion_pending: None,
        session: v.get("session").map(|s| SessionRef {
            id: s["id"].as_str().unwrap().into(),
            root: s["root"].as_str().unwrap().into(),
            parent: None,
        }),
        state: match v["state"].as_str().unwrap() {
            "running" => ExecutionState::Running,
            "queued" => ExecutionState::Queued,
            "completed" => ExecutionState::Completed,
            "failed" => ExecutionState::Failed,
            "cancelled" => ExecutionState::Cancelled,
            s => panic!("unknown fixture state {s}"),
        },
        result: v.get("result").map(|r| ExecutionResult {
            text: r["text"].as_str().unwrap().into(),
            error: r["error"].as_str().map(str::to_owned),
            truncated: r["truncated"].as_bool().unwrap(),
        }),
    }
}
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        self.ctx.lock().unwrap().clone()
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    fn send_message(&self, _: hooks::CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: felan_models::Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}
#[async_trait]
impl rt::AgentRuntime for Host {
    fn kind(&self) -> rt::RuntimeKind {
        rt::RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        Path::new(".")
    }
    fn user_home(&self) -> Option<&Path> {
        Some(Path::new("home"))
    }
    fn logger(&self) -> &dyn rt::Logger {
        &*self.log
    }
    fn classifier(&self) -> Option<&dyn rt::Classifier> {
        self.c["classified"].is_string().then_some(self)
    }
    fn storage(&self, scope: rt::StorageScope) -> &dyn rt::AgentRuntimeStorage {
        assert_eq!(scope, rt::StorageScope::Session);
        self
    }
    async fn list_files(&self, p: &Path, o: &rt::ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
        if p == Path::new(".") {
            self.push(json!(["files", o.recursive, o.limit, o.ignore]));
            if self.c["abort"] == "files" {
                self.signal.cancel();
            }
            if self.c["fileError"] == true {
                return Err(rt::Error::message("listing failed"));
            }
            return Ok(vec![
                "file".into();
                self.c["fileCount"].as_u64().unwrap_or(20) as usize
            ]);
        }
        self.io.lock().unwrap().push(json!(["list", p, o.pattern]));
        assert_eq!(o.pattern.as_deref(), Some("*.md"));
        let mut found = false;
        let paths = self.c["files"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(f, _)| Path::new(f))
            .filter_map(|f| {
                if f.parent() != Some(p) {
                    return None;
                }
                found = true;
                Some(f.file_name().unwrap().into())
            })
            .collect();
        if found {
            Ok(paths)
        } else {
            Err(rt::Error::System {
                code: "ENOENT".into(),
                message: "no such directory".into(),
            })
        }
    }
    async fn read_file(&self, p: &Path, _: &rt::FileReadOptions) -> rt::Result<Vec<u8>> {
        self.io.lock().unwrap().push(json!(["read", p]));
        Ok(self.c["files"][p.to_string_lossy().as_ref()]
            .as_str()
            .unwrap()
            .as_bytes()
            .to_vec())
    }
    async fn exec(&self, _: &str, _: &[String], _: &rt::ExecOptions) -> rt::Result<rt::ExecResult> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &rt::ShellOptions) -> rt::Result<rt::ExecResult> {
        unreachable!()
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &rt::FileWriteOptions) -> rt::Result<()> {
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
#[async_trait]
impl rt::Classifier for Host {
    async fn classify(
        &self,
        state: &Value,
        q: &rt::ClassifierQuestions,
        signal: Option<&CancellationToken>,
    ) -> rt::Result<rt::ClassifierEvaluation> {
        assert!(signal.is_some());
        self.push(json!(["classify", state, q]));
        if self.c["classified"] == "throw" {
            return Err(rt::Error::message("classifier unavailable"));
        }
        Ok(serde_json::from_value(
            json!({"answers":{"model_tier":{"type":"choice","choice":self.c["classified"]}}}),
        )
        .unwrap())
    }
}
#[async_trait]
impl SessionsHistory for Host {
    fn current(&self) -> SessionRef {
        SessionRef {
            id: self.context().session_id,
            root: "root".into(),
            parent: (self.c["fork"] == true).then(|| "source".into()),
        }
    }
    async fn list(&self, _: HistoryScope, _: PageOptions) -> SessionResult<Page<HistoryInfo>> {
        unreachable!()
    }
    async fn checkpoint(
        &self,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        unreachable!()
    }
    async fn history(
        &self,
        _: &str,
        _: Option<&Revision>,
        _: PageOptions,
    ) -> SessionResult<HistoryPage> {
        unreachable!()
    }
}
#[async_trait]
impl SessionsService for Host {
    async fn set_title_if_missing(
        &self,
        _: &str,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<bool> {
        unreachable!()
    }
    async fn create(
        &self,
        i: ExecutionInput,
        s: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        let mut input = json!({"prompt":i.prompt,"description":i.description,"label":i.label,"appendSystemPrompt":i.append_system_prompt,"allowChildren":i.allow_children,"notifyOnCompletion":i.notify_on_completion});
        if let Some(t) = i.excluded_tools {
            input["excludedTools"] = json!(t);
        }
        if let Some(m) = i.model {
            input["model"] = json!(m);
        }
        if let Some(v) = i.thinking {
            input["thinking"] = v.into();
        }
        if let Some(v) = i.max_turns {
            input["maxTurns"] = v.into();
        }
        if let Some(v) = i.timeout_ms {
            input["timeoutMs"] = v.into();
        }
        self.push(json!(["create", input, s.is_some()]));
        self.check()?;
        Ok(self.row())
    }
    async fn executions(&self, d: bool, o: PageOptions) -> SessionResult<Page<Execution>> {
        assert!(o.signal.is_none() && o.limit.is_none());
        let mut opts = json!({"includeDescendants":d});
        if let Some(v) = &o.cursor {
            opts["cursor"] = v.clone().into();
        }
        self.push(json!(["executions", opts]));
        if self.c["abort"] == "children" {
            self.signal.cancel();
        }
        self.check()?;
        let pages = self
            .c
            .get("pages")
            .unwrap_or(&TOOLS["pages"])
            .as_array()
            .unwrap();
        let i: usize = o.cursor.as_deref().unwrap_or("0").parse().unwrap();
        Ok(Page {
            items: pages[i].as_array().unwrap().iter().map(execution).collect(),
            next_cursor: (i + 1 < pages.len()).then(|| (i + 1).to_string()),
        })
    }
    async fn execution(
        &self,
        id: &str,
        ack: bool,
        s: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        assert!(s.is_none());
        self.push(json!(["execution", id, ack]));
        self.check()?;
        Ok(self.row())
    }
    async fn steer(
        &self,
        id: &str,
        message: &str,
        s: Option<&CancellationToken>,
    ) -> SessionResult<()> {
        assert!(s.is_none());
        self.push(json!(["steer", id, message]));
        self.check()
    }
    async fn cancel(
        &self,
        id: &str,
        reason: Option<&str>,
        s: Option<&CancellationToken>,
    ) -> SessionResult<()> {
        assert!(s.is_none());
        self.push(json!(["cancel", id, reason]));
        self.check()
    }
    fn subscribe(
        &self,
        _: Arc<dyn Fn(SessionsEvent) + Send + Sync>,
    ) -> Box<dyn Fn() + Send + Sync> {
        assert_eq!(self.c["savings"], true);
        Box::new(|| {})
    }
}
#[async_trait]
impl TurnClassification for Host {
    fn register(&self, c: Arc<dyn ClassificationContribution>) -> Result<()> {
        *self.contribution.lock().unwrap() = Some(c);
        Ok(())
    }
    async fn result(
        &self,
        id: &str,
        r: &ClassificationRequest,
        _: &ExtensionContext,
    ) -> Result<Option<rt::ClassifierEvaluation>> {
        self.push(json!(["result",id,{"prompt":r.prompt,"imageCount":r.image_count}]));
        match self.c["result"].as_str() {
            Some("missing") => Ok(None),
            Some("error") => Err("registry unavailable".into()),
            _ if !self.prepared.load(std::sync::atomic::Ordering::Relaxed) => Ok(None),
            _ => {
                let mut result = rt::ClassifierEvaluation::default();
                if let Some(a) = self
                    .c
                    .get("answer")
                    .cloned()
                    .or_else(|| Some(json!({"type":"bool","probability":0.8})))
                    .and_then(|v| serde_json::from_value(v).ok())
                {
                    result.answers.insert("broad_discovery".into(), a);
                }
                Ok(Some(result))
            }
        }
    }
}

#[async_trait]
impl rt::AgentRuntimeStorage for Host {
    fn root(&self) -> &Path {
        Path::new("session")
    }
    async fn read_file(&self, p: &Path, _: &rt::FileReadOptions) -> rt::Result<Vec<u8>> {
        self.saved
            .lock()
            .unwrap()
            .get(p.to_str().unwrap())
            .map(|v| v.as_str().unwrap().as_bytes().into())
            .ok_or_else(|| rt::Error::message("missing"))
    }
    async fn write_file(&self, p: &Path, b: &[u8]) -> rt::Result<()> {
        self.saved.lock().unwrap().insert(
            p.to_str().unwrap().into(),
            std::str::from_utf8(b).unwrap().into(),
        );
        Ok(())
    }
    async fn mkdir(&self, _: &Path, _: bool) -> rt::Result<()> {
        Ok(())
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> rt::Result<()> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &rt::ListFilesOptions) -> rt::Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> rt::Result<()> {
        unreachable!()
    }
}
#[async_trait]
impl SavingsReporter for Host {
    async fn report(&self, _: SavingsMeasurement) -> Result<()> {
        panic!("No completed execution in this case")
    }
}
