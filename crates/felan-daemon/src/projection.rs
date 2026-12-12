mod catalog;
mod live;
mod message;
pub use catalog::{CatalogInputs, profile_policy};
pub use live::{LiveProjection, ViewReader};
#[cfg(all(test, unix))]
mod history_cache_tests;
#[cfg(all(test, unix))]
mod live_tests;
mod queue;
mod snapshot;
pub(crate) use message::timestamp;

use crate::{Error, Result};
use felan_json::to_string;
use felan_protocol::{MESSAGE_DISPLAY_ID, limits, wire};
use felan_store::ControlStore;
use indexmap::{IndexMap, IndexSet};
pub use message::{
    bounded_text, project_pi_message, sanitize_message, tool_id, tool_name, visible,
};
use message::{display, result_text};
pub use queue::prompt_input;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub use snapshot::{bound_snapshot, encode_history_cursor};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn size(v: &Value) -> usize {
    felan_json::encoded_len(v)
}
fn digest(v: &Value) -> String {
    hex::encode(Sha256::digest(to_string(v)))
}
fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn invalid(m: &str) -> Error {
    Error::new("invalid_request", m)
}

#[derive(Clone)]
pub struct SessionView {
    pub entries: Arc<Vec<Arc<Value>>>,
    pub leaf: Option<String>,
    pub transcript_id: Option<String>,
    pub title: String,
    pub model: Value,
    pub thinking: Value,
    pub catalog: Arc<Value>,
    pub idle: bool,
    pub can_settle: bool,
    pub pending_count: usize,
    pub queue_observable: bool,
}
impl Default for SessionView {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            leaf: None,
            transcript_id: None,
            title: String::new(),
            model: Value::Null,
            thinking: Value::Null,
            catalog: Arc::new(json!({"tools":[],"commands":[],"models":[]})),
            idle: true,
            can_settle: true,
            pending_count: 0,
            queue_observable: true,
        }
    }
}
impl SessionView {
    pub fn read_transcript(&mut self, t: &felan_session::Transcript) {
        self.transcript_id = Some(t.session_id().into());
        self.entries = t.shared_entries();
        self.leaf = t.leaf_id().map(String::from);
        self.title = t.session_name().unwrap_or_default().into()
    }
    fn branch<'a>(&'a self, session: &'a str) -> &'a str {
        self.leaf.as_deref().unwrap_or(session)
    }
    fn branch_entries(&self) -> Vec<&Arc<Value>> {
        let by_id: HashMap<_, _> = self.entries.iter().map(|e| (s(&e["id"]), e)).collect();
        let mut branch = vec![];
        let mut leaf = self.leaf.as_deref();
        let mut seen = HashSet::new();
        while let Some(e) = leaf.and_then(|id| by_id.get(id).copied()) {
            if !seen.insert(s(&e["id"])) {
                break;
            }
            if visible(e) {
                branch.push(e)
            }
            leaf = e["parentId"].as_str()
        }
        branch.reverse();
        branch
    }
}
pub type RefreshHook =
    dyn Fn(&mut SessionProjection, &SessionView, &mut ControlStore) -> Result<()> + Send + Sync;
pub type Projector = dyn Fn(&Value, &Value) -> Result<Option<Value>> + Send + Sync;
pub struct SessionProjection {
    id: String,
    seen: HashSet<String>,
    scanned: usize,
    last_scanned: Option<String>,
    ids: IndexMap<String, String>,
    origins: HashMap<String, Value>,
    project: Option<Arc<Projector>>,
    pub on_refresh: Option<Arc<RefreshHook>>,
    cache: IndexMap<String, Cached>,
    cache_bytes: usize,
    tools: IndexMap<String, Value>,
    dirty_tools: IndexSet<String>,
    streams: IndexMap<String, Stream>,
    stream_bytes: usize,
    completion: IndexMap<String, Value>,
    dirty_completion: IndexSet<String>,
    omitted: HashMap<String, String>,
    presentation: IndexMap<String, Value>,
    assistant: Option<String>,
    live_source: Option<Value>,
    completed: VecDeque<(String, String)>,
    active_display: Option<Value>,
    display_dirty: bool,
    origin: Option<Value>,
    runtime_run: Option<String>,
    command: Option<(String, IndexSet<String>)>,
    generation: Option<String>,
    compacting: bool,
    compaction_dirty: bool,
    queue: queue::Queue,
    catalog: String,
    frames: Vec<Value>,
    pub coalesce: Duration,
    deadline: Option<Instant>,
    disposed: bool,
}
struct Stream {
    message: String,
    kind: String,
    text: String,
    offset: usize,
    high: Option<u16>,
}
struct Cached {
    source: Weak<Value>,
    origin: Option<Value>,
    id: String,
    message: Value,
    bytes: usize,
}
struct PreparedCatalog {
    value: Value,
    key: String,
}
impl SessionProjection {
    pub fn new(id: &str, view: &SessionView, store: &mut ControlStore) -> Result<Self> {
        let saved = store.session(id)?;
        let mut ids: IndexMap<String, String> = IndexMap::new();
        let mut presentation = IndexMap::new();
        for row in arr(&saved["projections"]) {
            let v = &row["value"];
            match s(&v["type"]) {
                "message" => {
                    ids.insert(s(&v["entryId"]).into(), s(&v["id"]).into());
                }
                "queue" if !arr(&v["ids"]).is_empty() && view.pending_count == 0 => {
                    presentation.insert("interrupted-queue".into(),json!({"id":"interrupted-queue","kind":"notification","level":"warning","text":"Pending queued turns were interrupted. Submit them again explicitly; no queued command was replayed."}));
                }
                _ => {}
            }
        }
        let seen: HashSet<String> = view.entries.iter().map(|e| s(&e["id"]).into()).collect();
        let absent: Vec<String> = ids.keys().filter(|k| !seen.contains(*k)).cloned().collect();
        if !absent.is_empty() {
            store.reconcile_pi(id, &[], &absent)?;
        }
        let mut present: Vec<_> = view
            .entries
            .iter()
            .rev()
            .filter(|e| visible(e))
            .take(256)
            .map(|e| {
                let eid = s(&e["id"]);
                (
                    ids.entry(eid.into()).or_insert_with(|| eid.into()).clone(),
                    eid.to_owned(),
                )
            })
            .collect();
        present.reverse();
        if !present.is_empty() {
            store.reconcile_pi(id, &present, &[])?;
        }
        Ok(Self {
            id: id.into(),
            seen,
            scanned: view.entries.len(),
            last_scanned: view.entries.last().map(|e| s(&e["id"]).into()),
            ids,
            origins: HashMap::new(),
            project: None,
            on_refresh: None,
            cache: IndexMap::new(),
            cache_bytes: 0,
            tools: IndexMap::new(),
            dirty_tools: IndexSet::new(),
            streams: IndexMap::new(),
            stream_bytes: 0,
            completion: IndexMap::new(),
            dirty_completion: IndexSet::new(),
            omitted: HashMap::new(),
            presentation,
            assistant: None,
            live_source: None,
            completed: VecDeque::new(),
            active_display: None,
            display_dirty: false,
            origin: None,
            runtime_run: None,
            command: None,
            generation: None,
            compacting: false,
            compaction_dirty: false,
            queue: queue::Queue::new(view),
            catalog: digest(&wire::parse_named("CatalogSchema", &view.catalog)?),
            frames: vec![],
            coalesce: Duration::from_millis(25),
            deadline: if view.pending_count > 0 && view.queue_observable {
                Some(Instant::now() + Duration::from_millis(25))
            } else {
                None
            },
            disposed: false,
        })
    }
    pub fn set_projector(&mut self, project: Option<Arc<Projector>>) {
        self.project = project;
        self.clear_history_cache();
    }
    fn clear_history_cache(&mut self) {
        self.cache = IndexMap::new();
        self.cache_bytes = 0;
    }
    pub fn set_origin(&mut self, origin: Value) {
        self.origin = Some(origin)
    }
    pub fn take_frames(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.frames)
    }
    pub fn refresh_deadline(&self) -> Option<Instant> {
        self.deadline
    }
    pub(crate) fn schedule(&mut self) {
        self.deadline
            .get_or_insert_with(|| Instant::now() + self.coalesce);
    }
    pub fn dispose(&mut self) {
        self.disposed = true;
        self.deadline = None;
        self.queue = queue::Queue::new(&SessionView::default());
        self.streams.clear();
        self.stream_bytes = 0;
        self.completion.clear();
        self.omitted.clear();
        self.dirty_completion.clear();
    }
    fn emit(&mut self, rev: &Value, change: Value) {
        self.frames
            .push(json!({"v":1,"session":self.id,"rev":rev,"change":change}));
    }
    pub fn publish(
        &mut self,
        store: &mut ControlStore,
        change: Value,
        patch: Option<Value>,
    ) -> Result<()> {
        let rev = if let Some(patch) = patch {
            store.update_session(&self.id, patch)?.value["revision"].clone()
        } else {
            json!(store.advance_transient_revision(&self.id)?)
        };
        self.emit(&rev, change);
        Ok(())
    }
    pub fn materialize(&mut self, store: &mut ControlStore) -> Result<()> {
        let m = store.session_metadata(&self.id)?;
        self.publish(store,json!({"type":"metadata.updated","title":m["title"],"state":m["state"],"residency":m["residency"]}),Some(json!({"draft":false})))
    }
    pub fn transition_for_safety(
        &mut self,
        store: &mut ControlStore,
        transition: &str,
        expected: Option<&str>,
    ) -> Result<()> {
        let prev = store.session_metadata(&self.id)?;
        if expected.is_some_and(|id| prev["run"]["id"] != id) {
            return Ok(());
        }
        let c = store.transition_session_for_safety(&self.id, transition)?;
        if c.revisions.contains_key(&self.id) {
            let m = c.value;
            self.emit(&m["revision"],if matches!(transition,"idle"|"cancelling"){json!({"type":"run.updated","run":m["run"]})}else{json!({"type":"metadata.updated","title":m["title"],"state":m["state"],"residency":m["residency"]})});
        }
        Ok(())
    }
    pub fn settle_run(
        &mut self,
        store: &mut ControlStore,
        view: &SessionView,
        expected: Option<&str>,
    ) -> Result<()> {
        if let Some(id) = expected.filter(|_| view.idle && view.can_settle) {
            self.transition_for_safety(store, "idle", Some(id))?;
            let m = store.session_metadata(&self.id)?;
            if m["run"]["id"] != id || m["run"]["state"] == "idle" {
                self.runtime_run = None
            }
        }
        Ok(())
    }
    pub fn set_executions_generation(
        &mut self,
        store: &mut ControlStore,
        generation: &str,
    ) -> Result<()> {
        if self.generation.as_deref() != Some(generation) {
            self.publish(
                store,
                json!({"type":"executions.changed","generation":generation}),
                None,
            )?;
            self.generation = Some(generation.into())
        }
        Ok(())
    }
    pub(crate) fn has_command_run(&self) -> bool {
        self.command.is_some()
    }
    pub fn set_presentation(&mut self, store: &mut ControlStore, v: &Value) -> Result<()> {
        let id = s(&v["id"]);
        if v.get("remove").is_some() {
            self.presentation.shift_remove(id);
            if self.compaction_dirty || self.display_dirty {
                self.schedule();
            }
            self.publish(store, json!({"type":"presentation.removed","id":id}), None)
        } else {
            let p = wire::parse_named("PresentationSchema", v)?;
            self.publish(
                store,
                json!({"type":"presentation.updated","presentation":p}),
                None,
            )?;
            self.presentation.insert(id.into(), p);
            Ok(())
        }
    }
    pub(crate) fn set_command_run(&mut self, run: Option<&str>) {
        self.command = run.map(|id| (id.to_owned(), IndexSet::new()));
    }
    fn sync_command_state(&mut self, idle: bool, store: &mut ControlStore) -> Result<()> {
        let Some((id, views)) = &self.command else {
            return Ok(());
        };
        let meta = store.session_metadata(&self.id)?;
        let mut run = meta["run"].clone();
        let state = if idle && !views.is_empty() {
            "waiting"
        } else {
            "running"
        };
        if run["id"] == *id
            && run["state"] != state
            && matches!(run["state"].as_str(), Some("running" | "waiting"))
        {
            run["state"] = state.into();
            self.publish(
                store,
                json!({"type":"run.updated","run":run}),
                Some(json!({"run":run})),
            )?;
        }
        Ok(())
    }
    pub(crate) fn set_ui_element(
        &mut self,
        store: &mut ControlStore,
        element: &Value,
        idle: bool,
    ) -> Result<()> {
        self.set_presentation(store, element)?;
        if let Some((_, views)) = &mut self.command {
            let id = s(&element["id"]);
            if matches!(element["kind"].as_str(), Some("view" | "document"))
                && element["actions"].as_array().is_some_and(|actions| {
                    actions
                        .iter()
                        .any(|a| a["target"] == "element" && a["outcome"] == "cancel")
                })
            {
                views.insert(id.into());
            } else {
                views.shift_remove(id);
            }
            self.sync_command_state(idle, store)?;
        }
        Ok(())
    }
    pub fn presentations(&self) -> Vec<&Value> {
        self.presentation.values().collect()
    }
    fn flush_display(&mut self, store: &mut ControlStore) -> Result<()> {
        if !self.display_dirty {
            return Ok(());
        }
        let id = MESSAGE_DISPLAY_ID;
        if let Some(d) = &self.active_display {
            if !self.presentation.contains_key(id)
                && self.presentation.len() >= limits::PAGE_ENTRIES
            {
                return Ok(());
            }
            self.set_presentation(store, &json!({"id":id,"kind":"message_display","data":d}))?;
        } else if self.presentation.contains_key(id) {
            self.display_dirty = false;
            self.set_presentation(store, &json!({"id":id,"remove":true}))?;
        }
        self.display_dirty = false;
        Ok(())
    }
    fn message_id(&mut self, e: &Value) -> String {
        let eid = s(&e["id"]);
        if let Some(id) = self.ids.get(eid) {
            return id.clone();
        }
        let id = if e["type"] == "message" && e["message"]["role"] == "assistant" {
            let index = if self.completed.is_empty() {
                None
            } else {
                let key = digest(&e["message"]);
                self.completed.iter().position(|(m, _)| m == &key)
            };
            index
                .and_then(|i| self.completed.remove(i))
                .map(|(_, id)| id)
                .or_else(|| {
                    self.assistant
                        .clone()
                        .filter(|_| self.live_source.as_ref() == Some(&e["message"]))
                })
        } else {
            None
        }
        .unwrap_or_else(|| eid.into());
        self.ids.insert(eid.into(), id.clone());
        id
    }
    fn message(&mut self, e: &Arc<Value>) -> (Value, usize) {
        let eid = s(&e["id"]);
        let id = self.message_id(e);
        let origin = self.origins.get(eid);
        let cacheable = self.assistant.as_ref() != Some(&id);
        let source = cacheable.then(|| Arc::downgrade(e));
        if let Some(c) = self.cache.shift_remove(eid) {
            if source.as_ref().is_some_and(|s| s.ptr_eq(&c.source))
                && c.origin.as_ref() == origin
                && c.id == id
            {
                let pair = (c.message.clone(), c.bytes);
                self.cache.insert(eid.into(), c);
                return pair;
            }
            self.cache_bytes -= c.bytes;
        }
        let m = project_pi_message(e, &id, origin);
        let m = if let Some(f) = &self.project {
            match f(e, &m) {
                Ok(None) => m,
                Ok(Some(message)) => sanitize_message(message, &m, None),
                Err(_) => sanitize_message(Value::Null, &m, None),
            }
        } else {
            m
        };
        let bytes = size(&m);
        if let Some(source) = source {
            self.cache.insert(
                eid.into(),
                Cached {
                    source,
                    origin: origin.cloned(),
                    id,
                    message: m.clone(),
                    bytes,
                },
            );
            self.cache_bytes += bytes;
            while self.cache.len() > 2 * limits::PAGE_ENTRIES
                || self.cache_bytes > limits::PAGE_BYTES
            {
                if let Some((_, c)) = self.cache.shift_remove_index(0) {
                    self.cache_bytes -= c.bytes
                }
            }
        }
        (m, bytes)
    }
    pub fn sync_cursor(&mut self, view: &SessionView, store: &mut ControlStore) -> Result<()> {
        let stored = store.session_metadata(&self.id)?;
        let branch = view.branch(&self.id).to_owned();
        let tip = view
            .entries
            .last()
            .map(|e| s(&e["id"]))
            .or(view.transcript_id.as_deref())
            .unwrap_or(&self.id);
        if stored["branch"] != branch || stored["observedTip"] != tip {
            // A branch update clears the client's live text, even when only a title was appended.
            if self.assistant.is_some() && branch == tip {
                let mut title_parent = branch.as_str();
                for entry in view.entries.iter().rev() {
                    if entry["type"] != "session_info" || entry["id"] != title_parent {
                        break;
                    }
                    title_parent = entry["parentId"].as_str().unwrap_or(&self.id);
                    if stored["branch"] == title_parent && stored["observedTip"] == title_parent {
                        return Ok(());
                    }
                }
            }
            let c = store.update_session(&self.id, json!({"branch":branch,"observedTip":tip}))?;
            let rev = c.value["revision"].as_i64().unwrap_or_default();
            let history = self.history(view, rev, None, limits::PAGE_ENTRIES)?;
            self.emit(
                &json!(rev),
                json!({"type":"branch.updated","branch":branch,"history":history}),
            );
        }
        Ok(())
    }
    pub fn receive(
        &mut self,
        event: &Value,
        view: &SessionView,
        store: &mut ControlStore,
    ) -> Result<()> {
        if self.disposed {
            return Ok(());
        }
        let m = &event["message"];
        match s(&event["type"]) {
            "compaction_start" | "compaction_end" => {
                self.compacting = event["type"] == "compaction_start";
                self.compaction_dirty = true;
                if !self.compacting {
                    self.settle_run(store, view, self.runtime_run.clone().as_deref())?
                }
            }
            "agent_settled" => self.settle_run(store, view, self.runtime_run.clone().as_deref())?,
            "agent_start" => {
                let meta = store.session_metadata(&self.id)?;
                let prev = &meta["run"];
                let continues = matches!(s(&prev["state"]), "running" | "waiting" | "cancelling")
                    && !s(&prev["id"]).is_empty();
                let id = if continues {
                    s(&prev["id"]).to_owned()
                } else {
                    uuid()
                };
                let mut run = json!({"state":if prev["state"]=="cancelling"{"cancelling"}else{"running"},"id":id});
                if continues && !s(&prev["turnId"]).is_empty() {
                    run["turnId"] = prev["turnId"].clone()
                }
                if let Some(o) = &self.origin {
                    run["origin"] = o.clone()
                }
                self.publish(
                    store,
                    json!({"type":"run.updated","run":run}),
                    Some(json!({"run":run})),
                )?;
                self.runtime_run = Some(id);
            }
            "message_start" => {
                self.start_queued(m, view, store)?;
                if m["role"] == "assistant" {
                    self.sync_cursor(view, store)?;
                    let id = uuid();
                    self.active_display = display(m).map(|d| json!({"message":id,"display":d}));
                    self.live_source = Some(m.clone());
                    self.assistant = Some(id);
                    self.display_dirty = true;
                    self.flush_display(store)?;
                }
            }
            "message_update" => {
                if let Some(id) = self.assistant.clone() {
                    if self.active_display.is_none()
                        && let Some(d) = display(m).filter(|v| v["kind"] == "assistant")
                    {
                        self.active_display = Some(json!({"message":id,"display":d}));
                        self.display_dirty = true;
                    }
                    let d = &event["assistantMessageEvent"];
                    if matches!(s(&d["type"]), "text_delta" | "thinking_delta") {
                        self.delta_utf8(
                            d["contentIndex"].as_u64().unwrap_or_default() as usize,
                            if d["type"] == "text_delta" {
                                "assistant"
                            } else {
                                "thinking"
                            },
                            s(&d["delta"]),
                            |p, id| p.publish_completion(store, id),
                        )?;
                    }
                }
            }
            "message_end" if m["role"] == "assistant" => {
                if let Some(id) = self.assistant.take() {
                    self.live_source = None;
                    if !self.ids.values().any(|entry| *entry == id) {
                        self.completed.push_back((digest(m), id));
                    }
                }
            }
            "tool_execution_start" => {
                let id = tool_id(&event["toolCallId"]);
                let message = self
                    .assistant
                    .clone()
                    .or_else(|| {
                        view.entries
                            .iter()
                            .rev()
                            .find(|e| e["type"] == "message" && e["message"]["role"] == "assistant")
                            .map(|e| self.message_id(e))
                    })
                    .unwrap_or_else(|| self.id.clone());
                self.tools.insert(id.clone(),json!({"id":id,"name":tool_name(&event["toolName"]),"message":message,"state":"running","output":"","truncated":false}));
                self.dirty_tools.insert(id);
            }
            "tool_execution_update" | "tool_execution_end" => {
                let id = tool_id(&event["toolCallId"]);
                if let Some(t) = self.tools.get_mut(&id) {
                    let end = event["type"] == "tool_execution_end";
                    let output = result_text(&event[if end { "result" } else { "partialResult" }]);
                    t["output"] = json!(bounded_text(&output, limits::STATUS_TEXT_BYTES));
                    t["truncated"] = json!(output.len() > limits::STATUS_TEXT_BYTES);
                    if end {
                        t["state"] = json!(if event["isError"] == true {
                            "failed"
                        } else {
                            "completed"
                        })
                    }
                    self.dirty_tools.insert(id);
                }
            }
            _ => {}
        }
        self.schedule();
        Ok(())
    }
    fn receive_update(
        &mut self,
        message: &felan_models::AssistantMessageSnapshot,
        event: &felan_models::AssistantMessageEvent,
        store: &Mutex<ControlStore>,
    ) -> Result<()> {
        use felan_models::AssistantMessageEvent as E;
        if self.disposed {
            return Ok(());
        }
        if let Some(id) = &self.assistant {
            if self.active_display.is_none()
                && let Some(d) = display(&json!(message)).filter(|v| v["kind"] == "assistant")
            {
                self.active_display = Some(json!({"message":id,"display":d}));
                self.display_dirty = true;
            }
            let text = match event {
                E::TextDelta {
                    content_index,
                    delta,
                    ..
                } => Some((*content_index, "assistant", delta)),
                E::ThinkingDelta {
                    content_index,
                    delta,
                    ..
                } => Some((*content_index, "thinking", delta)),
                _ => None,
            };
            if let Some((index, kind, delta)) = text {
                self.delta_utf8(index, kind, delta, |p, id| {
                    p.publish_completion(&mut store.lock().unwrap(), id)
                })?;
            }
        }
        self.schedule();
        Ok(())
    }
    pub fn delta_utf16(
        &mut self,
        store: &mut ControlStore,
        index: usize,
        kind: &str,
        units: impl IntoIterator<Item = u16>,
    ) -> Result<()> {
        self.delta(
            index,
            kind,
            |high| {
                let mut units: Vec<_> = high.take().into_iter().chain(units).collect();
                if units.last().is_some_and(|u| (0xd800..=0xdbff).contains(u)) {
                    *high = units.pop();
                }
                String::from_utf16(&units).ok().map(std::borrow::Cow::Owned)
            },
            |p, id| p.publish_completion(store, id),
        )
    }
    fn delta_utf8(
        &mut self,
        index: usize,
        kind: &str,
        text: &str,
        publish_completion: impl FnOnce(&mut Self, &str) -> Result<()>,
    ) -> Result<()> {
        self.delta(
            index,
            kind,
            |high| (high.is_none() || text.is_empty()).then_some(std::borrow::Cow::Borrowed(text)),
            publish_completion,
        )
    }
    fn delta<'a>(
        &mut self,
        index: usize,
        kind: &str,
        decode: impl FnOnce(&mut Option<u16>) -> Option<std::borrow::Cow<'a, str>>,
        publish_completion: impl FnOnce(&mut Self, &str) -> Result<()>,
    ) -> Result<()> {
        let Some(message) = self.assistant.clone() else {
            return Ok(());
        };
        let id = format!("{message}:{index}");
        if self.completion.contains_key(&id) || self.omitted.contains_key(&id) {
            return Ok(());
        }
        if !self.streams.contains_key(&id)
            && self.streams.len() + self.completion.len() >= limits::ACTIVE_STREAMS
        {
            self.omitted.insert(id, message);
            return Ok(());
        }
        let st = self.streams.entry(id.clone()).or_insert_with(|| Stream {
            message: message.clone(),
            kind: kind.into(),
            text: String::new(),
            offset: 0,
            high: None,
        });
        let reason = match decode(&mut st.high) {
            None => "lost",
            Some(t)
                if st.text.len() + t.len() <= limits::ACTIVE_STREAM_BYTES
                    && self.stream_bytes + t.len() <= limits::ACTIVE_STREAMS_BYTES =>
            {
                let offset = st.offset;
                st.offset += t.chars().count();
                if st.kind != kind {
                    st.kind = kind.into();
                }
                st.text.push_str(t.as_ref());
                self.stream_bytes += t.len();
                if !t.is_empty() {
                    self.frames.push(json!({"v":1,"session":self.id,"stream":{"id":id,"message":message,"kind":kind,"offset":offset},"text":t}));
                }
                return Ok(());
            }
            _ => "limit",
        };
        self.stream_bytes -= st.text.len();
        self.streams.shift_remove(&id);
        let marker = json!({"id":id,"message":message,"kind":kind,"reason":reason});
        self.completion.insert(id.clone(), marker);
        self.dirty_completion.insert(id.clone());
        publish_completion(self, &id)
    }
    fn publish_completion(&mut self, store: &mut ControlStore, id: &str) -> Result<()> {
        if let Some(marker) = self.completion.get(id) {
            self.publish(
                store,
                json!({"type":"stream.completion_only","stream":marker}),
                None,
            )?
        }
        self.dirty_completion.shift_remove(id);
        Ok(())
    }
    pub fn refresh(&mut self, view: &SessionView, store: &mut ControlStore) -> Result<()> {
        self.refresh_with_catalog(view, store, None)
    }
    fn refresh_with_catalog(
        &mut self,
        view: &SessionView,
        store: &mut ControlStore,
        catalog: Option<Result<PreparedCatalog>>,
    ) -> Result<()> {
        if self.disposed {
            return Ok(());
        }
        self.deadline = None;
        store.assert_current()?;
        let cid = "compaction:progress";
        if self.compaction_dirty
            && (!self.compacting
                || self.presentation.contains_key(cid)
                || self.presentation.len() < limits::PAGE_ENTRIES)
        {
            if self.compacting {
                self.set_presentation(store,&json!({"id":cid,"kind":"status","key":cid,"value":{"kind":"text","text":"Compacting context…"},"fallback":"Compacting context…"}))?;
            }
            self.compaction_dirty = false;
            if !self.compacting && self.presentation.contains_key(cid) {
                self.set_presentation(store, &json!({"id":cid,"remove":true}))?;
            }
        }
        for id in self.dirty_completion.clone() {
            self.publish_completion(store, &id)?
        }
        let start = if self.scanned <= view.entries.len()
            && self
                .scanned
                .checked_sub(1)
                .and_then(|i| view.entries[i]["id"].as_str())
                == self.last_scanned.as_deref()
        {
            self.scanned
        } else {
            0
        };
        for e in &view.entries[start..] {
            let eid = s(&e["id"]);
            if self.seen.contains(eid) {
                continue;
            }
            if visible(e) {
                if e["type"] == "message"
                    && matches!(
                        s(&e["message"]["role"]),
                        "user" | "assistant" | "bashExecution"
                    )
                    && store.session_metadata(&self.id)?["draft"] == true
                {
                    self.materialize(store)?
                }
                if let Some(o) = &self.origin {
                    self.origins.insert(eid.into(), o.clone());
                }
                let (m, _) = self.message(e);
                let id = &m["id"];
                let c = store.project(
                    &self.id,
                    &[json!({"type":"message","id":id,"entryId":eid,"state":"observed"})],
                    true,
                )?;
                self.streams.retain(|_, st| {
                    if *id == st.message {
                        self.stream_bytes -= st.text.len();
                        false
                    } else {
                        true
                    }
                });
                self.completion.retain(|_, st| st["message"] != *id);
                self.omitted.retain(|_, m| *id != *m);
                self.emit(
                    &c.value["revision"],
                    json!({"type":"message.completed","message":m}),
                );
                if self
                    .active_display
                    .as_ref()
                    .is_some_and(|d| d["message"] == *id)
                {
                    self.active_display = None;
                    self.display_dirty = true
                }
            }
            self.seen.insert(eid.into());
        }
        self.scanned = view.entries.len();
        self.last_scanned = view.entries.last().map(|e| s(&e["id"]).into());
        self.flush_display(store)?;
        for id in self.dirty_tools.clone() {
            self.publish(
                store,
                json!({"type":"tool.updated","tool":self.tools[&id]}),
                None,
            )?;
        }
        self.dirty_tools.clear();
        let mut excess = self.tools.len().saturating_sub(limits::PAGE_ENTRIES);
        self.tools.retain(|_, t| {
            if excess > 0 && t["state"] != "running" {
                excess -= 1;
                false
            } else {
                true
            }
        });
        self.refresh_queue(view, store)?;
        let meta = store.session_metadata(&self.id)?;
        if meta["title"] != view.title {
            self.publish(store,json!({"type":"metadata.updated","title":view.title,"state":meta["state"],"residency":meta["residency"]}),Some(json!({"title":view.title})))?;
        }
        let model = json!({"provider":view.model["provider"],"id":view.model["id"]});
        if wire::parse_named("ModelSchema", &model).is_ok()
            && wire::parse_named("ThinkingSchema", &view.thinking).is_ok()
            && (digest(&meta["model"]) != digest(&model) || meta["thinking"] != view.thinking)
        {
            self.publish(
                store,
                json!({"type":"model.updated","model":model,"thinking":view.thinking}),
                Some(json!({"model":model,"thinking":view.thinking})),
            )?;
        }
        self.sync_cursor(view, store)?;
        let catalog = catalog.unwrap_or_else(|| Self::prepare_catalog(&view.catalog))?;
        self.publish_catalog(catalog, store)?;
        self.sync_command_state(view.idle, store)?;
        if let Some(hook) = self.on_refresh.clone() {
            hook(self, view, store)?;
        }
        Ok(())
    }
    pub(crate) fn refresh_catalog(
        &mut self,
        catalog: &Value,
        store: &mut ControlStore,
    ) -> Result<()> {
        self.publish_catalog(Self::prepare_catalog(catalog)?, store)
    }
    fn prepare_catalog(catalog: &Value) -> Result<PreparedCatalog> {
        let value = wire::parse_named("CatalogSchema", catalog)?;
        let key = digest(&value);
        Ok(PreparedCatalog { value, key })
    }
    fn publish_catalog(
        &mut self,
        PreparedCatalog { value, key }: PreparedCatalog,
        store: &mut ControlStore,
    ) -> Result<()> {
        if key != self.catalog {
            self.publish(
                store,
                json!({"type":"catalog.updated","catalog":value}),
                None,
            )?;
            self.catalog = key;
        }
        Ok(())
    }
}
