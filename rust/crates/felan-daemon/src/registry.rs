use crate::{Error, Result, lifecycle::RegistryInputs, projection::LiveProjection};
use felan_engine::AgentSession;
use felan_extension::Extension;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{mpsc, oneshot};

pub type Extensions = Arc<dyn Fn(&str) -> Option<Box<dyn Extension>> + Send + Sync>;
pub(crate) type Sender = Arc<crate::server::output::Output>;

pub(crate) struct Entry {
    pub ui: crate::ui_vocabulary::UiVocabulary,
    pub services: felan_extension::services::Services,
    pub context_ui: Arc<crate::context_ui::DaemonUi>,
    pub engine: Arc<AgentSession>,
    pub projection: LiveProjection,
    pub scope: uuid::Uuid,
    pub run_done: tokio::sync::watch::Sender<bool>,
    pub cancelling: AtomicBool,
    pub busy: Arc<AtomicBool>,
    pub attachments: Mutex<IndexMap<String, (Sender, Option<u64>)>>,
    pub barrier: mpsc::Sender<oneshot::Sender<()>>,
}
impl Entry {
    pub fn publish(&self, frame: Value) {
        self.attachments
            .lock()
            .unwrap()
            .retain(|_, (out, _)| out.send(&frame).is_ok());
    }
    pub async fn flush(&self) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        let err = || Error::new("unavailable", "Session projection stopped.");
        self.barrier.send(tx).await.map_err(|_| err())?;
        rx.await.map_err(|_| err())
    }
}

pub(crate) struct Registry {
    pub broker: crate::broker::Broker,
    pub input: RegistryInputs,
    pub extensions: Extensions,
    pub entries: Mutex<IndexMap<String, Arc<Entry>>>,
    pub opening: tokio::sync::Mutex<()>,
    pub draining: AtomicBool,
    pub fenced: AtomicBool,
}
impl Registry {
    pub fn new(input: RegistryInputs, extensions: Extensions) -> Result<Self> {
        {
            let mut store = input.store.lock().unwrap();
            if store.needs_recovery() {
                let held = store.held_runs()?;
                store.recover(&held)?;
                store.clear_held_runs()?;
            }
            let db = store.database();
            if db.record("settings", "settings")?.is_none() {
                db.transaction(|db|db.put_record("settings","settings",&felan_json::to_string(&json!({"version":1,"settings":{"installId":uuid::Uuid::new_v4().to_string(),"share":"on-request","projects":[]}}))))?;
            }
        }
        Ok(Self {
            opening: Default::default(),
            broker: Default::default(),
            input,
            extensions,
            entries: Default::default(),
            draining: false.into(),
            fenced: false.into(),
        })
    }
    pub fn entry(&self, id: &str) -> Result<Arc<Entry>> {
        self.entries
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| Error::new("not_found", "not_found"))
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
    pub fn residents(&self) -> Vec<(String, Arc<Entry>)> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
    pub async fn close(&self, id: &str, closed: bool) -> Result<()> {
        let e = self.entry(id)?;
        e.context_ui.cancel_dialogs();
        if e.busy.load(Ordering::Acquire) {
            e.engine.abort().await;
        }
        e.engine.wait_for_idle().await;
        e.engine
            .shutdown(felan_extension::hooks::ShutdownReason::Quit, None)
            .await;
        e.services.revoke();
        e.context_ui.dispose();
        e.ui.dispose().await?;
        e.projection.with_state(|p, v, s| {
            p.refresh(v, s)?;
            p.transition_for_safety(s, if closed { "closed" } else { "evicted" }, None)
        })?;
        e.flush().await?;
        self.input.providers.close_session(e.scope).await?;
        self.entries.lock().unwrap().shift_remove(id);
        Ok(())
    }
}
