use super::*;
use felan_extension::Result;
use felan_extension::services::*;
use felan_extension::ui::{
    ActionContext, Audience, ElementHandle, OnAction, PresentOptions, RequestOptions,
    UiActionSource, UiForm, UiRequestResult, UiStatus,
};
use felan_runtime::*;
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::Mutex as SyncMutex,
};
use tokio::sync::Notify;

pub(super) struct FakeHistory {
    lists: SyncMutex<VecDeque<Value>>,
    logging: Arc<Trace>,
    histories: SyncMutex<BTreeMap<String, VecDeque<Value>>>,
    pub read_gate: Option<Arc<Gate>>,
}

#[derive(Default)]
pub(super) struct Gate {
    pub entered: Notify,
    pub release: Notify,
    pub signal: SyncMutex<Option<CancellationToken>>,
}

impl FakeHistory {
    pub fn new(input: &Value, logging: Arc<Trace>) -> Self {
        let lists = input["lists"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into();
        let histories = input["history"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, replies)| (id.clone(), replies.as_array().unwrap().clone().into()))
            .collect();
        Self {
            lists: SyncMutex::new(lists),
            logging,
            histories: SyncMutex::new(histories),
            read_gate: None,
        }
    }
}

fn next(replies: &mut VecDeque<Value>) -> SessionResult<Value> {
    let result = if replies.len() > 1 {
        replies.pop_front().unwrap()
    } else {
        replies.front().unwrap().clone()
    };
    if let Some(error) = result["error"].as_str() {
        return Err(SessionError::new(
            match error {
                "stale" => SessionErrorCode::Stale,
                "unavailable" => SessionErrorCode::Unavailable,
                "inaccessible" => SessionErrorCode::Inaccessible,
                "oversize" => SessionErrorCode::Oversize,
                other => panic!("Unknown fixture error: {other}"),
            },
            None,
        ));
    }
    Ok(result)
}

fn page_options(options: PageOptions, at: Option<&Revision>) -> Value {
    assert!(options.signal.is_some());
    let mut result = json!({"limit":options.limit});
    if let Some(at) = at {
        result["at"] = json!({"sessionId":at.session_id,"revision":at.revision,"branch":at.branch});
    }
    if let Some(cursor) = options.cursor {
        result["cursor"] = json!(cursor);
    }
    result
}

#[async_trait]
impl SessionsHistory for FakeHistory {
    fn current(&self) -> SessionRef {
        unreachable!()
    }
    async fn list(
        &self,
        scope: HistoryScope,
        options: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>> {
        assert!(matches!(scope, HistoryScope::Visible));
        self.logging.push(
            "calls",
            json!(["list",{"scope":"visible"},page_options(options,None)]),
        );
        let result = next(&mut self.lists.lock().unwrap())?;
        let items = result["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| HistoryInfo {
                session: SessionRef {
                    id: text(&item["id"]).into(),
                    root: text(&item["root"]).into(),
                    parent: item["parent"].as_str().map(str::to_owned),
                },
                title: text(&item["title"]).into(),
                cwd: text(&item["cwd"]).into(),
                updated_at: item["updatedAt"].as_i64().unwrap(),
                state: HistoryState::Closed,
                diagnostic: item["diagnostic"].as_str().map(|value| match value {
                    "inaccessible" => HistoryDiagnostic::Inaccessible,
                    "oversize" => HistoryDiagnostic::Oversize,
                    "unsupported" => HistoryDiagnostic::Unsupported,
                    _ => unreachable!(),
                }),
            })
            .collect();
        Ok(Page {
            items,
            next_cursor: result["nextCursor"].as_str().map(str::to_owned),
        })
    }
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        options: PageOptions,
    ) -> SessionResult<HistoryPage> {
        if let Some(gate) = &self.read_gate {
            *gate.signal.lock().unwrap() = options.signal.clone();
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        self.logging
            .push("calls", json!(["history", id, page_options(options, at)]));
        let value = next(self.histories.lock().unwrap().get_mut(id).unwrap())?;
        Ok(HistoryPage {
            at: Revision {
                session_id: text(&value["sessionId"]).into(),
                revision: text(&value["revision"]).into(),
                branch: value["branch"].as_str().map(str::to_owned),
            },
            entries: value["entries"].as_array().unwrap().clone(),
            started_at: value["startedAt"].as_str().map(str::to_owned),
            next_cursor: value["nextCursor"].as_str().map(str::to_owned),
        })
    }
    async fn checkpoint(
        &self,
        _: &str,
        _: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        panic!("Insights should not read a checkpoint")
    }
}

#[derive(Default)]
pub(super) struct Trace(SyncMutex<BTreeMap<String, Vec<Value>>>);
impl Trace {
    pub fn push(&self, channel: &str, value: Value) {
        self.0
            .lock()
            .unwrap()
            .entry(channel.into())
            .or_default()
            .push(value);
    }
    pub fn values(&self, channel: &str) -> Vec<Value> {
        self.0
            .lock()
            .unwrap()
            .get(channel)
            .cloned()
            .unwrap_or_default()
    }
}

pub(super) struct FakeRuntime {
    logger: Arc<dyn Logger>,
    files: SyncMutex<BTreeMap<PathBuf, Vec<u8>>>,
    trace: Arc<Trace>,
    pub code: i32,
}

impl FakeRuntime {
    pub fn new(input: &Value, trace: Arc<Trace>) -> Self {
        let files = input["seed"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|name| {
                (
                    Path::new("insights/session-meta").join(text(name)),
                    b"old".to_vec(),
                )
            })
            .collect();
        Self {
            logger: create_silent_logger(),
            files: SyncMutex::new(files),
            trace,
            code: 0,
        }
    }
}

#[async_trait]
impl AgentRuntimeStorage for FakeRuntime {
    fn root(&self) -> &Path {
        Path::new("/agent")
    }
    async fn read_file(&self, path: &Path, _: &FileReadOptions) -> felan_runtime::Result<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .ok_or_else(|| felan_runtime::Error::message("Not found"))
    }
    async fn write_file(&self, path: &Path, content: &[u8]) -> felan_runtime::Result<()> {
        self.files
            .lock()
            .unwrap()
            .insert(path.into(), content.into());
        let string = std::str::from_utf8(content).unwrap();
        match path.extension().and_then(|s| s.to_str()) {
            Some("html") => {
                let data = string
                    .split_once("window.__FELAN_INSIGHTS_DATA__=")
                    .unwrap()
                    .1
                    .split_once(";</script>")
                    .unwrap()
                    .0;
                self.trace.push(
                    "reports",
                    json!({"path":path,"analytics":felan_json::parse(data).unwrap()}),
                );
            }
            Some("md") => self
                .trace
                .push("reports", json!({"path":path,"text":string})),
            _ => self.trace.push(
                "cacheWrites",
                json!({"path":path,"sha256":hex::encode(Sha256::digest(content))}),
            ),
        }
        Ok(())
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> felan_runtime::Result<()> {
        unreachable!()
    }
    async fn list_files(
        &self,
        path: &Path,
        _: &ListFilesOptions,
    ) -> felan_runtime::Result<Vec<PathBuf>> {
        Ok(self
            .files
            .lock()
            .unwrap()
            .keys()
            .filter_map(|file| file.strip_prefix(path).ok().map(Path::to_owned))
            .collect())
    }
    async fn mkdir(&self, _: &Path, _: bool) -> felan_runtime::Result<()> {
        Ok(())
    }
    async fn remove(&self, path: &Path, _: bool) -> felan_runtime::Result<()> {
        self.trace.push("deleted", json!(path));
        self.files.lock().unwrap().remove(path);
        Ok(())
    }
}

#[async_trait]
impl AgentRuntime for FakeRuntime {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn cwd(&self) -> &Path {
        Path::new("/project")
    }
    fn logger(&self) -> &dyn Logger {
        &*self.logger
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        assert_eq!(scope, StorageScope::Agent);
        self
    }
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        _: &ExecOptions,
    ) -> felan_runtime::Result<ExecResult> {
        self.trace.push("commands", json!([command, args]));
        Ok(ExecResult {
            code: self.code,
            stdout: String::new(),
            stderr: String::new(),
            killed: false,
            truncated: None,
        })
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> felan_runtime::Result<ExecResult> {
        unreachable!()
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> felan_runtime::Result<Vec<u8>> {
        unreachable!()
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

pub(super) struct FakeUi {
    trace: Arc<Trace>,
    pub available: bool,
    pub answer: String,
    on_action: SyncMutex<Option<OnAction>>,
    documents: Arc<Notify>,
    pub present_gate: Option<Arc<Gate>>,
    pub close_error: bool,
    pub fail_warning: bool,
}

impl FakeUi {
    pub fn new(trace: Arc<Trace>) -> Self {
        Self {
            trace,
            available: false,
            answer: String::new(),
            on_action: SyncMutex::new(None),
            documents: Arc::new(Notify::new()),
            present_gate: None,
            close_error: false,
            fail_warning: false,
        }
    }
    pub async fn act(&self, input: &Value) -> Result<()> {
        let on_action = self.on_action.lock().unwrap().as_ref().unwrap().clone();
        let documents = self.trace.values("documents");
        let doc = documents.last().unwrap();
        let id = text(&input["actionId"]);
        let values = input.get("values").cloned().unwrap_or_else(|| json!({}));
        let mut wire = json!({"elementId":input.get("elementId").unwrap_or(&doc["id"]),"revision":input.get("revision").unwrap_or(&doc["revision"]),"actionId":id,"outcome":if id=="close" {"cancel"} else {"submit"},"values":values});
        if let Some(item) = input.get("itemId") {
            wire["itemId"] = item.clone();
        }
        let request = serde_json::from_value(wire).unwrap();
        on_action(
            request,
            ActionContext {
                request_id: id.into(),
                signal: CancellationToken::new(),
            },
        )
        .await?;
        if id == "open-browser" {
            while self.trace.values("documents").len() < documents.len() + 2 {
                self.documents.notified().await;
            }
        }
        Ok(())
    }
}

struct Handle(Arc<Trace>, Arc<Notify>, bool);
#[async_trait]
impl ElementHandle for Handle {
    async fn update(&self, _: UiActionSource) -> Result<()> {
        unreachable!()
    }
    async fn update_wire(&self, value: Value) -> Result<()> {
        let _: UiActionSource = serde_json::from_value(value.clone()).unwrap();
        self.0.push("documents", value);
        self.1.notify_one();
        Ok(())
    }
    async fn close(&self) -> Result<()> {
        self.0.push("closed", Value::Null);
        if self.2 {
            Err("close failed".into())
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl ExtensionUi for FakeUi {
    fn can_request(&self, form: &UiForm, audience: Option<Audience>) -> bool {
        assert!(matches!(audience, Some(Audience::Host)));
        self.trace.push(
            "forms",
            json!({"form":form.wire(),"options":{"audience":"host"}}),
        );
        self.available
    }
    async fn notify(&self, level: UiStatusSeverity, text: &str) -> Result<()> {
        self.trace
            .push("notices", json!({"text":text,"level":level}));
        Ok(())
    }
    async fn status(&self, item: UiStatus) -> Result<()> {
        self.trace
            .push("statuses", serde_json::to_value(item).unwrap());
        Ok(())
    }
    async fn remove_status(&self, id: &str) -> Result<()> {
        self.trace.push("statuses", json!(id));
        Ok(())
    }
    async fn request(&self, form: UiForm, options: RequestOptions) -> Result<UiRequestResult> {
        assert!(
            self.available
                && options.signal.is_some()
                && matches!(options.audience, Some(Audience::Host))
        );
        self.trace.push(
            "forms",
            json!({"form":form.wire(),"options":{"audience":"host"}}),
        );
        Ok(serde_json::from_value(json!({"state":"answered","answer":{"kind":"form","actionId":self.answer,"outcome":if self.answer=="open" {"submit"} else {"cancel"},"values":{}}})).unwrap())
    }
    async fn present(
        &self,
        _: UiActionSource,
        _: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        unreachable!()
    }
    async fn present_wire(
        &self,
        element: Value,
        options: PresentOptions,
    ) -> Result<Arc<dyn ElementHandle>> {
        assert!(options.signal.is_some());
        if let Some(gate) = &self.present_gate {
            *gate.signal.lock().unwrap() = options.signal.clone();
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        let _: UiActionSource = serde_json::from_value(element.clone()).unwrap();
        self.trace.push("documents", element);
        *self.on_action.lock().unwrap() = options.on_action;
        Ok(Arc::new(Handle(
            self.trace.clone(),
            self.documents.clone(),
            self.close_error,
        )))
    }
}
