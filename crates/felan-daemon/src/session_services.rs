pub(crate) mod history;
use crate::{Error, Result, executions::check_signal, provider::ServicePort, registry::Registry};
use async_trait::async_trait;
use felan_extension::services::*;
use felan_models::CancellationToken;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Weak};
use tokio::{sync::Notify, task::AbortHandle};
use uuid::Uuid;

type Listener = Arc<dyn Fn(SessionsEvent) + Send + Sync>;

struct HistorySubscription {
    changed: Arc<Notify>,
    worker: AbortHandle,
}
impl Drop for HistorySubscription {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

#[derive(Default)]
pub(crate) struct HistoryListeners(Mutex<IndexMap<String, IndexMap<Uuid, HistorySubscription>>>);
impl HistoryListeners {
    fn subscribe(self: &Arc<Self>, id: String, listener: Listener) -> impl Fn() + use<> {
        let token = Uuid::new_v4();
        let changed = Arc::new(Notify::new());
        let signal = changed.clone();
        let session = id.clone();
        // Some publishers still hold the store lock. A listener may read history or unsubscribe.
        // A frame costs one stored permit here: the frames of a stream that arrive before the listener
        // has run are one notification, where the original calls the listener for each (I-038).
        let worker = tokio::spawn(async move {
            loop {
                signal.notified().await;
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    listener(SessionsEvent::History(session.clone()));
                }));
            }
        });
        self.0
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_default()
            .insert(
                token,
                HistorySubscription {
                    changed,
                    worker: worker.abort_handle(),
                },
            );
        let listeners = Arc::downgrade(self);
        move || {
            if let Some(listeners) = listeners.upgrade() {
                let mut all = listeners.0.lock().unwrap();
                if let Some(session) = all.get_mut(&id) {
                    session.shift_remove(&token);
                    if session.is_empty() {
                        all.shift_remove(&id);
                    }
                }
            }
        }
    }

    pub(crate) fn publish(&self, frame: &Value) {
        if let Some(id) = frame["session"].as_str()
            && let Some(listeners) = self.0.lock().unwrap().get(id)
        {
            for listener in listeners.values() {
                listener.changed.notify_one();
            }
        }
    }

    pub(crate) fn clear(&self, id: &str) {
        self.0.lock().unwrap().shift_remove(id);
    }
}

struct SessionServices {
    registry: Weak<Registry>,
    history: Arc<dyn SessionsHistory>,
}
impl SessionServices {
    fn registry(&self) -> SessionResult<Arc<Registry>> {
        let error = || SessionError::new(SessionErrorCode::Unavailable, None);
        let registry = self.registry.upgrade().ok_or_else(error)?;
        registry.check().map_err(|_| error())?;
        registry.entry(&self.current().id).map_err(|_| error())?;
        Ok(registry)
    }
}
#[async_trait]
impl ServicePort for SessionServices {
    fn extension(self: Arc<Self>, key: &str) -> Option<ProvidedService> {
        match key {
            "felan.sessions.history@1" => Some(ProvidedService::new(
                &SESSIONS_HISTORY_SERVICE,
                self.history.clone(),
            )),
            "felan.sessions@1" => Some(ProvidedService::new(&SESSIONS_SERVICE, self)),
            _ => None,
        }
    }
    async fn call(&self, op: &str, _: Value, _: CancellationToken) -> Result<Value> {
        match op {
            "current" => {
                let session = self.current();
                let mut value = json!({"id":session.id,"root":session.root});
                if let Some(parent) = session.parent {
                    value["parent"] = parent.into();
                }
                Ok(value)
            }
            _ => Err(Error::new(
                "unsupported",
                "Session operation or format is unsupported.",
            )),
        }
    }
}
#[async_trait]
impl SessionsHistory for SessionServices {
    fn current(&self) -> SessionRef {
        self.history.current()
    }
    async fn list(
        &self,
        scope: HistoryScope,
        options: PageOptions,
    ) -> SessionResult<Page<HistoryInfo>> {
        self.history.list(scope, options).await
    }
    async fn history(
        &self,
        id: &str,
        at: Option<&Revision>,
        options: PageOptions,
    ) -> SessionResult<HistoryPage> {
        self.history.history(id, at, options).await
    }
    async fn checkpoint(
        &self,
        id: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Checkpoint> {
        self.history.checkpoint(id, signal).await
    }
}
#[async_trait]
impl SessionsService for SessionServices {
    async fn set_title_if_missing(
        &self,
        title: &str,
        request_id: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<bool> {
        check_signal(signal)?;
        let invalid = || SessionError::new(SessionErrorCode::Invalid, None);
        if title.trim().is_empty()
            || title.len() > 4096
            || request_id.is_empty()
            || request_id.len() > 128
        {
            return Err(invalid());
        }
        let registry = self.registry()?;
        let unavailable = |message| SessionError::new(SessionErrorCode::Unavailable, Some(message));
        let entry = registry
            .entry(&self.current().id)
            .map_err(|e| unavailable(e.message))?;
        let _lane = entry.title_lane.lock().await;
        check_signal(signal)?;
        let kind = "sessions.set-title-outcome";
        let (previous, applied) = entry.engine.read_transcript(|t| {
            (
                t.entries()
                    .find(|e| {
                        e["type"] == "custom"
                            && e["customType"] == kind
                            && e["data"]["requestId"] == request_id
                    })
                    .map(|e| e["data"].clone()),
                t.session_name().is_none_or(|name| name.trim().is_empty()),
            )
        });
        if let Some(old) = previous {
            return if old["title"] == title {
                Ok(old["applied"] == true)
            } else {
                Err(invalid())
            };
        }
        let context = entry.engine.context();
        let access = context.session().map_err(unavailable)?;
        if applied {
            access.set_session_name(title).await.map_err(unavailable)?;
        }
        access
            .append_entry(
                kind,
                Some(json!({"requestId":request_id,"title":title,"applied":applied})),
            )
            .map_err(unavailable)?;
        entry
            .projection
            .with_state(|p, v, s| p.refresh(v, s))
            .map_err(|e| unavailable(e.message))?;
        Ok(applied)
    }
    async fn create(
        &self,
        input: ExecutionInput,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        self.registry()?
            .create_execution(&self.current().id, input, signal)
            .await
    }
    async fn executions(
        &self,
        include_descendants: bool,
        options: PageOptions,
    ) -> SessionResult<Page<Execution>> {
        self.registry()?
            .execution_list(&self.current().id, include_descendants, options)
    }
    async fn execution(
        &self,
        id: &str,
        acknowledge: bool,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<Execution> {
        check_signal(signal)?;
        self.registry()?
            .execution_read(&self.current().id, id, acknowledge)
    }
    async fn steer(
        &self,
        id: &str,
        message: &str,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<()> {
        check_signal(signal)?;
        self.registry()?
            .steer_execution(&self.current().id, id, message)
            .await
    }
    async fn cancel(
        &self,
        id: &str,
        reason: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> SessionResult<()> {
        check_signal(signal)?;
        self.registry()?
            .cancel_execution(&self.current().id, id, reason)
            .await
    }
    fn subscribe(
        &self,
        listener: Arc<dyn Fn(SessionsEvent) + Send + Sync>,
    ) -> Box<dyn Fn() + Send + Sync> {
        let Ok(registry) = self.registry() else {
            return Box::new(|| {});
        };
        let id = self.current().id;
        let Ok(entry) = registry.entry(&id) else {
            return Box::new(|| {});
        };
        let release = registry.subscribe_executions(&id, listener.clone());
        // The original refreshes the projection before registering its history listener.
        if entry
            .projection
            .with_state(|p, v, s| p.refresh(v, s))
            .is_err()
        {
            release();
            return Box::new(|| {});
        }
        if entry.publish_queued().is_err() {
            registry
                .fenced
                .store(true, std::sync::atomic::Ordering::Release);
            release();
            return Box::new(|| {});
        }
        let stop_history = registry.history_listeners.subscribe(id, listener);
        Box::new(move || {
            release();
            stop_history();
        })
    }
}
pub(crate) struct Unavailable;
#[async_trait]
impl ServicePort for Unavailable {
    async fn call(&self, _: &str, _: Value, _: CancellationToken) -> Result<Value> {
        Err(Error::new(
            "unavailable",
            "Operation unavailable or rejected.",
        ))
    }
}
pub(crate) fn ports(
    registry: &Arc<crate::registry::Registry>,
    identity: SessionRef,
    cwd: &std::path::Path,
) -> Result<indexmap::IndexMap<String, Arc<dyn ServicePort>>> {
    let identity_id = identity.id.clone();
    let history = history::backend(registry, identity, cwd)?;
    let mut ports: indexmap::IndexMap<String, Arc<dyn ServicePort>> = [
        (
            "felan.sessions@1".into(),
            Arc::new(SessionServices {
                registry: Arc::downgrade(registry),
                history,
            }) as Arc<dyn ServicePort>,
        ),
        (
            HOST_WORKERS_SERVICE.key().to_string(),
            Arc::new(crate::workers::SessionWorkers::new(registry, identity_id)),
        ),
        (
            "felan.browser.authorization@1".into(),
            Arc::new(Unavailable),
        ),
    ]
    .into();
    if let Some(setup) = registry.host.get().and_then(|host| host.setup.clone()) {
        ports.insert("felan.runtime.dependencies@1".into(), setup);
    }
    if let Some(subscriptions) = registry
        .host
        .get()
        .and_then(|host| host.subscriptions.clone())
    {
        ports.insert("subscriptions".into(), subscriptions);
    }
    Ok(ports)
}

pub(crate) struct OpeningActions {
    pub handle: felan_engine::SessionHandle,
    pub registering: std::sync::atomic::AtomicBool,
}
#[async_trait]
impl felan_extension::HostActions for OpeningActions {
    fn context(&self) -> felan_extension::ExtensionContext {
        self.handle.context()
    }
    fn send_message(
        &self,
        m: felan_extension::hooks::CustomMessage,
        o: felan_extension::MessageOptions,
    ) -> felan_extension::Result<()> {
        self.handle.send_message(m, o)
    }
    fn get_active_tools(&self) -> felan_extension::Result<Vec<String>> {
        self.handle.get_active_tools()
    }
    fn set_active_tools(&self, n: Vec<String>) -> felan_extension::Result<()> {
        self.handle.set_active_tools(n)
    }
    fn refresh_tools(&self) -> felan_extension::Result<()> {
        if self.registering.load(std::sync::atomic::Ordering::Acquire) {
            Ok(())
        } else {
            self.handle.refresh_tools()
        }
    }
    async fn set_model(&self, m: felan_models::Model, u: bool) -> felan_extension::Result<bool> {
        self.handle.set_model(m, u).await
    }
    fn set_thinking_level(&self, v: &str, u: bool) -> felan_extension::Result<()> {
        self.handle.set_thinking_level(v, u)
    }
}
