use crate::{HookError, Registration, Result, Runner, Subscription};
use indexmap::IndexMap;
use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Listener = dyn Fn(&mut dyn Any) -> Result<()> + Send + Sync;
type Listeners = IndexMap<u64, (String, Arc<Listener>)>;

#[derive(Default)]
pub(crate) struct Channels {
    revoked: bool,
    next: u64,
    channels: HashMap<String, Listeners>,
}

pub(crate) struct EventBus {
    listeners: Mutex<Channels>,
    errors: Arc<dyn Fn(HookError) + Send + Sync>,
}

impl EventBus {
    pub fn new(errors: Arc<dyn Fn(HookError) + Send + Sync>) -> Self {
        Self {
            listeners: Default::default(),
            errors,
        }
    }

    pub(crate) fn remove_package(&self, path: &str) {
        self.listeners.lock().unwrap().channels.retain(|_, slots| {
            slots.retain(|_, (owner, _)| owner != path);
            !slots.is_empty()
        });
    }
    fn emit(&self, channel: &str, data: &mut dyn Any) {
        let snapshot: Vec<_> = self
            .listeners
            .lock()
            .unwrap()
            .channels
            .get(channel)
            .map(|slots| slots.values().cloned().collect())
            .unwrap_or_default();
        for (extension_path, listener) in snapshot {
            if let Err(error) = listener(data) {
                (self.errors)(HookError {
                    extension_path,
                    event: format!("events:{channel}"),
                    error,
                });
            }
        }
    }
}

impl Registration {
    pub fn on_event<T: Any>(
        &self,
        channel: &str,
        handler: impl Fn(&mut T) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Subscription> {
        let group = self.group()?;
        let bus = group
            .bus
            .upgrade()
            .ok_or("Extension event bus is unavailable")?;
        let mut state = bus.listeners.lock().unwrap();
        if state.revoked {
            return Err("Extension event bus is unavailable".into());
        }
        let id = state.next;
        state.next += 1;
        state.channels.entry(channel.into()).or_default().insert(
            id,
            (
                group.path.clone(),
                Arc::new(move |value| match value.downcast_mut::<T>() {
                    Some(data) => handler(data),
                    None => Ok(()),
                }),
            ),
        );
        drop(state);
        let bus = Arc::downgrade(&bus);
        let name = channel.to_owned();
        let sub = Subscription(Arc::new(move || {
            if let Some(bus) = bus.upgrade() {
                let mut state = bus.listeners.lock().unwrap();
                if let Some(slots) = state.channels.get_mut(&name) {
                    slots.shift_remove(&id);
                    if slots.is_empty() {
                        state.channels.remove(&name);
                    }
                }
            }
        }));
        Ok(sub)
    }

    pub fn emit_event<T: Any>(&self, channel: &str, data: &mut T) -> Result<()> {
        self.group()?
            .bus
            .upgrade()
            .ok_or("Extension event bus is unavailable")?
            .emit(channel, data);
        Ok(())
    }
}

#[derive(Default)]
pub struct RunHold {
    reasons: Vec<String>,
}
impl RunHold {
    pub fn refuse(&mut self, reason: impl Into<String>) {
        self.reasons.push(reason.into());
    }
}

pub const RUN_HOLD_EVENT: &str = "felan:run-hold";

impl Runner {
    pub fn emit_event<T: Any>(&self, channel: &str, data: &mut T) {
        self.bus.emit(channel, data)
    }

    pub fn run_hold_refusals(&self) -> Vec<String> {
        let mut hold = RunHold::default();
        self.emit_event(RUN_HOLD_EVENT, &mut hold);
        hold.reasons
    }

    pub fn revoke_event_bus(&self) {
        let mut state = self.bus.listeners.lock().unwrap();
        state.revoked = true;
        state.channels.clear();
    }
}

pub const MARKITDOWN_PDF_EVENT: &str = "felan:markitdown:pdf-convert:v1";
pub struct PdfConversion {
    pub markdown: String,
    pub version: String,
    pub cache_hit: bool,
}
pub struct PdfRequest {
    pub bytes: Arc<[u8]>,
    pub signal: Option<felan_agent::CancellationToken>,
    response: Option<futures::future::BoxFuture<'static, Result<PdfConversion>>>,
    claimed: bool,
}
impl PdfRequest {
    pub fn new(bytes: Arc<[u8]>, signal: Option<felan_agent::CancellationToken>) -> Self {
        Self {
            bytes,
            signal,
            response: None,
            claimed: false,
        }
    }
    pub fn claim(&mut self) -> bool {
        !std::mem::replace(&mut self.claimed, true)
    }
    pub fn respond(
        &mut self,
        response: futures::future::BoxFuture<'static, Result<PdfConversion>>,
    ) {
        if self.claimed && self.response.is_none() {
            self.response = Some(response)
        }
    }
    pub fn into_response(
        self,
    ) -> Option<futures::future::BoxFuture<'static, Result<PdfConversion>>> {
        self.response
    }
}
