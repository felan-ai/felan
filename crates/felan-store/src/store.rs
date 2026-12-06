use crate::{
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
    pub(crate) fn find(&self, t: Table, id: &str) -> Result<&Value> {
        self.get(t, id).ok_or_else(|| not_found(t))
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
        for (t, msg) in [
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
        ] {
            for r in self.table(t) {
                let structural = changed.contains(&(t, string(&r["id"]).into()));
                let ok = match t {
                    Table::Requests => refs.valid_request(r, structural, p),
                    Table::Interactions => refs.valid_interaction(r, structural, p),
                    Table::Continuations => refs.valid_continuation(r),
                    Table::Sessions => refs.valid_session(r, structural),
                    _ => refs.scoped(r),
                };
                if !ok {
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
struct Refs<'a> {
    sessions: HashMap<&'a str, &'a Value>,
    interactions: HashMap<&'a str, &'a Value>,
}
impl<'a> Refs<'a> {
    fn new(sessions: &'a [Arc<Value>], interactions: &'a [Arc<Value>]) -> Self {
        fn by_id(rows: &[Arc<Value>]) -> HashMap<&str, &Value> {
            rows.iter()
                .map(|r| (string(&r["id"]), r.as_ref()))
                .collect()
        }
        Self {
            sessions: by_id(sessions),
            interactions: by_id(interactions),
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
            let Some(a) = self.sessions.get(parent).copied() else {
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
            .is_none_or(|s| self.sessions.contains_key(s))
    }
    fn scoped(&self, r: &Value) -> bool {
        self.sessions
            .get(string(&r["session"]))
            .is_some_and(|s| s["root"] == r["root"])
    }
    fn valid_interaction(&self, r: &Value, structural: bool, p: &dyn Protocol) -> bool {
        (!structural || p.interaction(r).is_ok())
            && (r["scope"]["kind"] != "session" || self.scoped(&r["scope"]))
    }
    fn valid_continuation(&self, r: &Value) -> bool {
        self.has_ref(r)
            && self
                .interactions
                .get(string(&r["interaction"]))
                .is_some_and(|i| {
                    i["state"] == "answered"
                        && i["deferrable"] == true
                        && i["scope"]["kind"] == "session"
                        && i["scope"]["session"] == r["session"]
                })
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
fn collect_session_metadatas(
    sessions: &[Arc<Value>],
    root: Option<&str>,
    mut copy: impl FnMut(&Value) -> Value,
) -> Vec<Value> {
    sessions
        .iter()
        .filter(|row| root.is_none_or(|id| row["root"] == id))
        .map(|row| copy(row))
        .collect()
}
pub(crate) fn written_at(p: &str) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_nanos().div_ceil(1_000_000) as i64),
    })
}
fn not_found(t: Table) -> StoreError {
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
    pub(crate) state: ControlState,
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
                rows.persist(&file, &state, &HashMap::new(), protocol.as_ref())?;
                state
            }
        };
        Ok(Self {
            file,
            protocol,
            state,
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
        Ok(self.state.clone())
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
        self.collect_session_metadatas(None)
    }
    pub fn session_metadatas_for_root(&self, root: &str) -> Result<Vec<Value>> {
        self.collect_session_metadatas(Some(root))
    }
    fn collect_session_metadatas(&self, root: Option<&str>) -> Result<Vec<Value>> {
        self.assert_current()?;
        Ok(collect_session_metadatas(
            &self.state.sessions,
            root,
            metadata_copy,
        ))
    }
    pub fn find_session_metadata(&self, id: &str) -> Result<Option<Value>> {
        self.assert_current()?;
        Ok(self.state.get(Table::Sessions, id).map(metadata_copy))
    }
    pub fn interactions(&self) -> Result<Vec<Arc<Value>>> {
        self.assert_current()?;
        Ok(self.state.interactions.clone())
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
        Ok(self
            .state
            .resources
            .iter()
            .filter(|r| root.is_none_or(|v| r["root"] == v))
            .cloned()
            .collect())
    }
    pub fn own_persisted_roots(&mut self) -> Result<()> {
        let mut dropped = HashSet::new();
        for dir in &self.unowned {
            if !dir.exists() || self.file.owner.own_root(dir).is_err() {
                self.file.owner.assert_current()?;
                for s in &self.state.sessions {
                    if Path::new(string(&s["piPath"])).parent() == Some(dir) {
                        dropped.insert(string(&s["id"]).to_owned());
                    }
                }
            }
        }
        self.unowned.clear();
        if !dropped.is_empty() {
            let mut state = self.state.clone();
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
        self.rows
            .persist(&self.file, &state, &self.ceilings, self.protocol.as_ref())?;
        self.ceilings
            .retain(|id, _| state.get(Table::Sessions, id).is_some());
        self.state = state;
        Ok(())
    }
    pub(crate) fn commit<T>(
        &mut self,
        f: impl FnOnce(&mut ControlState, &mut IndexSet<String>, i64) -> Result<T>,
    ) -> Result<ControlCommit<T>> {
        self.ready()?;
        let now = self.time()?;
        let mut state = self.state.clone();
        let mut touched = IndexSet::new();
        let value = f(&mut state, &mut touched, now)?;
        let mut revisions = indexmap::IndexMap::new();
        for id in touched {
            let s = state.edit(Table::Sessions, &id)?;
            let rev = num(&s["revision"]) + 1;
            s["revision"] = json!(rev);
            s["updatedAt"] = json!(now);
            revisions.insert(id, rev);
        }
        state.clock = now;
        self.install(state)?;
        Ok(ControlCommit { value, revisions })
    }
    pub(crate) fn change_session(
        &mut self,
        id: &str,
        f: impl FnOnce(&mut ControlState, &mut IndexSet<String>, i64) -> Result<()>,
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
        let r = self.commit(|s, t, n| {
            let plan = recovery::recover(s, n, held)?;
            t.extend(plan.changed_sessions.iter().cloned());
            recovery::prune(s, t, n);
            Ok(plan)
        });
        if r.is_err() {
            self.recovery_required = true;
        }
        r
    }
    pub fn compact(&mut self) -> Result<ControlCommit<()>> {
        self.commit(|s, t, n| {
            recovery::prune(s, t, n);
            Ok(())
        })
    }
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
        let rows = [
            Arc::new(json!({"id":"a","root":"a","projections":[{"large":"ignored"}]})),
            Arc::new(json!({"id":"b","root":"b"})),
            Arc::new(json!({"id":"child-b","root":"b","parent":"b"})),
            Arc::new(json!({"id":"child-a","root":"a","parent":"a"})),
        ];
        let mut copied = Vec::new();
        let result = collect_session_metadatas(&rows, Some("a"), |row| {
            copied.push(row["id"].as_str().unwrap().to_owned());
            metadata_copy(row)
        });
        assert_eq!(copied, ["a", "child-a"]);
        assert_eq!(result.len(), 2);
        assert!(result.iter().all(|row| row.get("projections").is_none()));
    }
}
