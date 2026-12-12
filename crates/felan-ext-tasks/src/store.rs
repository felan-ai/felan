use crate::graph::*;
use felan_runtime::{AgentRuntime, AgentRuntimeTask, StorageScope};
use serde_json::{Value, json};
use std::ops::Bound::{Excluded, Unbounded};
use std::{
    collections::{BTreeMap, HashMap},
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::{
    runtime::{Handle, Id},
    sync::{Mutex as Queue, mpsc},
};
pub type Listener = Arc<dyn Fn(&TaskState) + Send + Sync>;
type Key = (String, PathBuf);
#[derive(Default)]
struct Cache {
    state: Option<Arc<TaskState>>,
    listeners: BTreeMap<u64, Arc<RoutedListener>>,
}
#[derive(Default)]
struct Shared {
    queue: Queue<()>,
    cache: Mutex<Cache>,
}
type Stores = HashMap<Key, (usize, Weak<Shared>)>;
static STORES: LazyLock<Mutex<Stores>> = LazyLock::new(Default::default);
static IDS: AtomicU64 = AtomicU64::new(1);
#[derive(Clone)]
struct ListenerKey {
    callback: Listener,
    owner: Option<Id>,
}

impl ListenerKey {
    fn matches(&self, other: &Self) -> bool {
        self.owner == other.owner && Arc::ptr_eq(&self.callback, &other.callback)
    }
}

struct RoutedListener {
    key: ListenerKey,
    owner: Option<Handle>,
    pending: Mutex<Option<mpsc::UnboundedSender<Arc<TaskState>>>>,
}

impl RoutedListener {
    fn deliver(self: &Arc<Self>, state: &Arc<TaskState>, foreign: Option<&Handle>) {
        let mut pending = self.pending.lock().unwrap();
        if let Some(sender) = pending.as_ref() {
            let _ = sender.send(state.clone());
        } else if let Some(owner) = foreign {
            let (sender, mut receiver) = mpsc::unbounded_channel();
            let _ = sender.send(state.clone());
            *pending = Some(sender);
            drop(pending);
            let listener = Arc::downgrade(self);
            owner.spawn(async move {
                while let Some(listener) = listener.upgrade() {
                    let state = {
                        let mut pending = listener.pending.lock().unwrap();
                        let Ok(state) = receiver.try_recv() else {
                            *pending = None;
                            break;
                        };
                        state
                    };
                    notify(&listener.key.callback, &state);
                }
            });
        } else {
            drop(pending);
            notify(&self.key.callback, state);
        }
    }
}

pub struct TaskStore {
    runtime: Arc<dyn AgentRuntime>,
    shared: Arc<Shared>,
    key: Key,
    listeners: Arc<Mutex<Vec<ListenerKey>>>,
    closed: AtomicBool,
    pub state_path: PathBuf,
}
pub struct Subscription {
    shared: Weak<Shared>,
    local: Weak<Mutex<Vec<ListenerKey>>>,
    key: ListenerKey,
}
impl Subscription {
    pub fn unsubscribe(&self) {
        if let Some(shared) = self.shared.upgrade() {
            let mut cache = shared.cache.lock().unwrap();
            cache
                .listeners
                .retain(|_, entry| !entry.key.matches(&self.key));
            if let Some(local) = self.local.upgrade() {
                local
                    .lock()
                    .unwrap()
                    .retain(|entry| !entry.matches(&self.key));
            }
        }
    }
}
impl TaskStore {
    pub fn new(runtime: Arc<dyn AgentRuntime>) -> Self {
        let root = runtime.storage(StorageScope::Session).root().to_owned();
        let key = (format!("{:?}", runtime.kind()), root.clone());
        let mut stores = STORES.lock().unwrap();
        let (refs, weak) = stores.entry(key.clone()).or_default();
        let shared = weak.upgrade().unwrap_or_default();
        *weak = Arc::downgrade(&shared);
        *refs += 1;
        Self {
            runtime,
            shared,
            key,
            listeners: Default::default(),
            closed: false.into(),
            state_path: root.join("tasks/state.json"),
        }
    }
    fn open(&self) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            Err("Task store is closed".into())
        } else {
            Ok(())
        }
    }
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            {
                let mut cache = self.shared.cache.lock().unwrap();
                let mut local = self.listeners.lock().unwrap();
                cache
                    .listeners
                    .retain(|_, entry| !local.iter().any(|key| entry.key.matches(key)));
                local.clear();
            }
            let mut stores = STORES.lock().unwrap();
            if let Some((refs, _)) = stores.get_mut(&self.key) {
                *refs -= 1;
                if *refs == 0 {
                    stores.remove(&self.key);
                }
            }
        }
    }
    pub fn subscribe(&self, listener: Listener) -> Result<Subscription> {
        let mut cache = self.shared.cache.lock().unwrap();
        self.open()?;
        let owner = Handle::try_current().ok();
        let key = ListenerKey {
            callback: listener,
            owner: owner.as_ref().map(Handle::id),
        };
        {
            let mut local = self.listeners.lock().unwrap();
            if !local.iter().any(|entry| entry.matches(&key)) {
                local.push(key.clone());
            }
        }
        if !cache
            .listeners
            .values()
            .any(|entry| entry.key.matches(&key))
        {
            cache.listeners.insert(
                IDS.fetch_add(1, Ordering::Relaxed),
                Arc::new(RoutedListener {
                    key: key.clone(),
                    owner,
                    pending: Mutex::new(None),
                }),
            );
        }
        let state = cache.state.clone();
        drop(cache);
        if let Some(state) = state {
            notify(&key.callback, &state)
        }
        Ok(Subscription {
            shared: Arc::downgrade(&self.shared),
            local: Arc::downgrade(&self.listeners),
            key,
        })
    }
    async fn read(&self) -> Result<TaskState> {
        let storage = self.runtime.storage(StorageScope::Session);
        let bytes = match storage
            .read_file(&self.state_path, &Default::default())
            .await
        {
            Ok(bytes) => bytes,
            Err(e) => {
                let msg = e.to_string().to_lowercase();
                if e.code().as_deref() == Some("ENOENT")
                    || ["not found", "does not exist", "no such file"]
                        .iter()
                        .any(|k| msg.contains(k))
                {
                    return Ok(TaskState::default());
                }
                return Err(e.to_string());
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let value =
            felan_json::parse(text.strip_prefix('\u{feff}').unwrap_or(&text)).map_err(|_| {
                format!(
                    "Task state is not valid JSON: {}",
                    self.state_path.display()
                )
            })?;
        parse_task_state(&value)
    }
    fn replace(&self, state: &TaskState, always: bool) {
        let mut cache = self.shared.cache.lock().unwrap();
        let changed = cache
            .state
            .as_ref()
            .is_none_or(|s| s.revision != state.revision);
        let state = Arc::new(state.clone());
        cache.state = Some(state.clone());
        if !changed && !always {
            return;
        }
        let cutoff = cache.listeners.last_key_value().map_or(0, |(&id, _)| id);
        drop(cache);
        let caller = Handle::try_current().ok().as_ref().map(Handle::id);
        let mut last = 0;
        loop {
            let next = self
                .shared
                .cache
                .lock()
                .unwrap()
                .listeners
                .range((Excluded(last), Unbounded))
                .next()
                .map(|(&id, l)| (id, l.clone()));
            let Some((id, listener)) = next else { break };
            last = id;
            let foreign = listener
                .owner
                .as_ref()
                .filter(|_| listener.key.owner != caller);
            // A foreign listener added during publication already saw this state on subscribe.
            if foreign.is_none() || id <= cutoff {
                listener.deliver(&state, foreign);
            }
        }
        let _ = catch_unwind(AssertUnwindSafe(|| self.publish(&state, false)));
    }
    pub(crate) fn publish(&self, state: &TaskState, compact: bool) {
        if let Some(sink) = self.runtime.tasks() {
            let mut tasks = Vec::with_capacity(state.tasks.len());
            for task in &state.tasks {
                let mut value = if compact {
                    json!({
                        "id":task["id"],"title":task["title"],"status":task["status"],"blockedBy":task["blockedBy"],
                    })
                } else {
                    task.clone()
                };
                value["status"] = json!(displayed_status(task));
                let record: AgentRuntimeTask = serde_json::from_value(value)
                    .expect("validated task fields match the runtime contract");
                tasks.push(record);
            }
            sink.changed(&tasks)
        }
    }
    pub async fn snapshot(&self) -> Result<TaskState> {
        let _guard = self.shared.queue.lock().await;
        self.open()?;
        let state = self.read().await?;
        self.replace(&state, false);
        Ok(state)
    }
    pub async fn create(&self, input: &Value) -> Result<(TaskState, Value)> {
        self.mutate(|state| {
            let mut id;
            loop {
                let [a, b, c] = rand::random::<[u8; 3]>();
                id = format!("T-{a:02X}{b:02X}{c:02X}");
                if state.get(&id).is_err() {
                    break;
                }
            }
            create_task(state, input, &id, &now())
        })
        .await
    }
    pub async fn update(&self, input: &Value, actor: &str) -> Result<(TaskState, Value)> {
        self.mutate(|state| update_task(state, input, actor, &now()))
            .await
    }
    pub async fn get(&self, id: &str) -> Result<(TaskState, Value)> {
        let state = self.snapshot().await?;
        let task = state.get(id)?.clone();
        Ok((state, task))
    }
    pub async fn list(&self, view: &str) -> Result<(TaskState, Vec<Value>)> {
        let state = self.snapshot().await?;
        let tasks = state.list(view).into_iter().cloned().collect();
        Ok((state, tasks))
    }
    async fn mutate(
        &self,
        op: impl FnOnce(&TaskState) -> Result<(TaskState, Value)>,
    ) -> Result<(TaskState, Value)> {
        let _guard = self.shared.queue.lock().await;
        self.open()?;
        let current = self.read().await?;
        let (state, t) = op(&current)?;
        let storage = self.runtime.storage(StorageScope::Session);
        storage
            .mkdir(&self.key.1.join("tasks"), true)
            .await
            .map_err(|e| e.to_string())?;
        let text = felan_json::to_string_pretty(&state.json()) + "\n";
        storage
            .write_file(&self.state_path, text.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        self.replace(&state, true);
        Ok((state, t))
    }
}
impl Drop for TaskStore {
    fn drop(&mut self) {
        self.close()
    }
}
fn now() -> String {
    let t = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    )
}
fn notify(l: &Listener, state: &TaskState) {
    let _ = catch_unwind(AssertUnwindSafe(|| l(state)));
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
    #[tokio::test]
    async fn stored_file_bytes() {
        let temp = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let rt = Arc::new(
            HostAgentRuntime::new(
                temp.path(),
                HostAgentRuntimeOptions::new(temp.path(), temp.path()),
            )
            .unwrap(),
        );
        let store = TaskStore::new(rt);
        for row in felan_json::parse(include_str!("../tests/storage.json"))
            .unwrap()
            .as_array()
            .unwrap()
        {
            let now = row["now"].as_str().unwrap();
            let id = row["task"]["id"].as_str().unwrap();
            let (_, t) = store
                .mutate(|state| {
                    if row["op"] == "create" {
                        create_task(state, &row["input"], id, now)
                    } else {
                        update_task(state, &row["input"], "actor", now)
                    }
                })
                .await
                .unwrap();
            assert_eq!(
                felan_json::to_string(&t),
                felan_json::to_string(&row["task"])
            );
            assert_eq!(
                std::fs::read(&store.state_path).unwrap(),
                row["file"].as_str().unwrap().as_bytes()
            );
        }
    }
}
