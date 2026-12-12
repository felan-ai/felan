use async_trait::async_trait;
use felan_runtime::*;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

static UUID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}").unwrap());
fn norm(s: &str) -> String {
    UUID.replace_all(s, "UUID").into_owned()
}
type Files = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;
struct Store {
    root: PathBuf,
    scope: &'static str,
    files: Files,
    calls: Arc<Mutex<Vec<Value>>>,
}
impl Store {
    fn path(&self, p: &Path) -> String {
        format!("{}/{}", self.root.display(), p.display()).replace('\\', "/")
    }
}
#[async_trait]
impl AgentRuntimeStorage for Store {
    fn root(&self) -> &Path {
        &self.root
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> Result<Vec<u8>> {
        self.calls
            .lock()
            .unwrap()
            .push(json!(["read", norm(&p.to_string_lossy()), o.max_bytes]));
        self.files
            .lock()
            .unwrap()
            .get(&self.path(p))
            .cloned()
            .ok_or(Error::message("missing"))
    }
    async fn write_file(&self, p: &Path, b: &[u8]) -> Result<()> {
        assert!(!p.is_absolute());
        self.files.lock().unwrap().insert(self.path(p), b.into());
        Ok(())
    }
    async fn remove(&self, p: &Path, _: bool) -> Result<()> {
        self.files.lock().unwrap().remove(&self.path(p));
        Ok(())
    }
    async fn mkdir(&self, p: &Path, r: bool) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(json!(["mkdir", self.scope, p, r]));
        Ok(())
    }
    async fn list_files(&self, _: &Path, _: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        unreachable!()
    }
    async fn append_file(&self, _: &Path, _: &[u8]) -> Result<()> {
        unreachable!()
    }
}
pub struct Runtime {
    row: Value,
    session: Store,
    agent: Store,
    files: Files,
    logger: Arc<dyn Logger>,
    pub calls: Arc<Mutex<Vec<Value>>>,
    pub count: AtomicUsize,
    pub started: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}
impl Runtime {
    pub fn new(row: &Value) -> Arc<Self> {
        let files = Files::default();
        if let Some(source) = row["source"].as_str() {
            files.lock().unwrap().insert(
                row["path"].as_str().unwrap().into(),
                source.as_bytes().into(),
            );
        }
        let calls = Arc::default();
        let store = |scope| Store {
            root: match (row["mode"] == "windows", scope) {
                (true, "agent") => "C:/Agent",
                (true, _) => "C:/Session",
                (false, "agent") => "/agent",
                _ => "/session",
            }
            .into(),
            scope,
            files: files.clone(),
            calls: Arc::clone(&calls),
        };
        Arc::new(Self {
            session: store("session"),
            agent: store("agent"),
            files,
            row: row.clone(),
            logger: create_silent_logger(),
            calls,
            count: 0.into(),
            started: Default::default(),
            release: Default::default(),
        })
    }
    pub fn session_files(&self) -> BTreeMap<String, String> {
        self.files
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.starts_with(&*self.session.root.to_string_lossy()))
            .map(|(k, v)| (k.clone(), String::from_utf8_lossy(v).into()))
            .collect()
    }
}
#[async_trait]
impl AgentRuntime for Runtime {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::Daytona
    }
    fn cwd(&self) -> &Path {
        Path::new("/work")
    }
    fn logger(&self) -> &dyn Logger {
        self.logger.as_ref()
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        if scope == StorageScope::Agent {
            &self.agent
        } else {
            &self.session
        }
    }
    async fn exec(&self, cmd: &str, args: &[String], opt: &ExecOptions) -> Result<ExecResult> {
        let i = self.count.fetch_add(1, Ordering::SeqCst);
        let options = &self.row["commands"][i];
        let mut actual = json!([
            cmd,
            args.iter().map(|s| norm(s)).collect::<Vec<_>>(),
            opt.cwd,
            opt.timeout,
            opt.max_output_bytes
        ]);
        if self.row.get("name").is_some() {
            actual
                .as_array_mut()
                .unwrap()
                .push(json!(opt.signal.is_some()));
        }
        assert_eq!(actual, *options, "exec {i}: {}", self.row["name"]);
        let res: ExecResult = serde_json::from_value(self.row["execResults"][i].clone()).unwrap();
        if i == 0 && self.row["name"] == "parallel-read-probe" {
            self.started.notify_one();
            self.release.notified().await;
        }
        if let Some(n) = args.iter().position(|x| x == "-o") {
            let out = args[n + 1].replace('\\', "/");
            let input = args[n + 2].replace('\\', "/");
            if input.contains("/staging/")
                && self.row["name"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("cancel-") || s == "parallel-read-shutdown")
            {
                self.started.notify_one();
                opt.signal.as_ref().unwrap().cancelled().await;
                return Ok(res);
            }
            if input.contains("/staging/")
                && self.row["name"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("parallel-read"))
            {
                self.started.notify_one();
                self.release.notified().await;
            }
            let mut files = self.files.lock().unwrap();
            let bytes = files.get(&input).expect("must stage source before exec");
            if input.contains("/staging/") && input.ends_with(".pdf") && opt.signal.is_some() {
                assert_eq!(bytes, b"%PDF-1.7\nreport");
            }
            if input.contains("/probe/") {
                assert_eq!(bytes, include_bytes!("../../src/probe.pdf"));
            }
            if res.code == 0 {
                let text = if input.contains("/probe/") {
                    if self.row["mode"] == "bad-probe" {
                        "wrong"
                    } else {
                        "Felan MarkItDown PDF probe"
                    }
                } else if self.row["name"] == "empty" {
                    "\r\n"
                } else {
                    "converted \x1b[31mmarkdown\r\n"
                };
                files.insert(out, text.as_bytes().into());
            }
        }
        Ok(res)
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> Result<Vec<u8>> {
        let p = &*p.to_string_lossy();
        if self.row["name"] == "input-limit" && self.row["path"] == p {
            assert_eq!(o.max_bytes, Some(20 << 20));
            return Err(Error::message("limit"));
        }
        if self.row["name"] == "output-limit" && p.contains("/staging/") && p.ends_with(".md") {
            assert_eq!(o.max_bytes, Some(10 << 20));
            return Err(Error::message("limit"));
        }
        self.files
            .lock()
            .unwrap()
            .get(p)
            .cloned()
            .ok_or(Error::message("missing"))
    }
    async fn write_file(&self, _: &Path, _: &[u8], _: &FileWriteOptions) -> Result<()> {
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
    async fn read_agent_file(&self, _: &Path) -> Result<Vec<u8>> {
        unreachable!()
    }
    async fn shell(&self, _: &str, _: &ShellOptions) -> Result<ExecResult> {
        unreachable!()
    }
    fn get_environment_variable(&self, _: &str) -> Result<Option<String>> {
        unreachable!()
    }
}
