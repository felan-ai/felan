use crate::{Error, Result, lifecycle::RegistryInputs, projection::LiveProjection};
use felan_engine::AgentSession;
use felan_extension::Extension;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::future::{Future, poll_fn};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::task::{Context, Poll};
use tokio::sync::{mpsc, oneshot};

use crate::shutdown_logs::ShutdownLogs;

async fn observe_provider_close<T>(
    waited: Option<&mut bool>,
    future: impl Future<Output = T>,
) -> T {
    let Some(waited) = waited else {
        return future.await;
    };
    let mut future = std::pin::pin!(future);
    poll_fn(|cx| {
        let value = future.as_mut().poll(cx);
        *waited |= value.is_pending();
        value
    })
    .await
}

pub type Extensions = Arc<dyn Fn(&str) -> Option<Box<dyn Extension>> + Send + Sync>;
pub(crate) type Sender = Arc<crate::server::output::Output>;

type AttachmentMap = IndexMap<String, (Sender, Option<u64>)>;

#[derive(Default)]
pub(crate) struct Attachments {
    clients: Mutex<AttachmentMap>,
    native: Arc<AtomicBool>,
}
impl Attachments {
    pub(crate) fn clients(&self) -> impl std::ops::Deref<Target = AttachmentMap> + '_ {
        self.clients.lock().unwrap()
    }
    pub(crate) fn native_flag(&self) -> Arc<AtomicBool> {
        self.native.clone()
    }
    pub(crate) fn attach(&self, id: String, out: Sender, seq: Option<u64>, replaced: Option<&str>) {
        let mut clients = self.clients.lock().unwrap();
        if let Some(old) = replaced {
            clients.shift_remove(old);
        }
        clients.insert(id, (out, seq));
        self.update_native(&clients);
    }
    fn detach(&self, id: &str) -> bool {
        let mut clients = self.clients.lock().unwrap();
        let Some((_, seq)) = clients.shift_remove(id) else {
            return false;
        };
        if seq.is_some() {
            self.update_native(&clients);
        }
        clients.is_empty()
    }
    pub(crate) fn take(&self) -> AttachmentMap {
        let mut clients = self.clients.lock().unwrap();
        let taken = std::mem::take(&mut *clients);
        self.native.store(false, Ordering::Release);
        taken
    }
    pub(crate) fn replace(&self, new: AttachmentMap) {
        let mut clients = self.clients.lock().unwrap();
        *clients = new;
        self.update_native(&clients);
    }
    fn update_native(&self, clients: &AttachmentMap) {
        self.native.store(
            clients.values().any(|(_, seq)| seq.is_some()),
            Ordering::Release,
        );
    }
    pub(crate) fn retain(&self, mut keep: impl FnMut(&mut (Sender, Option<u64>)) -> bool) {
        let mut clients = self.clients.lock().unwrap();
        let mut removed_native = false;
        clients.retain(|_, client| {
            if keep(client) {
                true
            } else {
                removed_native |= client.1.is_some();
                false
            }
        });
        if removed_native {
            self.update_native(&clients);
        }
    }
}

#[derive(Default)]
pub(crate) struct LlamaUi {
    pub command_running: AtomicBool,
    pub answer_ack: Mutex<Option<oneshot::Receiver<()>>>,
}

pub(crate) struct Entry {
    pub last_detached: std::sync::atomic::AtomicU64,
    pub continuation_lane: tokio::sync::Mutex<()>,
    pub title_lane: tokio::sync::Mutex<()>,
    pub ui: crate::ui_vocabulary::UiVocabulary,
    pub services: felan_extension::services::Services,
    pub context_ui: Arc<crate::context_ui::DaemonUi>,
    pub engine: Arc<AgentSession>,
    pub execution_limits: crate::executions::Limits,
    pub dynamic_savings: Option<Arc<crate::provider::usage::DynamicThinkingReporter>>,
    pub actions: Arc<crate::session_services::OpeningActions>,
    pub process_runtime: Arc<crate::process_runtime::ProcessRuntime>,
    pub runtime: Arc<dyn felan_runtime::AgentRuntime>,
    pub shells: tokio::sync::watch::Sender<IndexMap<String, felan_models::CancellationToken>>,
    pub projection: LiveProjection,
    pub model_registry: Arc<felan_extension::providers::SessionModels>,
    pub catalog_models: Arc<tokio::sync::watch::Sender<Arc<Vec<Value>>>>,
    pub llama: Option<LlamaUi>,
    pub scope: Option<uuid::Uuid>,
    pub worker: Option<tokio::sync::Mutex<()>>,
    pub run_done: tokio::sync::watch::Sender<bool>,
    pub held: AtomicBool,
    pub cancelling: AtomicBool,
    pub closing: AtomicBool,
    pub busy: Arc<AtomicBool>,
    pub attachments: Attachments,
    pub history_listeners: Arc<crate::session_services::HistoryListeners>,
    pub frames: Arc<Mutex<mpsc::UnboundedReceiver<Result<Value>>>>,
    pub barrier: mpsc::Sender<oneshot::Sender<()>>,
    pub remote: Option<crate::remote::Remote>,
}
impl Entry {
    pub(crate) async fn llama_catalog(&self) -> Result<Vec<Value>> {
        let mut models = self
            .model_registry
            .get_available()
            .await
            .map_err(crate::provider::fail)?;
        crate::provider::local::llama::order_models(&mut models);
        Ok(models.iter().map(|model| json!(model)).collect())
    }

    pub(crate) fn stage_llama_catalog(
        &self,
        projection: &mut crate::projection::SessionProjection,
        models: Vec<Value>,
    ) {
        if self.catalog_models.send_if_modified(|previous| {
            if **previous == models {
                return false;
            }
            *previous = Arc::new(models);
            true
        }) {
            projection.schedule();
        }
    }

    pub async fn cancel_views(&self) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        let signal = felan_models::CancellationToken::new();
        let close = async {
            for _ in 0..8 {
                let actions=self.projection.with_state(|p,_,_| Ok(p.presentations().into_iter().filter_map(|view| {
                    let action=view["actions"].as_array()?.iter().find(|a| a["target"]=="element" && a["outcome"]=="cancel")?;
                    if !seen.insert((view["id"].as_str()?.to_owned(),view["revision"].as_u64()?)){return None;}
                    Some(json!({"elementId":view["id"],"revision":view["revision"],"actionId":action["id"],"outcome":"cancel","values":{}}))
                }).collect::<Vec<_>>()))?;
                if actions.is_empty() {
                    break;
                }
                for action in actions {
                    let _ = self
                        .ui
                        .dispatch(
                            &action,
                            felan_extension::ui::ActionContext {
                                request_id: uuid::Uuid::new_v4().to_string(),
                                signal: signal.clone(),
                            },
                        )
                        .await;
                }
            }
            Ok(())
        };
        let result = tokio::time::timeout(std::time::Duration::from_millis(250), close).await;
        signal.cancel();
        result.unwrap_or(Ok(()))
    }
    pub fn cancel_shells(&self) {
        for signal in self.shells.borrow().values() {
            signal.cancel();
        }
    }
    pub async fn wait_shells(&self) {
        let _ = self.shells.subscribe().wait_for(|s| s.is_empty()).await;
    }
    pub fn detach(&self, id: &str) -> bool {
        let last = self.attachments.detach(id);
        if last {
            self.last_detached
                .store(crate::lifecycle::now(), Ordering::Release);
        }
        if last || self.attachments.clients().is_empty() {
            self.projection.clear_history_cache();
        }
        last
    }
    pub fn publish(&self, frame: Value) {
        self.history_listeners.publish(&frame);
        let mut encoded = None;
        self.attachments.retain(|(out, _)| {
            match encoded.get_or_insert_with(|| crate::server::output::Frame::new(&frame)) {
                Ok(encoded) => out.send_frame(encoded).is_ok(),
                Err(_) => {
                    out.closed.cancel();
                    false
                }
            }
        });
        if let Some(remote) = &self.remote {
            remote.observe(frame);
        }
    }
    /// Sends the frames the projection has queued to the current attachments without waiting for the pump.
    /// Stops at a queued projection error and returns it.
    pub fn publish_queued(&self) -> Result<()> {
        let mut frames = self.frames.lock().unwrap();
        self.drain_frames(&mut frames)
    }
    fn drain_frames(&self, frames: &mut mpsc::UnboundedReceiver<Result<Value>>) -> Result<()> {
        while let Ok(frame) = frames.try_recv() {
            self.publish_projection_frame(frames, frame)?;
        }
        Ok(())
    }
    fn publish_projection_frame(
        &self,
        frames: &mut mpsc::UnboundedReceiver<Result<Value>>,
        frame: Result<Value>,
    ) -> Result<()> {
        match frame {
            Ok(frame) => self.publish(frame),
            Err(error) => {
                frames.close();
                while frames.try_recv().is_ok() {}
                return Err(error);
            }
        }
        Ok(())
    }
    pub(crate) fn poll_frame(&self, cx: &mut Context<'_>) -> Poll<Option<Result<()>>> {
        let mut frames = self.frames.lock().unwrap();
        frames
            .poll_recv(cx)
            .map(|frame| frame.map(|frame| self.publish_projection_frame(&mut frames, frame)))
    }
    pub async fn flush(&self) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        let err = || Error::new("unavailable", "Session projection stopped.");
        self.barrier.send(tx).await.map_err(|_| err())?;
        rx.await.map_err(|_| err())
    }
}

#[derive(Default)]
pub(crate) struct Entries {
    resident: IndexMap<String, Arc<Entry>>,
    owners: std::collections::HashMap<String, crate::session_threads::SessionOwner>,
    pub(crate) early_evictions: IndexMap<String, u64>,
}
impl Entries {
    pub(crate) fn insert(&mut self, id: String, entry: Arc<Entry>) {
        self.early_evictions.swap_remove(&id);
        self.resident.insert(id, entry);
    }

    pub(crate) fn shift_remove(&mut self, id: &str) {
        self.owners.remove(id);
        self.early_evictions.swap_remove(id);
        self.resident.shift_remove(id);
    }
}

pub(crate) struct Registry {
    pub recovery: Mutex<felan_store::RecoveryPlan>,
    pub restoring: AtomicBool,
    pub processes: crate::processes::Processes,
    pub process_adapter: Option<Arc<dyn crate::processes::DetachedProcessAdapter>>,
    pub executions: crate::executions::Executions,
    pub history_listeners: Arc<crate::session_services::HistoryListeners>,
    pub broker: crate::broker::Broker,
    pub remote: std::sync::OnceLock<crate::remote::Remote>,
    pub remote_tasks: Mutex<IndexMap<String, Value>>,
    pub host: std::sync::OnceLock<crate::provider::HostServices>,
    pub input: RegistryInputs,
    pub agent_logs: ShutdownLogs,
    pub extensions: Extensions,
    pub session_extension: Option<crate::server::SessionExtensionFactory>,
    pub projector: Option<Arc<crate::projection::Projector>>,
    pub entries: Mutex<Entries>,
    pub opening: tokio::sync::Mutex<()>,
    pub(crate) session_threads: Option<crate::session_threads::SessionThreads>,
    pub policy_lane: Mutex<()>,
    pub draining: AtomicBool,
    pub stopping: AtomicBool,
    pub fenced: AtomicBool,
    #[cfg(unix)]
    pub host_workers: crate::workers::HostWork,
}
impl Registry {
    pub fn new(
        input: RegistryInputs,
        extensions: Extensions,
        projector: Option<Arc<crate::projection::Projector>>,
        process_adapter: Option<Arc<dyn crate::processes::DetachedProcessAdapter>>,
    ) -> Result<Self> {
        let session_threads = crate::session_threads::SessionThreads::from_env()?;
        let mut recovery = felan_store::RecoveryPlan::default();
        {
            let mut store = input.store.lock().unwrap();
            if store.needs_recovery() {
                let held = store.held_runs()?;
                recovery = store.recover(&held)?.value;
                store.clear_held_runs()?;
            }
            let db = store.database();
            if db.record("settings", "settings")?.is_none() {
                db.transaction(|db|db.put_record("settings","settings",&felan_json::to_string(&json!({"version":1,"settings":{"installId":uuid::Uuid::new_v4().to_string(),"share":"on-request","projects":[]}}))))?;
            }
        }
        let agent_logs = ShutdownLogs::new(input.owner.clone(), session_threads.is_some());
        Ok(Self {
            restoring: (!recovery.continue_runs.is_empty()
                || !recovery.restore_sessions.is_empty())
            .into(),
            recovery: Mutex::new(recovery),
            session_threads,
            opening: Default::default(),
            policy_lane: Default::default(),
            processes: Default::default(),
            process_adapter,
            executions: Default::default(),
            history_listeners: Default::default(),
            broker: Default::default(),
            remote: Default::default(),
            remote_tasks: Default::default(),
            host: Default::default(),
            agent_logs,
            input,
            extensions,
            session_extension: None,
            projector,
            entries: Default::default(),
            draining: false.into(),
            stopping: false.into(),
            fenced: false.into(),
            #[cfg(unix)]
            host_workers: Default::default(),
        })
    }
    pub(crate) fn session_owner(
        &self,
        id: &str,
    ) -> Result<Option<crate::session_threads::SessionOwner>> {
        let Some(threads) = &self.session_threads else {
            return Ok(None);
        };
        if id.is_empty() {
            return Ok(None);
        }
        if let Ok(entry) = self.entry(id) {
            return threads
                .reserve(entry.process_runtime.root_session())
                .map(Some);
        }
        let row = self.input.store.lock().unwrap().find_session_metadata(id)?;
        threads
            .reserve(
                row.as_ref()
                    .and_then(|row| row["root"].as_str())
                    .unwrap_or(id),
            )
            .map(Some)
    }

    pub(crate) fn resident_owner(
        &self,
        id: &str,
    ) -> Result<Option<crate::session_threads::SessionOwner>> {
        let Some(threads) = &self.session_threads else {
            return Ok(None);
        };
        let entries = self.entries.lock().unwrap();
        entries
            .resident
            .get(id)
            .map(|entry| threads.reserve(entry.process_runtime.root_session()))
            .transpose()
    }

    pub(crate) async fn on_owner<T, F>(
        self: &Arc<Self>,
        id: &str,
        action: impl FnOnce(Arc<Self>, String) -> F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T>> + Send + 'static,
    {
        let owner = self.session_owner(id)?;
        let future = action(self.clone(), id.into());
        if let Some(owner) = owner.filter(|owner| owner.is_remote()) {
            crate::session_threads::on(owner, future).await
        } else {
            future.await
        }
    }

    pub(crate) fn install_entry(&self, id: String, entry: Arc<Entry>) -> Result<()> {
        let mut entries = self.entries.lock().unwrap();
        if let Some(threads) = &self.session_threads {
            let owner = threads.reserve(entry.process_runtime.root_session())?;
            if owner.is_remote() {
                return Err(Error::new(
                    "unavailable",
                    "Session opened on the wrong thread.",
                ));
            }
            entries.owners.insert(id.clone(), owner);
        }
        entries.insert(id, entry);
        Ok(())
    }

    pub fn entry(&self, id: &str) -> Result<Arc<Entry>> {
        self.entries
            .lock()
            .unwrap()
            .resident
            .get(id)
            .cloned()
            .ok_or_else(|| Error::new("not_found", "not_found"))
    }
    pub(crate) fn with_revision_store<T>(
        &self,
        id: &str,
        apply: impl FnOnce(&mut felan_store::ControlStore, Option<&Entry>) -> Result<T>,
    ) -> Result<T> {
        let entry = self.entry(id).ok();
        if let Some(entry) = &entry
            && self
                .session_owner(id)?
                .is_some_and(|owner| owner.is_remote())
        {
            // Attach keeps the policy lane across its snapshot and subscription. The projection
            // lock also covers the interval between taking a revision and queuing its frame.
            let _policy = self.policy_lane.lock().unwrap();
            return entry
                .projection
                .with_state(|_, _, store| apply(store, Some(entry)));
        }
        apply(&mut self.input.store.lock().unwrap(), entry.as_deref())
    }
    pub(crate) fn publish_revisioned(&self, entry: &Entry, frame: Value) -> Result<()> {
        self.publish_revisioned_after(entry, Vec::new(), frame)
    }
    pub(crate) fn publish_revisioned_after(
        &self,
        entry: &Entry,
        pending: Vec<Value>,
        frame: Value,
    ) -> Result<()> {
        // The pump keeps this lock through delivery, so it cannot leave an older frame in flight.
        let mut queue = entry.frames.lock().unwrap();
        entry.drain_frames(&mut queue).inspect_err(|_| {
            self.fenced.store(true, Ordering::Release);
        })?;
        if queue.is_closed() {
            return Err(Error::new("unavailable", "Session projection stopped."));
        }
        for earlier in pending {
            entry.publish(earlier);
        }
        entry.publish(frame);
        Ok(())
    }
    pub fn principal(&self) -> String {
        let t = self.input.owner.target();
        format!("local:{}:{}", t.principal(), t.namespace_id())
    }
    pub fn check(&self) -> Result<()> {
        self.input.owner.assert_current()?;
        if self.fenced.load(Ordering::Acquire) {
            Err(Error::new("unavailable", "Session projection failed."))
        } else {
            Ok(())
        }
    }
    pub fn host_models(&self) -> Arc<dyn felan_extension::providers::ModelRuntime> {
        self.input
            .providers
            .maintenance
            .model_runtime()
            .unwrap_or_else(|| self.input.models.clone())
    }

    pub async fn refresh_model_availability(
        &self,
        signal: felan_models::CancellationToken,
    ) -> Result<()> {
        self.check()?;
        let residents = self.residents();
        let work = residents
            .iter()
            .filter(|(_, entry)| !entry.closing.load(Ordering::Acquire))
            .map(|(_, entry)| async {
                let models = entry
                    .model_registry
                    .get_available()
                    .await
                    .map_err(crate::provider::fail)?;
                if signal.is_cancelled() || entry.closing.load(Ordering::Acquire) {
                    return Ok(());
                }
                self.check()?;
                let models: Vec<_> = models.iter().map(|model| json!(model)).collect();
                if entry.catalog_models.send_if_modified(|previous| {
                    if **previous == models {
                        return false;
                    }
                    *previous = Arc::new(models);
                    true
                }) {
                    entry
                        .projection
                        .with_state(|p, view, store| p.refresh(view, store))?;
                    if !entry.closing.load(Ordering::Acquire) {
                        entry.flush().await?;
                    }
                }
                Ok(())
            });
        futures::future::join_all(work).await.into_iter().collect()
    }

    pub fn residents(&self) -> Vec<(String, Arc<Entry>)> {
        self.entries
            .lock()
            .unwrap()
            .resident
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
    pub async fn close(&self, id: &str, closed: bool) -> Result<()> {
        self.dispose(id, closed, false, None).await
    }

    pub(crate) async fn close_for_reload(&self, id: &str) -> Result<()> {
        let _opening = if self.session_threads.is_some() {
            Some(self.opening.lock().await)
        } else {
            None
        };
        self.dispose(id, false, true, None).await
    }

    pub(crate) async fn close_during_shutdown(self: &Arc<Self>, id: &str) -> Result<bool> {
        self.on_owner(id, |r, id| async move {
            let entry = r.entry(&id)?;
            entry.projection.with_state(|p, v, s| {
                p.settle_run(s, v, s.session_metadata(&id)?["run"]["id"].as_str())
            })?;
            let mut waited = false;
            r.dispose(&id, false, false, Some(&mut waited)).await?;
            Ok(waited)
        })
        .await
    }

    async fn dispose(
        &self,
        id: &str,
        closed: bool,
        preserve_view: bool,
        waited: Option<&mut bool>,
    ) -> Result<()> {
        let e = match self.entry(id) {
            Ok(entry) => entry,
            Err(error) => {
                let store = self.input.store.lock().unwrap();
                if !closed
                    && store.find_session_metadata(id)?.is_some_and(|row| {
                        row.get("parent").is_some()
                            && row.get("execution").is_none()
                            && row["residency"] == "evicted"
                    })
                {
                    return Ok(());
                }
                return Err(error);
            }
        };
        if e.worker.is_some() {
            return self.close_worker_entry(id, &e, closed, waited).await;
        }
        if closed {
            let children = {
                let root = e.process_runtime.root_session();
                let store = self.input.store.lock().unwrap();
                self.residents()
                    .into_iter()
                    .filter(|(child, entry)| {
                        if child == id
                            || entry.worker.is_none()
                            || entry.process_runtime.root_session() != root
                        {
                            return false;
                        }
                        let mut ancestor = child.clone();
                        while let Ok(row) = store.session_metadata(&ancestor) {
                            let Some(parent) = row["parent"].as_str() else {
                                break;
                            };
                            if parent == id {
                                return true;
                            }
                            ancestor = parent.into();
                        }
                        false
                    })
                    .collect::<Vec<_>>()
            };
            for (child, entry) in children.into_iter().rev() {
                self.close_worker_entry(&child, &entry, true, None).await?;
            }
        }
        self.close_entry(id, &e, closed, preserve_view, waited)
            .await
    }

    pub(crate) async fn close_registered_worker(&self, id: &str) -> Result<()> {
        if let Ok(entry) = self.entry(id) {
            return self.close_worker_entry(id, &entry, true, None).await;
        }
        self.close_evicted_worker(id)
    }

    fn close_evicted_worker(&self, id: &str) -> Result<()> {
        let mut store = self.input.store.lock().unwrap();
        let row = store.session_metadata(id)?;
        if row["state"] != "closed" && row.get("deletedAt").is_none() {
            store.transition_session_for_safety(id, "closed")?;
        }
        self.entries.lock().unwrap().early_evictions.swap_remove(id);
        Ok(())
    }

    async fn close_worker_entry(
        &self,
        id: &str,
        entry: &Entry,
        closed: bool,
        waited: Option<&mut bool>,
    ) -> Result<()> {
        let lane = entry
            .worker
            .as_ref()
            .ok_or_else(|| Error::new("unavailable", "Session is not a worker."))?;
        let _closing = lane.lock().await;
        if self.entry(id).is_err() {
            if closed {
                self.close_evicted_worker(id)?;
            }
            return Ok(());
        }
        entry.closing.store(true, Ordering::Release);
        entry.engine.request_close();
        self.close_entry(id, entry, closed, false, waited).await
    }

    async fn close_entry(
        &self,
        id: &str,
        e: &Entry,
        closed: bool,
        preserve_view: bool,
        waited: Option<&mut bool>,
    ) -> Result<()> {
        e.engine.suspend_cache_warming(true);
        e.context_ui.cancel_dialogs();
        e.cancel_views().await?;
        e.cancel_shells();
        e.wait_shells().await;
        if e.busy.load(Ordering::Acquire) {
            e.engine.abort().await;
            let _ = e.run_done.subscribe().wait_for(|done| *done).await;
        }
        e.engine.wait_for_idle().await;
        let evict_held = e.held.load(Ordering::Acquire) && !closed;
        if !evict_held {
            e.projection.with_state(|p, v, s| {
                if closed {
                    p.settle_run(s, v, s.session_metadata(id)?["run"]["id"].as_str())?;
                }
                p.refresh(v, s)
            })?;
        }
        e.engine
            .shutdown(felan_extension::hooks::ShutdownReason::Quit, None)
            .await;
        let rows = self.input.store.lock().unwrap().resources(Some(id))?;
        for row in rows {
            if let Some(process) = self.processes.handle(row["id"].as_str().unwrap()) {
                process
                    .dispose()
                    .await
                    .map_err(|e| Error::new("unavailable", e.to_string()))?;
            }
        }
        e.process_runtime.revoke();
        e.services.revoke();
        e.context_ui.dispose();
        e.ui.dispose().await?;
        e.projection.with_state(|p, _, s| {
            if evict_held {
                s.evict_held_session(id)?;
                return Ok(());
            }
            p.transition_for_safety(s, if closed { "closed" } else { "evicted" }, None)
        })?;
        e.flush().await?;
        if let Some(scope) = e.scope {
            observe_provider_close(waited, self.input.providers.close_session(scope)).await?;
        }
        self.entries.lock().unwrap().shift_remove(id);
        if !preserve_view {
            self.history_listeners.clear(id);
        }
        Ok(())
    }
}
