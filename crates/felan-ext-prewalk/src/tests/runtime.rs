use async_trait::async_trait;
use felan_runtime::*;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub(super) struct Runtime {
    pub(super) root: PathBuf,
    pub(super) enabled: bool,
    pub(super) calls: Mutex<Vec<Value>>,
    pub(super) logger: Arc<dyn Logger>,
}
#[async_trait]
impl Classifier for Runtime {
    async fn classify(
        &self,
        state: &Value,
        q: &ClassifierQuestions,
        signal: Option<&CancellationToken>,
    ) -> Result<ClassifierEvaluation> {
        self.calls
            .lock()
            .unwrap()
            .push(json!({"state":state,"questions":q,"signal":signal.is_some()}));
        let mut r = ClassifierEvaluation::default();
        for (k, v) in q {
            let ClassifierQuestion::Choice { criteria, .. } = v else {
                panic!("unexpected question")
            };
            r.answers.insert(
                k.clone(),
                ClassifierAnswer::Choice {
                    choice: criteria.first().unwrap().0.clone(),
                    confidence: None,
                    probabilities: None,
                },
            );
        }
        Ok(r)
    }
}
#[async_trait]
impl AgentRuntime for Runtime {
    fn cwd(&self) -> &Path {
        &self.root
    }
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Host
    }
    fn classifier(&self) -> Option<&dyn Classifier> {
        self.enabled.then_some(self)
    }
    fn logger(&self) -> &dyn Logger {
        self.logger.as_ref()
    }
    fn storage(&self, _: StorageScope) -> &dyn AgentRuntimeStorage {
        panic!("unexpected storage access")
    }
    async fn exec(&self, _: &str, _: &[String], _: &ExecOptions) -> Result<ExecResult> {
        panic!("unexpected process")
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> Result<ExecResult> {
        panic!("unexpected shell")
    }
    async fn read_file(&self, _: &Path, _: &FileReadOptions) -> Result<Vec<u8>> {
        panic!("unexpected file read")
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> Result<()> {
        panic!("unexpected file write")
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        panic!("unexpected directory read")
    }
    async fn mkdir(&self, _: &Path, _: bool) -> Result<()> {
        panic!("unexpected directory creation")
    }
    async fn remove(&self, _: &Path, _: bool) -> Result<()> {
        panic!("unexpected removal")
    }
    async fn read_agent_file(&self, _: &Path) -> Result<Vec<u8>> {
        panic!("unexpected agent file read")
    }
    fn get_environment_variable(&self, _: &str) -> Result<Option<String>> {
        panic!("unexpected environment lookup")
    }
}
