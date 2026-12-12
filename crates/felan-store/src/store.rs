use crate::{
    indexed::{Draft, Indexed, Link},
    rows::{Rows, assemble},
    *,
};
use indexmap::IndexSet;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlState {
    pub version: u8,
    pub namespace: String,
    pub agent_dir: String,
    pub clock: i64,
    pub sessions: Vec<Arc<Value>>,
    pub requests: Vec<Arc<Value>>,
    pub interactions: Vec<Arc<Value>>,
    pub continuations: Vec<Arc<Value>>,
    pub resources: Vec<Arc<Value>>,
}
impl ControlState {
    pub(crate) fn empty(ns: &str, agent: &str, clock: i64) -> Self {
        Self {
            version: 1,
            namespace: ns.to_owned(),
            agent_dir: agent.to_owned(),
            clock,
            sessions: vec![],
            requests: vec![],
            interactions: vec![],
            continuations: vec![],
            resources: vec![],
        }
    }
    pub(crate) fn table(&self, t: Table) -> &Vec<Arc<Value>> {
        match t {
            Table::Sessions => &self.sessions,
            Table::Requests => &self.requests,
            Table::Interactions => &self.interactions,
            Table::Continuations => &self.continuations,
            Table::Resources => &self.resources,
            Table::Projections => unreachable!("projections belong to sessions"),
        }
    }
    pub(crate) fn table_mut(&mut self, t: Table) -> &mut Vec<Arc<Value>> {
        match t {
            Table::Sessions => &mut self.sessions,
            Table::Requests => &mut self.requests,
            Table::Interactions => &mut self.interactions,
            Table::Continuations => &mut self.continuations,
            Table::Resources => &mut self.resources,
            Table::Projections => unreachable!("projections belong to sessions"),
        }
    }
    pub(crate) fn get(&self, t: Table, id: &str) -> Option<&Value> {
        self.table(t)
            .iter()
            .find(|r| r["id"] == id)
            .map(Arc::as_ref)
    }
    pub(crate) fn edit(&mut self, t: Table, id: &str) -> Result<&mut Value> {
        self.table_mut(t)
            .iter_mut()
            .find(|r| r["id"] == id)
            .map(Arc::make_mut)
            .ok_or_else(|| not_found(t))
    }
    pub(crate) fn activity(&mut self, id: &str, at: i64) {
        let mut visited = HashSet::new();
        let mut id = id.to_owned();
        while visited.insert(id.clone()) {
            let Some(row) = self.sessions.iter_mut().find(|r| r["id"] == id) else {
                break;
            };
            if num(&row["activityAt"]) < at {
                Arc::make_mut(row)["activityAt"] = json!(at);
            }
            let Some(parent) = row["parent"].as_str() else {
                break;
            };
            id = parent.to_owned();
        }
    }
    fn drop_sessions(&mut self, mut ids: HashSet<String>) {
        if ids.is_empty() {
            return;
        }
        loop {
            let n = ids.len();
            for s in &self.sessions {
                if ids.contains(string(&s["root"])) || ids.contains(string(&s["parent"])) {
                    ids.insert(string(&s["id"]).into());
                }
            }
            if n == ids.len() {
                break;
            }
        }
        self.sessions.retain(|s| !ids.contains(string(&s["id"])));
        self.requests
            .retain(|r| !ids.contains(string(&r["session"])));
        self.resources
            .retain(|r| !ids.contains(string(&r["session"])));
        self.continuations
            .retain(|c| !ids.contains(string(&c["session"])));
        self.interactions
            .retain(|i| !ids.contains(string(&i["scope"]["session"])));
    }
    pub(crate) fn validate_refs(
        &self,
        p: &dyn Protocol,
        changed: &HashSet<(Table, String)>,
    ) -> Result<()> {
        let refs = Refs::new(&self.sessions, &self.interactions);
        for (t, msg) in REF_CHECKS {
            for r in self.table(t) {
                let structural = changed.contains(&(t, string(&r["id"]).into()));
                if !refs.valid(t, r, structural, p) {
                    return Err(failure(msg));
                }
            }
        }
        Ok(())
    }
    fn repair(
        &mut self,
        o: &dyn Ownership,
        p: &dyn Protocol,
        unowned: &mut IndexSet<PathBuf>,
        now: &dyn Fn() -> i64,
    ) -> bool {
        for t in Table::ROWS {
            let mut seen = HashSet::new();
            self.table_mut(t)
                .retain(|v| seen.insert(string(&v["id"]).to_owned()));
        }
        let refs = Refs::new(&self.sessions, &self.interactions);
        let dropped = self
            .sessions
            .iter()
            .filter(|s| {
                if !refs.valid_session(s, true) {
                    return true;
                }
                let path = Path::new(string(&s["piPath"]));
                if !o
                    .canonical_path(path)
                    .is_ok_and(|v| v.as_os_str() == path.as_os_str())
                {
                    return true;
                }
                if !o.roots().iter().any(|r| path.starts_with(r))
                    && let Some(dir) = path.parent()
                {
                    unowned.insert(dir.to_owned());
                }
                false
            })
            .map(|s| string(&s["id"]).into())
            .collect();
        self.drop_sessions(dropped);
        let refs = Refs::new(&self.sessions, &[]);
        self.requests = self
            .requests
            .iter()
            .filter(|r| refs.valid_request(r, true, p))
            .cloned()
            .collect();
        self.interactions = self
            .interactions
            .iter()
            .filter(|r| refs.valid_interaction(r, true, p))
            .cloned()
            .collect();
        let refs = Refs::new(&self.sessions, &self.interactions);
        self.continuations = self
            .continuations
            .iter()
            .filter(|r| refs.valid_continuation(r))
            .cloned()
            .collect();
        self.resources = self
            .resources
            .iter()
            .filter(|r| refs.scoped(r))
            .cloned()
            .collect();
        for s in &mut self.sessions {
            if s.get("activityAt").is_none() {
                let at = written_at(string(&s["piPath"]))
                    .unwrap_or(num(&s["updatedAt"]))
                    .min(now());
                if !(0..=MAX_SAFE).contains(&at) {
                    return false;
                }
                Arc::make_mut(s)["activityAt"] = json!(at);
            }
        }
        for i in 0..self.sessions.len() {
            let s = self.sessions[i].clone();
            self.activity(string(&s["id"]), num(&s["activityAt"]));
        }
        true
    }
}
const REF_CHECKS: [(Table, &str); 5] = [
    (Table::Requests, "Invalid durable request state."),
    (Table::Interactions, "Interaction scope mismatch."),
    (
        Table::Continuations,
        "Continuation lacks a committed winning answer.",
    ),
    (
        Table::Sessions,
        "Session metadata or root lineage is inconsistent.",
    ),
    (Table::Resources, "Resource scope mismatch."),
];

enum Refs<'a> {
    Direct(&'a Indexed),
    Snapshot {
        sessions: HashMap<&'a str, &'a Value>,
        interactions: HashMap<&'a str, &'a Value>,
    },
}
impl<'a> Refs<'a> {
    fn new(sessions: &'a [Arc<Value>], interactions: &'a [Arc<Value>]) -> Self {
        fn by_id(rows: &[Arc<Value>]) -> HashMap<&str, &Value> {
            rows.iter()
                .map(|r| (string(&r["id"]), r.as_ref()))
                .collect()
        }
        Self::Snapshot {
            sessions: by_id(sessions),
            interactions: by_id(interactions),
        }
    }
    fn lookup(&self, t: Table, id: &str) -> Option<&'a Value> {
        match self {
            Self::Direct(rows) => rows.get(t, id),
            Self::Snapshot {
                sessions,
                interactions,
            } => {
                if t == Table::Sessions {
                    sessions.get(id).copied()
                } else {
                    interactions.get(id).copied()
                }
            }
        }
    }
    fn valid(&self, t: Table, r: &Value, structural: bool, p: &dyn Protocol) -> bool {
        match t {
            Table::Requests => self.valid_request(r, structural, p),
            Table::Interactions => self.valid_interaction(r, structural, p),
            Table::Continuations => self.valid_continuation(r),
            Table::Sessions => self.valid_session(r, structural),
            _ => self.scoped(r),
        }
    }
    fn valid_session(&self, s: &Value, structural: bool) -> bool {
        if let Some(e) = s.get("execution")
            && (s.get("parent").is_none()
                || (e.get("completedAt").is_some() != e.get("outcome").is_some())
                || (e["completionPending"] == true && e.get("completedAt").is_none()))
        {
            return false;
        }
        if s.get("deletedAt").is_some()
            && (s["state"] != "closed"
                || s["residency"] != "evicted"
                || s["run"]["state"] != "idle")
        {
            return false;
        }
        if structural {
            let Some(p) = s["projections"].as_array() else {
                return false;
            };
            let mut keys = HashSet::new();
            if p.len() > 256 || p.iter().any(|r| !keys.insert(string(&r["key"]))) {
                return false;
            }
        }
        let mut row = s;
        let mut path = HashSet::new();
        loop {
            if !path.insert(string(&row["id"])) || row["root"] != s["root"] {
                return false;
            }
            let Some(parent) = row["parent"].as_str() else {
                return row["id"] == s["root"];
            };
            let Some(a) = self.lookup(Table::Sessions, parent) else {
                return false;
            };
            row = a;
        }
    }
    fn valid_request(&self, r: &Value, structural: bool, p: &dyn Protocol) -> bool {
        if structural
            && (!schema::durable(&r["op"])
                || !retain_until(string(&r["id"]), num(&r["admittedAt"]))
                    .is_ok_and(|n| num(&r["retainUntil"]) >= n)
                || (r["phase"] == "terminal") != r.get("response").is_some()
                || r.get("response").is_some_and(|v| {
                    !p.response(string(&r["op"]), v)
                        .is_ok_and(|v| v["re"] == r["id"])
                }))
        {
            return false;
        }
        self.has_ref(r)
    }
    fn has_ref(&self, r: &Value) -> bool {
        r["session"]
            .as_str()
            .is_none_or(|s| self.lookup(Table::Sessions, s).is_some())
    }
    fn scoped(&self, r: &Value) -> bool {
        self.lookup(Table::Sessions, string(&r["session"]))
            .is_some_and(|s| s["root"] == r["root"])
    }
    fn valid_interaction(&self, r: &Value, structural: bool, p: &dyn Protocol) -> bool {
        (!structural || p.interaction(r).is_ok())
            && (r["scope"]["kind"] != "session" || self.scoped(&r["scope"]))
    }
    fn valid_continuation(&self, r: &Value) -> bool {
        self.has_ref(r)
            && self
                .lookup(Table::Interactions, string(&r["interaction"]))
                .is_some_and(|i| {
                    i["state"] == "answered"
                        && i["deferrable"] == true
                        && i["scope"]["kind"] == "session"
                        && i["scope"]["session"] == r["session"]
                })
    }
}
impl Draft<'_> {
    pub(crate) fn validate_refs(
        &self,
        p: &dyn Protocol,
        changed: &HashSet<(Table, String)>,
    ) -> Result<()> {
        use Table::{Interactions, Sessions};
        let mut affected: HashMap<Table, HashSet<&str>> = HashMap::new();
        let mut lineage = vec![];
        for (t, rows) in &self.undo {
            for (id, previous) in rows {
                let old = previous.as_ref().map(|(_, r)| r.as_ref());
                let new = self.get(*t, id);
                affected.entry(*t).or_default().insert(id);
                let changed_field =
                    |field: &str| old.and_then(|r| r.get(field)) != new.and_then(|r| r.get(field));
                if *t == Sessions {
                    if old.is_some() != new.is_some() || changed_field("root") {
                        for (dependent, key) in self.linked(Link::Session, id) {
                            affected.entry(dependent).or_default().insert(key);
                        }
                    }
                    if old.is_some() != new.is_some()
                        || changed_field("root")
                        || changed_field("parent")
                    {
                        lineage.push(id.as_str());
                    }
                } else if *t == Interactions
                    && ["state", "deferrable", "scope"]
                        .into_iter()
                        .any(changed_field)
                {
                    for (dependent, key) in self.linked(Link::Interaction, id) {
                        affected.entry(dependent).or_default().insert(key);
                    }
                }
            }
        }
        let mut walked = HashSet::new();
        while let Some(id) = lineage.pop() {
            if walked.insert(id) {
                for (_, child) in self.linked(Link::Parent, id) {
                    affected.entry(Sessions).or_default().insert(child);
                    lineage.push(child);
                }
            }
        }
        let refs = Refs::Direct(self);
        for (t, msg) in REF_CHECKS {
            if let Some(keys) = affected.get(&t) {
                for id in keys {
                    if let Some(r) = self.get(t, id)
                        && !refs.valid(
                            t,
                            r,
                            (t != Sessions || self.projects(id))
                                && changed.contains(&(t, (*id).into())),
                            p,
                        )
                    {
                        return Err(failure(msg));
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn metadata_copy(s: &Value) -> Value {
    Value::Object(
        s.as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| *k != "projections")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}
pub(crate) fn written_at(p: &str) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_nanos().div_ceil(1_000_000) as i64),
    })
}
pub(crate) fn not_found(t: Table) -> StoreError {
    missing(match t {
        Table::Sessions => "Session not found.",
        Table::Requests => "Request not found.",
        Table::Interactions => "Interaction not found.",
        Table::Continuations => "Continuation not found.",
        _ => "Resource not found.",
    })
}
pub(crate) fn retain_until(id: &str, at: i64) -> Result<i64> {
    let u = uuid::Uuid::parse_str(id)
        .ok()
        .filter(|u| {
            u.get_version_num() == 7 && u.get_variant() == uuid::Variant::RFC4122 && id.len() == 36
        })
        .ok_or_else(|| invalid("Mutation request ID must be UUIDv7"))?;
    Ok(((u.as_u128() >> 80) as i64).max(at) + RETENTION_MS)
}
#[derive(Serialize, Debug)]
pub struct ControlCommit<T> {
    pub value: T,
    pub revisions: indexmap::IndexMap<String, i64>,
}
pub struct StoreOptions {
    pub directory: Option<PathBuf>,
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
    pub fault: Option<Fault>,
}
impl Default for StoreOptions {
    fn default() -> Self {
        Self {
            directory: None,
            now: Arc::new(timestamp),
            fault: None,
        }
    }
}
pub struct ControlStore {
    pub(crate) file: ControlDatabase,
    pub(crate) protocol: Arc<dyn Protocol>,
    pub(crate) state: Indexed,
    rows: Rows,
    pub(crate) ceilings: HashMap<String, i64>,
    unowned: IndexSet<PathBuf>,
    recovery_required: bool,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
}
impl ControlStore {
    pub fn open(
        owner: Arc<dyn Ownership>,
        protocol: Arc<dyn Protocol>,
        options: StoreOptions,
    ) -> Result<Self> {
        let dir = options
            .directory
            .unwrap_or_else(|| owner.agent_dir().join("daemon-control"));
        let mut file = ControlDatabase::open(owner.clone(), &dir, options.fault)?;
        let mut unowned = IndexSet::new();
        let mut rows = Rows::default();
        let raw = file.read()?;
        let mut state = None;
        if let Some(raw) = raw {
            if let Some(mut loaded) = assemble(&raw)
                && loaded.namespace == owner.namespace_id()
                && Path::new(&loaded.agent_dir).as_os_str() == owner.agent_dir().as_os_str()
                && loaded.repair(
                    owner.as_ref(),
                    protocol.as_ref(),
                    &mut unowned,
                    options.now.as_ref(),
                )
            {
                state = Some(loaded);
                rows = Rows::load(&raw)?;
            } else {
                file.quarantine()?;
            }
        }
        let recovery_required = state.is_some();
        let state = match state {
            Some(s) => s,
            None => {
                let now = (options.now)();
                check_clock(now)?;
                let state = ControlState::empty(
                    owner.namespace_id(),
                    owner
                        .agent_dir()
                        .to_str()
                        .ok_or_else(|| invalid("Invalid agent directory."))?,
                    now,
                );
                rows.persist(&file, &state, &mut HashMap::new(), protocol.as_ref())?;
                state
            }
        };
        Ok(Self {
            file,
            protocol,
            state: Indexed::new(state),
            rows,
            ceilings: HashMap::new(),
            unowned,
            recovery_required,
            now: options.now,
        })
    }
    pub fn directory(&self) -> &Path {
        self.file.directory()
    }
    pub fn assert_current(&self) -> Result<()> {
        self.file.assert_current()
    }
    pub fn database(&self) -> &ControlDatabase {
        &self.file
    }
    pub fn close(&mut self) {
        self.file.close();
    }
    pub fn needs_recovery(&self) -> bool {
        self.recovery_required
    }
    pub fn snapshot(&self) -> Result<ControlState> {
        self.assert_current()?;
        Ok(self.state.snapshot())
    }
    pub fn session(&self, id: &str) -> Result<Value> {
        self.assert_current()?;
        self.state.find(Table::Sessions, id).cloned()
    }
    pub fn session_metadata(&self, id: &str) -> Result<Value> {
        self.assert_current()?;
        self.state.find(Table::Sessions, id).map(metadata_copy)
    }
    pub fn session_metadatas(&self) -> Result<Vec<Value>> {
        self.assert_current()?;
        Ok(self
            .state
            .table(Table::Sessions)
            .values()
            .map(|row| metadata_copy(row))
            .collect())
    }
    pub fn session_metadatas_for_root(&self, root: &str) -> Result<Vec<Value>> {
        self.session_metadatas_linked(Link::Root, root)
    }
    pub fn child_session_metadatas(&self, parent: &str) -> Result<Vec<Value>> {
        self.session_metadatas_linked(Link::Parent, parent)
    }
    fn session_metadatas_linked(&self, link: Link, key: &str) -> Result<Vec<Value>> {
        self.assert_current()?;
        Ok(self
            .state
            .linked(link, key)
            .filter_map(|(_, id)| self.state.get(Table::Sessions, id))
            .map(metadata_copy)
            .collect())
    }
    pub fn has_session_transcript(&self, path: &Path) -> Result<bool> {
        self.assert_current()?;
        Ok(path
            .to_str()
            .is_some_and(|path| self.state.linked(Link::Path, path).next().is_some()))
    }
    pub fn session_tree_metadatas(&self, id: &str) -> Result<Vec<Value>> {
        self.assert_current()?;
        Ok(self
            .state
            .tree(id)
            .into_iter()
            .filter_map(|id| self.state.get(Table::Sessions, &id))
            .map(metadata_copy)
            .collect())
    }
    pub fn session_rows_for_roots<'a>(
        &self,
        roots: impl IntoIterator<Item = &'a str>,
    ) -> Result<Vec<Arc<Value>>> {
        self.assert_current()?;
        let rows = self.state.table(Table::Sessions);
        Ok(roots
            .into_iter()
            .flat_map(|root| self.state.linked(Link::Root, root))
            .filter_map(|(_, id)| rows.get(id).cloned())
            .collect())
    }
    pub fn clock(&self) -> Result<i64> {
        self.assert_current()?;
        Ok(self.state.clock)
    }
    pub fn find_session_metadata(&self, id: &str) -> Result<Option<Value>> {
        self.assert_current()?;
        Ok(self.state.get(Table::Sessions, id).map(metadata_copy))
    }
    pub fn interactions(&self) -> Result<Vec<Arc<Value>>> {
        self.assert_current()?;
        Ok(self
            .state
            .table(Table::Interactions)
            .values()
            .cloned()
            .collect())
    }
    pub fn interaction(&self, id: &str) -> Result<Option<Arc<Value>>> {
        self.assert_current()?;
        Ok(self.state.table(Table::Interactions).get(id).cloned())
    }
    pub fn interactions_for_session(&self, id: &str) -> Result<Vec<Arc<Value>>> {
        self.assert_current()?;
        let rows = self.state.table(Table::Interactions);
        Ok(self
            .state
            .linked(Link::Session, id)
            .filter(|(t, _)| *t == Table::Interactions)
            .filter_map(|(_, id)| rows.get(id).cloned())
            .collect())
    }
    pub fn interactions_for_root(&self, root: &str) -> Result<Vec<Arc<Value>>> {
        self.assert_current()?;
        let rows = self.state.table(Table::Interactions);
        Ok(self
            .state
            .linked(Link::InteractionRoot, root)
            .filter_map(|(_, id)| rows.get(id).cloned())
            .collect())
    }
    pub fn request(&self, id: &str) -> Result<Option<Value>> {
        self.assert_current()?;
        Ok(self.state.get(Table::Requests, id).cloned())
    }
    pub fn resource(&self, id: &str) -> Result<Option<Value>> {
        self.assert_current()?;
        Ok(self.state.get(Table::Resources, id).cloned())
    }
    pub fn resources(&self, root: Option<&str>) -> Result<Vec<Arc<Value>>> {
        self.assert_current()?;
        let rows = self.state.table(Table::Resources);
        Ok(if let Some(root) = root {
            self.state
                .linked(Link::ResourceRoot, root)
                .filter_map(|(_, id)| rows.get(id).cloned())
                .collect()
        } else {
            rows.values().cloned().collect()
        })
    }
    pub fn own_persisted_roots(&mut self) -> Result<()> {
        let mut dropped = HashSet::new();
        for dir in &self.unowned {
            if !dir.exists() || self.file.owner.own_root(dir).is_err() {
                self.file.owner.assert_current()?;
                for s in self.state.table(Table::Sessions).values() {
                    if Path::new(string(&s["piPath"])).parent() == Some(dir) {
                        dropped.insert(string(&s["id"]).to_owned());
                    }
                }
            }
        }
        self.unowned.clear();
        if !dropped.is_empty() {
            let mut state = self.state.snapshot();
            state.drop_sessions(dropped);
            self.install(state)?;
        }
        Ok(())
    }
    pub(crate) fn time(&self) -> Result<i64> {
        let now = (self.now)();
        check_clock(now)?;
        Ok(now.max(self.state.clock))
    }
    pub(crate) fn ready(&self) -> Result<()> {
        self.assert_current()?;
        if self.recovery_required {
            Err(failure(
                "Recover the persisted control state before admitting mutations.",
            ))
        } else {
            Ok(())
        }
    }
    pub(crate) fn install(&mut self, state: ControlState) -> Result<()> {
        self.rows.persist(
            &self.file,
            &state,
            &mut self.ceilings,
            self.protocol.as_ref(),
        )?;
        self.state = Indexed::new(state);
        Ok(())
    }
    pub(crate) fn commit<T>(
        &mut self,
        f: impl FnOnce(&mut Draft<'_>, &mut IndexSet<String>, i64) -> Result<T>,
    ) -> Result<ControlCommit<T>> {
        self.ready()?;
        let now = self.time()?;
        let mut draft = Draft::new(&mut self.state);
        let mut touched = IndexSet::new();
        let value = f(&mut draft, &mut touched, now)?;
        let mut revisions = indexmap::IndexMap::new();
        for id in touched {
            let row = draft.edit(Table::Sessions, &id)?;
            revisions.insert(id, revise(row, now));
        }
        let plan = self
            .rows
            .plan(&draft, now, &self.ceilings, self.protocol.as_ref())?;
        self.rows.apply(&self.file, plan, &mut self.ceilings)?;
        draft.finish(now);
        Ok(ControlCommit { value, revisions })
    }

    pub(crate) fn reserve_revision(&mut self, id: &str, revision: i64) -> Result<()> {
        let mut draft = Draft::new(&mut self.state);
        draft.edit(Table::Sessions, id)?["revision"] = json!(revision);
        let previous = self.ceilings.insert(id.into(), revision + 4095);
        let now = draft.clock;
        let result = self
            .rows
            .plan(&draft, now, &self.ceilings, self.protocol.as_ref())
            .and_then(|plan| self.rows.apply(&self.file, plan, &mut self.ceilings));
        if result.is_ok() {
            draft.finish(now);
        } else if let Some(previous) = previous {
            self.ceilings.insert(id.into(), previous);
        } else {
            self.ceilings.remove(id);
        }
        result
    }

    pub(crate) fn change_session(
        &mut self,
        id: &str,
        f: impl FnOnce(&mut Draft<'_>, &mut IndexSet<String>, i64) -> Result<()>,
    ) -> Result<ControlCommit<Value>> {
        let c = self.commit(f)?;
        Ok(ControlCommit {
            value: self.state.find(Table::Sessions, id)?.clone(),
            revisions: c.revisions,
        })
    }
    pub fn recover(&mut self, held: &[Value]) -> Result<ControlCommit<RecoveryPlan>> {
        if !self.recovery_required {
            return Err(invalid(
                "Recovery is only valid immediately after reopening persisted state.",
            ));
        }
        self.recovery_required = false;
        let r = (|| {
            self.ready()?;
            let now = self.time()?;
            let mut state = self.state.snapshot();
            let plan = recovery::recover(&mut state, now, held)?;
            let mut touched = plan.changed_sessions.clone();
            recovery::prune(&mut state, &mut touched, now);
            let mut revisions = indexmap::IndexMap::new();
            for id in touched {
                let row = state.edit(Table::Sessions, &id)?;
                revisions.insert(id, revise(row, now));
            }
            state.clock = now;
            self.install(state)?;
            Ok(ControlCommit {
                value: plan,
                revisions,
            })
        })();
        if r.is_err() {
            self.recovery_required = true;
        }
        r
    }
    pub fn compact(&mut self) -> Result<ControlCommit<()>> {
        self.commit(|s, t, n| s.prune(t, n))
    }
}
fn revise(row: &mut Value, now: i64) -> i64 {
    let rev = num(&row["revision"]) + 1;
    row["revision"] = json!(rev);
    row["updatedAt"] = json!(now);
    rev
}

fn check_clock(now: i64) -> Result<()> {
    if !(0..=MAX_SAFE).contains(&now) {
        Err(invalid("Invalid clock."))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_scope_filters_before_copying_metadata() {
        let mut state = ControlState::empty("ns", "/tmp", 0);
        state.sessions = [
            json!({"id":"a","root":"a","projections":[{"large":"ignored"}]}),
            json!({"id":"b","root":"b"}),
            json!({"id":"child-b","root":"b","parent":"b"}),
            json!({"id":"child-a","root":"a","parent":"a"}),
        ]
        .into_iter()
        .map(Arc::new)
        .collect();
        let indexed = Indexed::new(state);
        let ids: Vec<_> = indexed.linked(Link::Root, "a").map(|(_, id)| id).collect();
        assert_eq!(ids, ["a", "child-a"]);
    }
}
