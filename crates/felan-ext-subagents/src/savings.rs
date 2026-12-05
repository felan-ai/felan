use felan_extension::{
    ExtensionApi, Result,
    automation::{
        ComparisonKind, Release, SavingsCategory, SavingsMeasurement, SavingsOutcome,
        SavingsReporter, TokenUsage,
    },
    hooks::{SessionShutdown, SessionStart},
    services::{
        Execution, ExecutionState, PageOptions, SessionResult, SessionsEvent, SessionsService,
    },
};
use felan_models::ModelReference;
use felan_runtime::{AgentRuntime, FileReadOptions, StorageScope};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};
use tokio::{runtime::Handle, sync::oneshot};

const DIRECTORY: &str = "savings/explore-routing";
const MAX_BYTES: usize = 4 * 1024;
const USAGE_KEYS: [&str; 6] = [
    "input",
    "output",
    "cacheRead",
    "cacheWrite",
    "cacheWrite1h",
    "cost",
];

type Entry = Map<String, Value>;
type Entries = HashMap<String, Entry>;

pub(crate) struct Savings {
    runtime: Arc<dyn AgentRuntime>,
    sessions: Arc<dyn SessionsService>,
    reporter: Arc<dyn SavingsReporter>,
    schedule: Arc<Mutex<Schedule>>,
    unsubscribe: Mutex<Option<Release>>,
    weak: Weak<Self>,
}

#[derive(Default)]
struct Schedule {
    idle: Option<Entries>,
    waiting: VecDeque<oneshot::Sender<Turn>>,
    started: bool,
    closed: bool,
    scheduled: bool,
}

enum Ticket {
    Ready(Turn),
    Waiting(oneshot::Receiver<Turn>),
}

impl Ticket {
    async fn acquire(self) -> Turn {
        match self {
            Self::Ready(turn) => turn,
            Self::Waiting(waiting) => waiting
                .await
                .expect("queue retains the sender until its turn"),
        }
    }
}

struct Turn {
    schedule: Arc<Mutex<Schedule>>,
    entries: Option<Entries>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        let Some(mut entries) = self.entries.take() else {
            return;
        };
        loop {
            let next = {
                let mut schedule = self.schedule.lock().unwrap();
                let Some(next) = schedule.waiting.pop_front() else {
                    schedule.idle = Some(entries);
                    return;
                };
                next
            };
            // A canceled waiter must pass the entries to the next turn.
            match next.send(Self {
                schedule: self.schedule.clone(),
                entries: Some(entries),
            }) {
                Ok(()) => return,
                Err(mut skipped) => entries = skipped.entries.take().unwrap(),
            }
        }
    }
}

pub(crate) fn register(
    api: &ExtensionApi,
    sessions: Arc<dyn SessionsService>,
) -> Result<Option<Arc<Savings>>> {
    let Some(reporter) = api.automation.savings.clone() else {
        return Ok(None);
    };
    let savings = Arc::new_cyclic(|weak| Savings {
        runtime: api.runtime.clone(),
        sessions,
        reporter,
        schedule: Arc::new(Mutex::new(Schedule {
            idle: Some(Entries::new()),
            ..Schedule::default()
        })),
        unsubscribe: Mutex::default(),
        weak: weak.clone(),
    });
    let tracker = savings.clone();
    api.registration.on::<SessionStart>(move |_, _| {
        let tracker = tracker.clone();
        Box::pin(async move {
            tracker.start().await;
            Ok(None)
        })
    })?;
    let tracker = savings.clone();
    api.registration.on::<SessionShutdown>(move |_, _| {
        let tracker = tracker.clone();
        Box::pin(async move {
            tracker.shutdown().await;
            Ok(None)
        })
    })?;
    Ok(Some(savings))
}

impl Savings {
    fn reserve(&self, schedule: &mut Schedule) -> Ticket {
        if let Some(entries) = schedule.idle.take() {
            Ticket::Ready(Turn {
                schedule: self.schedule.clone(),
                entries: Some(entries),
            })
        } else {
            let (send, receive) = oneshot::channel();
            schedule.waiting.push_back(send);
            Ticket::Waiting(receive)
        }
    }

    fn subscribe(&self) {
        let mut unsubscribe = self.unsubscribe.lock().unwrap();
        if unsubscribe.is_some() || self.schedule.lock().unwrap().closed {
            return;
        }
        let weak = self.weak.clone();
        let handle = Handle::current();
        *unsubscribe = Some(self.sessions.subscribe(Arc::new(move |event| {
            if matches!(event, SessionsEvent::Execution(_))
                && let Some(savings) = weak.upgrade()
            {
                savings.schedule_reconcile(&handle);
            }
        })));
    }

    fn schedule_reconcile(self: Arc<Self>, handle: &Handle) {
        let ticket = {
            let mut schedule = self.schedule.lock().unwrap();
            if schedule.closed || schedule.scheduled {
                return;
            }
            schedule.scheduled = true;
            self.reserve(&mut schedule)
        };
        handle.spawn(async move {
            let mut turn = ticket.acquire().await;
            self.schedule.lock().unwrap().scheduled = false;
            let _ = self.reconcile(turn.entries.as_mut().unwrap()).await;
        });
    }

    async fn start(&self) {
        let ticket = {
            let mut schedule = self.schedule.lock().unwrap();
            if schedule.started || schedule.closed {
                return;
            }
            schedule.started = true;
            self.reserve(&mut schedule)
        };
        let mut turn = ticket.acquire().await;
        let _ = self.reconcile(turn.entries.as_mut().unwrap()).await;
    }

    async fn shutdown(&self) {
        let ticket = {
            let mut schedule = self.schedule.lock().unwrap();
            schedule.closed = true;
            self.reserve(&mut schedule)
        };
        let unsubscribe = self.unsubscribe.lock().unwrap().take();
        if let Some(unsubscribe) = unsubscribe {
            unsubscribe();
        }
        ticket.acquire().await;
    }

    pub(crate) async fn track_spawn(
        &self,
        parent: ModelReference,
        create: impl Future<Output = SessionResult<Execution>>,
    ) -> SessionResult<Execution> {
        if !valid_model(&parent) {
            return create.await;
        }
        self.subscribe();
        let ticket = {
            let mut schedule = self.schedule.lock().unwrap();
            (!schedule.closed).then(|| self.reserve(&mut schedule))
        };
        let Some(ticket) = ticket else {
            return create.await;
        };
        let mut turn = ticket.acquire().await;
        let execution = create.await?;
        if valid_id(&execution.id) {
            let entry = self
                .entry_for(turn.entries.as_mut().unwrap(), &execution.id)
                .await;
            if !entry.contains_key("parentModel") {
                entry.insert("parentModel".into(), json!(parent));
                self.persist(&execution.id, entry).await;
            }
        }
        Ok(execution)
    }

    async fn entry_for<'a>(&self, entries: &'a mut Entries, id: &str) -> &'a mut Entry {
        match entries.entry(id.into()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let stored = self
                    .runtime
                    .storage(StorageScope::Session)
                    .read_file(
                        &entry_path(id),
                        &FileReadOptions {
                            max_bytes: Some(MAX_BYTES),
                        },
                    )
                    .await
                    .ok()
                    .and_then(|bytes| decode_entry(&bytes, id));
                slot.insert(
                    stored.unwrap_or_else(|| Entry::from_iter([("executionId".into(), json!(id))])),
                )
            }
        }
    }

    async fn persist(&self, id: &str, entry: &Entry) {
        let text = felan_json::to_string(&json!({"version": 1, "entry": entry}));
        if text.len() <= MAX_BYTES {
            let storage = self.runtime.storage(StorageScope::Session);
            if storage.mkdir(Path::new(DIRECTORY), true).await.is_ok() {
                let _ = storage.write_file(&entry_path(id), text.as_bytes()).await;
            }
        }
    }

    async fn reconcile(&self, entries: &mut Entries) -> SessionResult<()> {
        let mut cursor = None;
        loop {
            let page = self
                .sessions
                .executions(
                    false,
                    PageOptions {
                        cursor,
                        ..PageOptions::default()
                    },
                )
                .await?;
            for record in page.items {
                self.observe(entries, record).await;
            }
            cursor = page.next_cursor.filter(|cursor| !cursor.is_empty());
            if cursor.is_none() {
                return Ok(());
            }
        }
    }

    async fn observe(&self, entries: &mut Entries, record: Execution) {
        if record.label.as_deref() != Some("explore") || !valid_id(&record.id) {
            return;
        }
        self.subscribe();
        if matches!(
            record.state,
            ExecutionState::Queued | ExecutionState::Running
        ) {
            return;
        }
        let Some(usage) = record.usage else { return };
        let current = [
            usage.input,
            usage.output,
            usage.cache_read,
            usage.cache_write,
            usage.cache_write_1h,
            usage.cost,
        ];
        if !current.iter().all(|n| n.is_finite() && *n >= 0.0) {
            return;
        }
        let entry = self.entry_for(entries, &record.id).await;
        let previous = entry.get("usage").and_then(read_usage);
        if previous == Some(current) {
            return;
        }
        let usage = USAGE_KEYS
            .into_iter()
            .zip(current)
            .map(|(key, n)| (key.into(), json!(n)))
            .collect::<Entry>();
        entry.insert("usage".into(), Value::Object(usage));
        self.persist(&record.id, entry).await;
        if !matches!(record.state, ExecutionState::Completed)
            || record
                .result
                .is_none_or(|result| trim(&result.text).is_empty())
        {
            return;
        }
        let Some(parent) = entry.get("parentModel").and_then(read_model) else {
            return;
        };
        let Some(child) = record.model.filter(valid_model) else {
            return;
        };
        if parent.provider.to_lowercase() == child.provider.to_lowercase()
            && parent.id.to_lowercase() == child.id.to_lowercase()
        {
            return;
        }
        let previous = previous.unwrap_or_default();
        let delta: [f64; 6] = std::array::from_fn(|i| current[i] - previous[i]);
        let [input, output, cache_read, cache_write, cache_write_1h, cost] = delta;
        if delta.iter().any(|count| *count < 0.0) || delta[..5].iter().sum::<f64>() <= 0.0 {
            return;
        }
        let outcome = |model, cost_usd| SavingsOutcome {
            model: Some(model),
            cost_usd,
            tokens: Some(TokenUsage {
                input,
                output,
                cache_read: Some(cache_read),
                cache_write: Some(cache_write),
                cache_write_1h: Some(cache_write_1h),
            }),
        };
        let _ = self
            .reporter
            .report(SavingsMeasurement {
                category: SavingsCategory::ModelRouting,
                operation: Some("explore-child".into()),
                baseline: outcome(parent, None),
                actual: outcome(child, (cost > 0.0).then_some(cost)),
                kind: ComparisonKind::EstimatedBaseline,
                method: "parent-model-reprice-observed-child-usage-v1".into(),
                calls: None,
                tool: None,
                techniques: Some(vec!["explore".into(), "same-usage-reprice".into()]),
            })
            .await;
    }
}

fn decode_entry(bytes: &[u8], id: &str) -> Option<Entry> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Value::Object(mut wrapper) = felan_json::parse(text).ok()? else {
        return None;
    };
    if wrapper.get("version")?.as_f64()? != 1.0 {
        return None;
    }
    let Value::Object(entry) = wrapper.remove("entry")? else {
        return None;
    };
    if entry.get("executionId")?.as_str()? != id {
        return None;
    }
    if let Some(parent) = entry.get("parentModel") {
        read_model(parent)?;
    }
    if let Some(usage) = entry.get("usage") {
        read_usage(usage)?;
    }
    Some(entry)
}

fn read_model(value: &Value) -> Option<ModelReference> {
    let model = ModelReference {
        provider: value.get("provider")?.as_str()?.into(),
        id: value.get("id")?.as_str()?.into(),
    };
    valid_model(&model).then_some(model)
}

fn read_usage(value: &Value) -> Option<[f64; 6]> {
    let mut usage = [0.0; 6];
    for (key, slot) in USAGE_KEYS.into_iter().zip(&mut usage) {
        let n = value.get(key)?.as_f64()?;
        if !n.is_finite() || n < 0.0 {
            return None;
        }
        *slot = n;
    }
    Some(usage)
}

fn valid_id(id: &str) -> bool {
    valid_part(id, 128)
}

fn valid_model(model: &ModelReference) -> bool {
    valid_part(&model.provider, 256) && valid_part(&model.id, 256)
}

fn valid_part(part: &str, limit: usize) -> bool {
    !part.is_empty() && (part.len() <= limit || part.encode_utf16().nth(limit).is_none())
}

fn entry_path(id: &str) -> PathBuf {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut name = String::new();
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            name.push(char::from(byte));
        } else {
            name.push('%');
            name.push(char::from(HEX[usize::from(byte >> 4)]));
            name.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    Path::new(DIRECTORY).join(format!("{name}.json"))
}

fn trim(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'))
}

#[cfg(test)]
mod tests;
