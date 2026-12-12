use async_trait::async_trait;
use felan_runtime::*;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::Notify;
tokio::task_local!(static PASSIVE: bool);
#[derive(Default)]
pub struct WriteGate {
    pub started: Notify,
    pub resume: Notify,
}
pub struct Runtime {
    shared: Mutex<std::collections::BTreeMap<String, std::sync::Arc<dyn AgentRuntimeProcess>>>,
    host: HostAgentRuntime,
    pub fault: Mutex<Value>,
    pub calls: AtomicUsize,
    pub writes: AtomicUsize,
    pub passive_calls: AtomicUsize,
    pub write_gate: Mutex<Option<(&'static str, Arc<WriteGate>)>>,
}
impl Runtime {
    pub fn new(host: HostAgentRuntime) -> Self {
        Self {
            host,
            shared: Default::default(),
            fault: Mutex::new(Value::Null),
            calls: AtomicUsize::new(0),
            writes: AtomicUsize::new(0),
            passive_calls: Default::default(),
            write_gate: Default::default(),
        }
    }
    pub fn reset(&self) {
        self.calls.store(0, Ordering::Relaxed);
        self.writes.store(0, Ordering::Relaxed)
    }
    pub fn budget(&self) -> Value {
        json!({"withinFive":self.calls.load(Ordering::Relaxed)<=5,"storageWrites":self.writes.load(Ordering::Relaxed)>0})
    }
    fn count(&self) {
        if PASSIVE.try_with(|b| *b).unwrap_or(false) {
            self.passive_calls.fetch_add(1, Ordering::Relaxed);
        } else {
            self.calls.fetch_add(1, Ordering::Relaxed);
        }
    }
    fn session(&self) -> &dyn AgentRuntimeStorage {
        self.host.storage(StorageScope::Session)
    }
}
#[async_trait]
impl AgentRuntimeStorage for Runtime {
    fn root(&self) -> &Path {
        self.session().root()
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> Result<Vec<u8>> {
        self.count();
        if p.ends_with("output.log") && self.fault.lock().unwrap()["readLog"] == true {
            return Err(Error::message("Path escapes storage root"));
        }
        self.session().read_file(p, o).await
    }
    async fn write_file(&self, p: &Path, b: &[u8]) -> Result<()> {
        self.count();
        self.writes.fetch_add(1, Ordering::Relaxed);
        {
            let mut f = self.fault.lock().unwrap();
            if f["file"].as_str().is_some_and(|s| p.ends_with(s))
                && (f["pid"] != true
                    || felan_json::parse(&String::from_utf8_lossy(b))
                        .is_ok_and(|v| v.get("pid").is_some()))
            {
                let msg = f["message"]
                    .as_str()
                    .unwrap_or("fixture write failed")
                    .to_string();
                *f = Value::Null;
                return Err(Error::message(msg));
            }
        }
        let gate = {
            let mut gate = self.write_gate.lock().unwrap();
            if gate.as_ref().is_some_and(|(file, _)| p.ends_with(file)) {
                gate.take().map(|(_, gate)| gate)
            } else {
                None
            }
        };
        if let Some(gate) = gate {
            gate.started.notify_one();
            gate.resume.notified().await;
        }
        self.session().write_file(p, b).await
    }
    async fn append_file(&self, p: &Path, b: &[u8]) -> Result<()> {
        self.count();
        self.session().append_file(p, b).await
    }
    async fn list_files(&self, p: &Path, o: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        self.count();
        if self.fault.lock().unwrap()["query"] == true {
            return Err(Error::message("fixture query failed"));
        }
        self.session().list_files(p, o).await
    }
    async fn mkdir(&self, p: &Path, r: bool) -> Result<()> {
        self.count();
        self.session().mkdir(p, r).await
    }
    async fn remove(&self, p: &Path, r: bool) -> Result<()> {
        self.count();
        self.session().remove(p, r).await
    }
}
#[async_trait]
impl AgentRuntime for Runtime {
    async fn passive(&self, f: PassiveOperation<'_>) -> Result<()> {
        PASSIVE.scope(true, f).await
    }
    fn kind(&self) -> RuntimeKind {
        self.host.kind()
    }
    fn cwd(&self) -> &Path {
        self.host.cwd()
    }
    fn logger(&self) -> &dyn Logger {
        self.host.logger()
    }
    fn processes(&self) -> Option<&dyn AgentRuntimeProcesses> {
        if self.fault.lock().unwrap()["noProcess"] == true {
            None
        } else {
            self.host.processes()
        }
    }
    fn terminals(&self) -> Option<&dyn AgentRuntimeTerminals> {
        if self.fault.lock().unwrap()["shared"] == true {
            Some(self)
        } else {
            self.host.terminals()
        }
    }
    fn storage(&self, s: StorageScope) -> &dyn AgentRuntimeStorage {
        if s == StorageScope::Session {
            self
        } else {
            self.host.storage(s)
        }
    }
    async fn shell(&self, c: &str, o: &ShellOptions) -> Result<ExecResult> {
        self.count();
        let f = self.fault.lock().unwrap().clone();
        if f["groupFailure"] == true
            && (c.starts_with("kill -TERM -") || c.starts_with("kill -KILL -"))
        {
            return Ok(ExecResult {
                code: 1,
                killed: false,
                stdout: String::new(),
                stderr: "fixture group failure".into(),
                truncated: None,
            });
        }
        if c.starts_with("tail -c ") && f["tail"].is_object() {
            return serde_json::from_value(f["tail"].clone())
                .map_err(|e| Error::message(e.to_string()));
        }
        if f["probe"].is_object() && c.starts_with("missing=") {
            return serde_json::from_value(f["probe"].clone())
                .map_err(|e| Error::message(e.to_string()));
        }
        let mut r = self.host.shell(c, o).await?;
        if f["omitWaitFlag"] == true && r.stdout.starts_with("done\n") {
            if let Some((s, _)) = r.stdout.trim_end_matches('\n').rsplit_once('\n') {
                r.stdout = s.into();
            }
            r.killed = true;
            r.code = 143
        }
        Ok(r)
    }
    async fn exec(&self, c: &str, a: &[String], o: &ExecOptions) -> Result<ExecResult> {
        self.host.exec(c, a, o).await
    }
    async fn read_file(&self, p: &Path, o: &FileReadOptions) -> Result<Vec<u8>> {
        self.host.read_file(p, o).await
    }
    async fn write_file(&self, p: &Path, b: &[u8], o: &FileWriteOptions) -> Result<()> {
        self.host.write_file(p, b, o).await
    }
    async fn list_files(&self, p: &Path, o: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        self.host.list_files(p, o).await
    }
    async fn mkdir(&self, p: &Path, r: bool) -> Result<()> {
        self.host.mkdir(p, r).await
    }
    async fn remove(&self, p: &Path, r: bool) -> Result<()> {
        self.host.remove(p, r).await
    }
    async fn read_agent_file(&self, p: &Path) -> Result<Vec<u8>> {
        self.host.read_agent_file(p).await
    }
    fn get_environment_variable(&self, n: &str) -> Result<Option<String>> {
        self.host.get_environment_variable(n)
    }
}

#[async_trait]
impl AgentRuntimeTerminals for Runtime {
    fn attach(&self, id: &str) -> Option<std::sync::Arc<dyn AgentRuntimeProcess>> {
        self.shared.lock().unwrap().get(id).cloned()
    }
    async fn start_shell(
        &self,
        c: &str,
        o: &TerminalOptions,
    ) -> Result<std::sync::Arc<dyn AgentRuntimeProcess>> {
        let p = self.host.terminals().unwrap().start_shell(c, o).await?;
        if let Some(id) = &o.id {
            self.shared.lock().unwrap().insert(id.clone(), p.clone());
        }
        Ok(p)
    }
}
impl Runtime {
    pub async fn dispose_shared(&self) {
        let owned = std::mem::take(&mut *self.shared.lock().unwrap());
        for p in owned.into_values() {
            if p.read(0, &Default::default()).await.unwrap().running {
                p.terminate(TerminationSignal::Kill).await.unwrap()
            }
            p.dispose().await.unwrap()
        }
    }
}
