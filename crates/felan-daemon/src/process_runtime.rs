use crate::{lifecycle::now, projection::bounded_text, registry::Registry};
use async_trait::async_trait;
use felan_runtime::*;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

fn err(e: impl ToString) -> Error {
    Error::message(e.to_string())
}

tokio::task_local! { static PASSIVE: (); }

#[derive(Default)]
struct Operations {
    active: AtomicUsize,
}
impl Operations {
    fn begin(&self) -> Option<Operation<'_>> {
        if PASSIVE.try_with(|_| ()).is_ok() {
            return None;
        }
        self.active.fetch_add(1, Ordering::AcqRel);
        Some(Operation(self))
    }
}
struct Operation<'a>(&'a Operations);
impl Drop for Operation<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub(crate) struct ProcessRuntime {
    registry: Weak<Registry>,
    session: String,
    root_session: String,
    raw: Arc<dyn AgentRuntime>,
    session_storage: ProcessStorage,
    agent_storage: ProcessStorage,
    operations: Arc<Operations>,
    logger: Option<Arc<dyn Logger>>,
    closed: Arc<AtomicBool>,
}
impl ProcessRuntime {
    pub(crate) fn new(
        registry: &Arc<Registry>,
        session: &str,
        root: &str,
        raw: Arc<dyn AgentRuntime>,
    ) -> Arc<Self> {
        let operations = Arc::new(Operations::default());
        let session_storage = ProcessStorage {
            registry: Arc::downgrade(registry),
            session: session.into(),
            raw: raw.clone(),
            scope: StorageScope::Session,
            operations: operations.clone(),
        };
        Arc::new(Self {
            registry: Arc::downgrade(registry),
            session: session.into(),
            root_session: root.into(),
            logger: registry.agent_logs.logger(raw.clone()),
            agent_storage: ProcessStorage {
                scope: StorageScope::Agent,
                ..session_storage.clone()
            },
            session_storage,
            operations,
            raw,
            closed: Default::default(),
        })
    }
    pub(crate) fn root_session(&self) -> &str {
        &self.root_session
    }
    pub(crate) fn has_blocking_operations(&self) -> bool {
        self.operations.active.load(Ordering::Acquire) != 0
    }
    pub(crate) fn revoke(&self) {
        self.closed.store(true, Ordering::Release);
    }
    fn current(&self) -> Result<Arc<Registry>> {
        let r = self
            .registry
            .upgrade()
            .ok_or_else(|| err("Session runtime is closed to new work."))?;
        if self.closed.load(Ordering::Acquire) {
            return Err(err("Session runtime is closed to new work."));
        }
        r.check().map_err(err)?;
        Ok(r)
    }
    async fn start<P: AgentRuntimeProcess + ?Sized + 'static>(
        &self,
        id: &str,
        kind: &str,
        cmd: &str,
        transport: bool,
        start: impl Future<Output = Result<Arc<P>>> + Send,
    ) -> Result<Arc<Tracked<P>>> {
        let _operation = self.operations.begin();
        let r = self.current()?;
        if r.draining.load(Ordering::Acquire) {
            return Err(err("Session runtime is closed to new work."));
        }
        if r.input
            .store
            .lock()
            .unwrap()
            .resource(id)
            .map_err(err)?
            .is_some()
        {
            return Err(err("Process identity is already registered."));
        }
        let mut view = json!({"id":id,"session":self.session,"root":self.root_session,"kind":kind,"state":"running","command":bounded_text(cmd,16384),"startedAt":now(),"controllable":false,"outputOffset":0});
        r.processes.update(&r, &view, true).map_err(err)?;
        let raw = match start.await {
            Ok(p) => p,
            Err(e) => {
                view["state"] = "missing".into();
                r.processes.update(&r, &view, true).map_err(err)?;
                return Err(e);
            }
        };
        view["startedAt"] = now().into();
        view["controllable"] = true.into();
        if let Err(e) = self
            .current()
            .and_then(|_| r.processes.update(&r, &view, true).map_err(err))
        {
            let _ = raw.dispose().await;
            return Err(e);
        }
        let process = Arc::new(Tracked {
            owner: self.clone(),
            view: Mutex::new(view),
            raw,
            id: id.into(),
            transport,
            disposed: false.into(),
        });
        r.processes.register(id, process.clone(), transport);
        Ok(process)
    }
}
struct Tracked<P: ?Sized> {
    owner: ProcessRuntime,
    view: Mutex<Value>,
    id: String,
    transport: bool,
    disposed: AtomicBool,
    raw: Arc<P>,
}
impl<P: ?Sized> Tracked<P> {
    fn read_operation(&self) -> Option<Operation<'_>> {
        (!self.transport)
            .then(|| self.owner.operations.begin())
            .flatten()
    }
    fn current(&self) -> Result<Arc<Registry>> {
        if self.disposed.load(Ordering::Acquire) {
            return Err(err("Process handle is disposed."));
        }
        self.owner.current()
    }
    /// A read of one stream of a stdio process records an exit but leaves the output offset alone.
    fn record(&self, r: &Registry, snapshot: &ProcessSnapshot, advance: bool) -> Result<()> {
        let mut view = self.view.lock().unwrap();
        let known = view["outputOffset"].as_u64().unwrap();
        let next = if advance {
            known.max(snapshot.next_offset)
        } else {
            known
        };
        let ended = view["state"] == "running" && !snapshot.running;
        if next != known || ended {
            view["outputOffset"] = next.into();
            if ended {
                view["state"] = "exited".into();
                view["controllable"] = false.into();
                if let Some(code) = snapshot.exit_code {
                    view["exitCode"] = code.into();
                }
            }
            r.processes.update(r, &view, ended).map_err(err)?;
        }
        Ok(())
    }
}
#[async_trait]
impl<P: AgentRuntimeProcess + ?Sized> AgentRuntimeProcess for Tracked<P> {
    fn pid(&self) -> Option<u32> {
        self.raw.pid()
    }
    async fn read(&self, offset: u64, o: &ProcessReadOptions) -> Result<ProcessSnapshot> {
        let _operation = self.read_operation();
        let r = self.current()?;
        let snapshot = self.raw.read(offset, o).await?;
        self.current()?;
        self.record(&r, &snapshot, true)?;
        Ok(snapshot)
    }
    async fn write(&self, data: &[u8]) -> Result<()> {
        let _operation = self.owner.operations.begin();
        self.current()?;
        self.raw.write(data).await
    }
    async fn interrupt(&self) -> Result<()> {
        let _operation = self.owner.operations.begin();
        self.current()?;
        self.raw.interrupt().await
    }
    async fn terminate(&self, signal: TerminationSignal) -> Result<()> {
        let _operation = self.owner.operations.begin();
        self.current()?;
        self.raw.terminate(signal).await
    }
    async fn dispose(&self) -> Result<()> {
        let _operation = self.owner.operations.begin();
        // A runtime may discard the exit state of a disposed handle, so it is read first.
        let unread = {
            let view = self.view.lock().unwrap();
            (view["state"] == "running" && !self.disposed.load(Ordering::Acquire))
                .then(|| view["outputOffset"].as_u64().unwrap())
        };
        let last = match unread {
            Some(offset) => {
                let options = ProcessReadOptions {
                    max_bytes: Some(0),
                    ..Default::default()
                };
                self.raw.read(offset, &options).await.ok()
            }
            None => None,
        };
        self.raw.dispose().await?;
        if self.disposed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if let Ok(r) = self.owner.current() {
            let mut view = self.view.lock().unwrap();
            if view["state"] == "running" {
                view["state"] = "exited".into();
                view["controllable"] = false.into();
                if let Some(code) = last.filter(|s| !s.running).and_then(|s| s.exit_code) {
                    view["exitCode"] = code.into();
                }
                r.processes.update(&r, &view, true).map_err(err)?;
            }
            r.processes.remove_handle(&self.id);
        }
        Ok(())
    }
}
#[async_trait]
impl AgentRuntimeStdioProcess for Tracked<dyn AgentRuntimeStdioProcess> {
    async fn read_stdout(&self, offset: u64, o: &ProcessReadOptions) -> Result<ProcessSnapshot> {
        let _operation = self.read_operation();
        let r = self.current()?;
        let snapshot = self.raw.read_stdout(offset, o).await?;
        self.current()?;
        self.record(&r, &snapshot, false)?;
        Ok(snapshot)
    }
    async fn read_stderr(&self, offset: u64, o: &ProcessReadOptions) -> Result<ProcessSnapshot> {
        let _operation = self.read_operation();
        let r = self.current()?;
        let snapshot = self.raw.read_stderr(offset, o).await?;
        self.current()?;
        self.record(&r, &snapshot, false)?;
        Ok(snapshot)
    }
    async fn close_input(&self) -> Result<()> {
        let _operation = self.owner.operations.begin();
        if self.disposed.load(Ordering::Acquire) {
            return Ok(());
        }
        self.current()?;
        self.raw.close_input().await
    }
}
#[async_trait]
impl AgentRuntimeTerminals for ProcessRuntime {
    async fn start_shell(
        &self,
        cmd: &str,
        o: &TerminalOptions,
    ) -> Result<Arc<dyn AgentRuntimeProcess>> {
        let id =
            o.id.clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let process: Arc<dyn AgentRuntimeProcess> = self
            .start(
                &id,
                "pty",
                cmd,
                false,
                self.raw
                    .terminals()
                    .ok_or_else(|| err("Terminals unavailable"))?
                    .start_shell(cmd, o),
            )
            .await?;
        Ok(process)
    }
    fn attach(&self, id: &str) -> Option<Arc<dyn AgentRuntimeProcess>> {
        let r = self.current().ok()?;
        let row = r.input.store.lock().unwrap().resource(id).ok()??;
        if row["session"] != self.session || row["kind"] != "pty" {
            return None;
        }
        r.processes.handle(id)
    }
}
#[async_trait]
impl AgentRuntimeProcesses for ProcessRuntime {
    async fn start_shell(
        &self,
        cmd: &str,
        o: &ShellProcessOptions,
    ) -> Result<Arc<dyn AgentRuntimeProcess>> {
        let process: Arc<dyn AgentRuntimeProcess> = self
            .start(
                &uuid::Uuid::new_v4().to_string(),
                "foreground",
                cmd,
                false,
                self.raw
                    .processes()
                    .ok_or_else(|| err("Processes unavailable"))?
                    .start_shell(cmd, o),
            )
            .await?;
        Ok(process)
    }
    async fn start_stdio(
        &self,
        cmd: &str,
        args: &[String],
        o: &StdioProcessOptions,
    ) -> Result<Arc<dyn AgentRuntimeStdioProcess>> {
        if o.unlisted {
            let _operation = self.operations.begin();
            self.current()?;
            return self
                .raw
                .processes()
                .ok_or_else(|| err("Processes unavailable"))?
                .start_stdio(cmd, args, o)
                .await;
        }
        let process: Arc<dyn AgentRuntimeStdioProcess> = self
            .start(
                &uuid::Uuid::new_v4().to_string(),
                "foreground",
                cmd,
                true,
                self.raw
                    .processes()
                    .ok_or_else(|| err("Processes unavailable"))?
                    .start_stdio(cmd, args, o),
            )
            .await?;
        Ok(process)
    }
}
#[async_trait]
impl AgentRuntime for ProcessRuntime {
    fn processes(&self) -> Option<&dyn AgentRuntimeProcesses> {
        self.raw
            .processes()
            .map(|_| self as &dyn AgentRuntimeProcesses)
    }
    fn terminals(&self) -> Option<&dyn AgentRuntimeTerminals> {
        self.raw
            .terminals()
            .map(|_| self as &dyn AgentRuntimeTerminals)
    }
    fn kind(&self) -> RuntimeKind {
        self.raw.kind()
    }
    fn cwd(&self) -> &Path {
        self.raw.cwd()
    }
    fn user_home(&self) -> Option<&Path> {
        self.raw.user_home()
    }
    fn classifier(&self) -> Option<&dyn Classifier> {
        self.raw.classifier()
    }
    fn logger(&self) -> &dyn Logger {
        self.logger.as_deref().unwrap_or_else(|| self.raw.logger())
    }
    fn private_runtime(&self) -> Option<&dyn AgentRuntimePrivateRuntime> {
        self.raw
            .private_runtime()
            .map(|_| self as &dyn AgentRuntimePrivateRuntime)
    }
    fn files(&self) -> Option<&dyn RuntimeFiles> {
        self.raw.files().map(|_| self as &dyn RuntimeFiles)
    }
    fn tasks(&self) -> Option<&dyn AgentRuntimeTasks> {
        Some(self)
    }
    fn storage(&self, scope: StorageScope) -> &dyn AgentRuntimeStorage {
        match scope {
            StorageScope::Session => &self.session_storage,
            StorageScope::Agent => &self.agent_storage,
        }
    }
    async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: &ExecOptions,
    ) -> Result<ExecResult> {
        let _operation = self.operations.begin();
        self.raw.exec(command, args, options).await
    }
    async fn shell(&self, command: &str, options: &ShellOptions) -> Result<ExecResult> {
        let _operation = self.operations.begin();
        self.raw.shell(command, options).await
    }
    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>> {
        let _operation = self.operations.begin();
        self.raw.read_file(path, options).await
    }
    async fn write_file(
        &self,
        path: &Path,
        content: &[u8],
        options: &FileWriteOptions,
    ) -> Result<()> {
        let _operation = self.operations.begin();
        self.raw.write_file(path, content, options).await
    }
    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        let _operation = self.operations.begin();
        self.raw.list_files(path, options).await
    }
    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()> {
        let _operation = self.operations.begin();
        self.raw.mkdir(path, recursive).await
    }
    async fn remove(&self, path: &Path, recursive: bool) -> Result<()> {
        let _operation = self.operations.begin();
        self.raw.remove(path, recursive).await
    }
    async fn read_agent_file(&self, path: &Path) -> Result<Vec<u8>> {
        let _operation = self.operations.begin();
        self.raw.read_agent_file(path).await
    }
    fn get_environment_variable(&self, name: &str) -> Result<Option<String>> {
        self.raw.get_environment_variable(name)
    }
    async fn passive(&self, operation: PassiveOperation<'_>) -> Result<()> {
        PASSIVE.scope((), self.raw.passive(operation)).await
    }
}

impl AgentRuntimeTasks for ProcessRuntime {
    fn changed(&self, tasks: &[AgentRuntimeTask]) {
        if let Some(inner) = self.raw.tasks() {
            inner.changed(tasks);
        }
        let Ok(registry) = self.current() else { return };
        let Some(remote) = registry.remote.get() else {
            return;
        };
        let tasks = json!(tasks);
        if registry
            .remote_tasks
            .lock()
            .unwrap()
            .insert(self.root_session.clone(), tasks.clone())
            .as_ref()
            == Some(&tasks)
        {
            return;
        }
        if let Ok(rows) = registry
            .input
            .store
            .lock()
            .unwrap()
            .session_metadatas_for_root(&self.root_session)
        {
            for row in rows.iter().filter(|row| row.get("deletedAt").is_none()) {
                remote.observe(json!({"v":1,"session":row["id"],"rev":row["revision"],"change":{"type":"tasks.updated"}}));
            }
        }
    }
}

impl ProcessRuntime {
    fn runtime_files(&self) -> Result<&dyn RuntimeFiles> {
        self.raw
            .files()
            .ok_or_else(|| err("Runtime files unavailable"))
    }
}

#[async_trait]
impl RuntimeFiles for ProcessRuntime {
    async fn inspect(&self, path: &Path) -> Result<RuntimeFileInfo> {
        let _operation = self.operations.begin();
        self.runtime_files()?.inspect(path).await
    }
    async fn canonical_path(&self, path: &Path) -> Result<PathBuf> {
        let _operation = self.operations.begin();
        self.runtime_files()?.canonical_path(path).await
    }
    async fn move_file(&self, source: &Path, target: &Path) -> Result<()> {
        let _operation = self.operations.begin();
        self.runtime_files()?.move_file(source, target).await
    }
    async fn remove_empty_directory(&self, path: &Path) -> Result<()> {
        let _operation = self.operations.begin();
        self.runtime_files()?.remove_empty_directory(path).await
    }
    async fn touch(&self, path: &Path, modified_at: f64) -> Result<()> {
        let _operation = self.operations.begin();
        self.runtime_files()?.touch(path, modified_at).await
    }
    async fn ensure_private_directory(&self, path: &Path, recursive: bool) -> Result<()> {
        let _operation = self.operations.begin();
        self.runtime_files()?
            .ensure_private_directory(path, recursive)
            .await
    }
    async fn snapshot(&self, path: &Path, max_bytes: usize) -> Result<RuntimeFileSnapshot> {
        let _operation = self.operations.begin();
        self.runtime_files()?.snapshot(path, max_bytes).await
    }
    async fn append(
        &self,
        path: &Path,
        content: &[u8],
        expected: Option<&RuntimeFileInfo>,
    ) -> Result<()> {
        let _operation = self.operations.begin();
        self.runtime_files()?.append(path, content, expected).await
    }
}

#[async_trait]
impl AgentRuntimePrivateRuntime for ProcessRuntime {
    async fn ensure_directory(&self, namespace: &str) -> Result<PathBuf> {
        let _operation = self.operations.begin();
        self.raw
            .private_runtime()
            .ok_or_else(|| err("Private runtime unavailable"))?
            .ensure_directory(namespace)
            .await
    }
}

#[derive(Clone)]
struct ProcessStorage {
    registry: Weak<Registry>,
    session: String,
    raw: Arc<dyn AgentRuntime>,
    scope: StorageScope,
    operations: Arc<Operations>,
}
impl ProcessStorage {
    fn observe_write(&self, path: &Path, content: &[u8]) -> Result<()> {
        if matches!(self.scope, StorageScope::Session)
            && let Some(registry) = self.registry.upgrade()
        {
            registry
                .observe_detached_process(&self.session, self.root(), path, content)
                .map_err(err)?;
        }
        Ok(())
    }
}

#[async_trait]
impl AgentRuntimeStorage for ProcessStorage {
    fn root(&self) -> &Path {
        self.raw.storage(self.scope).root()
    }
    async fn read_file(&self, path: &Path, options: &FileReadOptions) -> Result<Vec<u8>> {
        let _operation = self.operations.begin();
        self.raw.storage(self.scope).read_file(path, options).await
    }
    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<()> {
        let _operation = self.operations.begin();
        self.raw
            .storage(self.scope)
            .write_file(path, content)
            .await?;
        self.observe_write(path, content)
    }
    async fn replace_file(
        &self,
        path: &Path,
        content: &[u8],
        temporary_prefix: &str,
    ) -> Result<()> {
        let _operation = self.operations.begin();
        self.raw
            .storage(self.scope)
            .replace_file(path, content, temporary_prefix)
            .await?;
        self.observe_write(path, content)
    }
    async fn append_file(&self, path: &Path, content: &[u8]) -> Result<()> {
        let _operation = self.operations.begin();
        self.raw
            .storage(self.scope)
            .append_file(path, content)
            .await
    }
    async fn list_files(&self, path: &Path, options: &ListFilesOptions) -> Result<Vec<PathBuf>> {
        let _operation = self.operations.begin();
        self.raw.storage(self.scope).list_files(path, options).await
    }
    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()> {
        let _operation = self.operations.begin();
        self.raw.storage(self.scope).mkdir(path, recursive).await
    }
    async fn remove(&self, path: &Path, recursive: bool) -> Result<()> {
        let _operation = self.operations.begin();
        self.raw.storage(self.scope).remove(path, recursive).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn operation_count_tracks_active_futures_but_not_passive_ones() {
        use std::{
            future::pending,
            task::{Context, Waker},
        };

        let operations = Operations::default();
        {
            let mut work = std::pin::pin!(async {
                let _guard = operations.begin();
                pending::<()>().await;
            });
            assert!(
                work.as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
            assert_eq!(operations.active.load(Ordering::Acquire), 1);
            PASSIVE
                .scope((), async { assert!(operations.begin().is_none()) })
                .await;
            assert_eq!(operations.active.load(Ordering::Acquire), 1);
        }
        assert_eq!(operations.active.load(Ordering::Acquire), 0);
    }
}
