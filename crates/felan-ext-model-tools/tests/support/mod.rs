use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_extension::{self as ext, services::*};
use felan_models as m;
use felan_runtime::*;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

pub struct Host {
    pub case: Value,
    pub signal: CancellationToken,
    pub log: Mutex<Vec<Value>>,
    uuids: Mutex<Vec<String>>,
    logger: Arc<dyn Logger>,
    calls: AtomicUsize,
    writes: AtomicUsize,
}
impl Host {
    pub fn new(case: Value) -> Arc<Self> {
        Arc::new(Self {
            case,
            signal: CancellationToken::new(),
            log: Default::default(),
            uuids: Default::default(),
            logger: create_silent_logger(),
            calls: 0.into(),
            writes: 0.into(),
        })
    }
    pub fn push(&self, v: Value) {
        self.log.lock().unwrap().push(v)
    }
    pub fn normalize(&self, s: &str) -> String {
        self.uuids
            .lock()
            .unwrap()
            .iter()
            .enumerate()
            .fold(s.to_string(), |s, (i, id)| {
                s.replace(id, &format!("00000000-0000-4000-8000-{:012}", i + 1))
            })
    }
}
#[async_trait]
impl Classifier for Host {
    fn can_evaluate(&self, _: &Value, _: &ClassifierQuestions) -> bool {
        self.push(json!(["admit"]));
        self.case["deny"] != true
    }
    async fn classify(
        &self,
        state: &Value,
        q: &ClassifierQuestions,
        s: Option<&CancellationToken>,
    ) -> Result<ClassifierEvaluation> {
        self.push(json!(["classify", state, q, s.is_some()]));
        if self.case["abort"] == "classify" {
            s.unwrap().cancel()
        }
        if self.case["providerError"] == true {
            return Err(Error::message("private"));
        }
        Ok(serde_json::from_value(self.case["evaluation"].clone()).unwrap())
    }
}
#[async_trait]
impl ModelsService for Host {
    fn classifier(&self) -> Option<&dyn Classifier> {
        panic!("the tool must use the runtime classifier")
    }
    async fn get_available(
        &self,
        _: Option<&str>,
        _: Option<&CancellationToken>,
    ) -> ext::Result<Vec<TextModelInfo>> {
        unreachable!()
    }
    async fn complete_simple(
        &self,
        _: &m::ModelReference,
        _: m::Context,
        _: ModelCallOptions,
    ) -> ext::Result<m::AssistantMessage> {
        unreachable!()
    }
    fn stream_simple(
        &self,
        _: &m::ModelReference,
        _: m::Context,
        _: ModelCallOptions,
    ) -> m::AssistantMessageEventStream {
        unreachable!()
    }
    async fn get_available_images(
        &self,
        provider: Option<&str>,
        s: Option<&CancellationToken>,
    ) -> ext::Result<Vec<ImageModelInfo>> {
        self.push(json!(["discover", "image", provider, s.is_some()]));
        let sequence = self.case["discovery"].as_array().unwrap();
        let i = self.calls.fetch_add(1, Ordering::Relaxed);
        if self.case["overlap"] == true && i > 0 {
            tokio::task::yield_now().await;
        }
        match sequence[i.min(sequence.len() - 1)].as_str().unwrap() {
            "err" => Err("private".into()),
            "none" => Ok(vec![]),
            "abort" => {
                s.unwrap().cancel();
                Ok(vec![])
            }
            "ok" => {
                let v = &self.case["model"];
                let str = |k: &str| v[k].as_str().unwrap().into();
                Ok(vec![ImageModelInfo {
                    id: str("id"),
                    provider: str("provider"),
                    name: str("name"),
                    api: str("api"),
                    input: serde_json::from_value(v["input"].clone()).unwrap(),
                    output: serde_json::from_value(v["output"].clone()).unwrap(),
                    cost: serde_json::from_value(v["cost"].clone()).unwrap(),
                }])
            }
            _ => unreachable!(),
        }
    }
    async fn generate_images(
        &self,
        model: &m::ModelReference,
        ctx: ImagesContext,
        s: Option<&CancellationToken>,
    ) -> ext::Result<AssistantImages> {
        self.push(json!(["generate",model,{"input":ctx.input},s.is_some()]));
        if self.case["abort"] == "generate" {
            s.unwrap().cancel()
        }
        if self.case["providerError"] == true {
            return Err("private".into());
        }
        let r = &self.case["response"];
        Ok(AssistantImages {
            api: "fake-images".into(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            output: serde_json::from_value(r["output"].clone()).unwrap(),
            usage: serde_json::from_value(r["usage"].clone()).unwrap(),
            stop_reason: match r["stopReason"].as_str().unwrap() {
                "stop" => ImagesStopReason::Stop,
                "error" => ImagesStopReason::Error,
                "aborted" => ImagesStopReason::Aborted,
                _ => unreachable!(),
            },
            response_id: None,
            error_message: None,
            timestamp: 0,
        })
    }
}
#[async_trait]
impl ext::HostActions for Host {
    fn context(&self) -> ext::ExtensionContext {
        Default::default()
    }
    fn refresh_tools(&self) -> ext::Result<()> {
        self.push(json!(["tool"]));
        Ok(())
    }
    fn send_message(
        &self,
        _: ext::hooks::CustomMessage,
        _: ext::MessageOptions,
    ) -> ext::Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> ext::Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> ext::Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: m::Model, _: bool) -> ext::Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> ext::Result<()> {
        unreachable!()
    }
}
#[async_trait]
impl AgentRuntimeStorage for Host {
    fn root(&self) -> &Path {
        Path::new("/session")
    }
    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()> {
        if !recursive {
            let id = path.file_name().unwrap().to_str().unwrap();
            let uuid = uuid::Uuid::parse_str(id).unwrap();
            assert_eq!(uuid.get_version_num(), 4);
            let mut seen = self.uuids.lock().unwrap();
            assert!(!seen.iter().any(|s| s == id));
            seen.push(id.into());
        }
        self.push(json!([
            "mkdir",
            self.normalize(path.to_str().unwrap()),
            recursive
        ]));
        if !recursive && self.case["storage"] == "collision" {
            return Err(Error::message("collision"));
        }
        Ok(())
    }
    async fn write_file(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        self.push(json!([
            "write",
            self.normalize(path.to_str().unwrap()),
            STANDARD.encode(bytes)
        ]));
        let n = self.writes.fetch_add(1, Ordering::Relaxed);
        if n == 1 && self.case["storage"] == "fail" {
            return Err(Error::message("private"));
        }
        if self.case["storage"] == "abort" {
            self.signal.cancel()
        }
        Ok(())
    }
    async fn remove(&self, path: &Path, recursive: bool) -> Result<()> {
        self.push(json!([
            "remove",
            self.normalize(path.to_str().unwrap()),
            recursive
        ]));
        Ok(())
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> Result<Vec<u8>> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> Result<()> {
        unreachable!()
    }
}
#[async_trait]
impl AgentRuntime for Host {
    fn classifier(&self) -> Option<&dyn Classifier> {
        (self.case["classifier"] == true).then_some(self)
    }
    fn cwd(&self) -> &Path {
        Path::new("/virtual")
    }
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn logger(&self) -> &dyn Logger {
        &*self.logger
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        assert_eq!(scope, StorageScope::Session);
        self.push(json!(["storage", "session"]));
        self
    }
    async fn read_file(&self, path: &Path, _: &FileReadOptions) -> Result<Vec<u8>> {
        self.push(json!(["read", path]));
        match self.case["read"].as_str() {
            Some("fail") => Err(Error::message("private")),
            Some("bad") => Ok(b"bad".to_vec()),
            _ => Ok(STANDARD.decode("iVBORw0KGgo=").unwrap()),
        }
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> Result<()> {
        unreachable!()
    }
    async fn read_agent_file(&self, _: &Path) -> Result<Vec<u8>> {
        unreachable!()
    }
    async fn exec(&self, _: &str, _: &[String], _: &ExecOptions) -> Result<ExecResult> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> Result<ExecResult> {
        unreachable!()
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn mkdir(&self, _: &Path, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn remove(&self, _: &Path, _: bool) -> Result<()> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> Result<Option<String>> {
        unreachable!()
    }
}
