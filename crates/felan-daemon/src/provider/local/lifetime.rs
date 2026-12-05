use super::*;
use felan_extension::{
    automation::Release,
    services::{RuntimeLifecycle, RuntimeLifetime, SettleMode},
};

#[derive(Default)]
struct State {
    closed: bool,
    next: u64,
    registered: IndexMap<u64, Arc<dyn RuntimeLifecycle>>,
}

#[derive(Default)]
pub(super) struct Lifetimes(Arc<Mutex<State>>);

impl RuntimeLifetime for Lifetimes {
    fn register(&self, lifecycle: Arc<dyn RuntimeLifecycle>) -> felan_extension::Result<Release> {
        let mut state = self.0.lock().unwrap();
        if state.closed {
            return Err("Session operation is unavailable.".into());
        }
        let id = state.next;
        state.next += 1;
        state.registered.insert(id, lifecycle);
        let state = Arc::downgrade(&self.0);
        Ok(Box::new(move || {
            if let Some(state) = state.upgrade() {
                let removed = state.lock().unwrap().registered.shift_remove(&id);
                drop(removed);
            }
        }))
    }
}

impl Lifetimes {
    pub(super) fn busy(&self) -> bool {
        let entries = self
            .0
            .lock()
            .unwrap()
            .registered
            .values()
            .cloned()
            .collect::<Vec<_>>();
        entries.iter().any(|entry| entry.busy())
    }

    pub(super) async fn settle(&self, mode: Mode) -> Result<()> {
        let entries = {
            let mut state = self.0.lock().unwrap();
            state.closed = true;
            state.registered.values().cloned().collect::<Vec<_>>()
        };
        futures::future::join_all(entries.iter().map(|entry| {
            entry.settle(if mode == Mode::Force {
                SettleMode::Force
            } else {
                SettleMode::Drain
            })
        }))
        .await
        .into_iter()
        .collect::<felan_extension::Result<()>>()
        .map_err(fail)
    }

    pub(super) async fn dispose(&self) -> Result<()> {
        let entries = {
            let mut state = self.0.lock().unwrap();
            state.closed = true;
            std::mem::take(&mut state.registered)
        };
        futures::future::join_all(entries.values().map(|entry| entry.dispose()))
            .await
            .into_iter()
            .collect::<felan_extension::Result<()>>()
            .map_err(fail)
    }
}
