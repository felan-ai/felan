use crate::{Result, ToolNamespace};
use indexmap::IndexMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::watch;

type Entries = Mutex<IndexMap<String, PendingNamespace>>;
pub(crate) type PendingNamespaces = Arc<Entries>;

#[derive(Clone)]
pub struct PendingNamespace {
    pub namespace: ToolNamespace,
    ready: watch::Receiver<Option<Result<()>>>,
}

impl PendingNamespace {
    pub async fn ready(&self) -> Result<()> {
        let mut ready = self.ready.clone();
        loop {
            if let Some(result) = ready.borrow_and_update().clone() {
                return result;
            }
            ready.changed().await.map_err(|_| {
                format!(
                    "Pending namespace '{}' was dropped before it settled",
                    self.namespace.name
                )
            })?;
        }
    }
}

#[must_use = "keep the completion handle until the namespace's tools are ready or have failed"]
pub struct PendingNamespaceCompletion {
    entries: Weak<Entries>,
    name: String,
    ready: watch::Sender<Option<Result<()>>>,
}

impl PendingNamespaceCompletion {
    pub(crate) fn register(entries: &PendingNamespaces, namespace: ToolNamespace) -> Self {
        let name = namespace.name.clone();
        let (ready, receiver) = watch::channel(None);
        entries.lock().unwrap().insert(
            name.clone(),
            PendingNamespace {
                namespace,
                ready: receiver,
            },
        );
        Self {
            entries: Arc::downgrade(entries),
            name,
            ready,
        }
    }

    pub fn complete(mut self, result: Result<()>) {
        self.remove();
        self.ready.send_replace(Some(result));
    }

    fn remove(&mut self) {
        if let Some(entries) = std::mem::take(&mut self.entries).upgrade() {
            let mut entries = entries.lock().unwrap();
            if entries
                .get(&self.name)
                .is_some_and(|entry| self.ready.subscribe().same_channel(&entry.ready))
            {
                entries.shift_remove(&self.name);
            }
        }
    }
}

impl Drop for PendingNamespaceCompletion {
    fn drop(&mut self) {
        self.remove();
    }
}
