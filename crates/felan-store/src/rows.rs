use crate::{indexed::Draft, ordered::Ordered, store::metadata_copy, *};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};

struct Cached {
    ord: i64,
    data: String,
    source: Option<Weak<Value>>,
}

#[derive(Default)]
pub(crate) struct Rows {
    tables: HashMap<Table, Ordered<Cached>>,
    projection_keys: Ordered<Vec<String>>,
    orphan_projections: Vec<String>,
    max_ord: i64,
    initialized: bool,
}

pub(crate) struct Pending {
    pub(crate) changes: ControlChanges,
    max_ord: i64,
    staged: Vec<(Table, String, Cached)>,
    changed: HashSet<(Table, String)>,
    seen: HashSet<(Table, String)>,
    projection_edits: Vec<(String, Vec<String>)>,
    removed_sessions: Vec<String>,
}

enum Source<'a> {
    Row(&'a Arc<Value>),
    Projection(&'a Value),
}

impl Pending {
    fn new(namespace: &str, agent_dir: &str, clock: i64, max_ord: i64) -> Self {
        Self {
            changes: ControlChanges {
                meta: ControlMeta {
                    namespace: namespace.into(),
                    agent_dir: agent_dir.into(),
                    clock,
                },
                deletes: vec![],
                upserts: vec![],
            },
            max_ord,
            staged: vec![],
            changed: HashSet::new(),
            seen: HashSet::new(),
            projection_edits: vec![],
            removed_sessions: vec![],
        }
    }

    fn visit(
        &mut self,
        persisted: &Rows,
        t: Table,
        id: &str,
        last: &mut i64,
        source: Source<'_>,
        ceiling: Option<i64>,
    ) -> Result<()> {
        let (row, source) = match source {
            Source::Row(row) => (row.as_ref(), Some(row)),
            Source::Projection(row) => (row, None),
        };
        let old = persisted.get(t, id);
        let position = old.filter(|r| r.ord > *last).map_or_else(
            || {
                self.max_ord = ((self.max_ord as f64) + 1.) as i64;
                self.max_ord
            },
            |r| r.ord,
        );
        *last = position;
        if !self.seen.insert((t, id.to_owned())) {
            return Err(failure("Duplicate control identities."));
        }
        if let Some(old) = old
            && same_source(old, source)
            && old.ord == position
        {
            return Ok(());
        }
        let metadata = (t == Table::Sessions).then(|| metadata_copy(row));
        let data = if let Some(m) = &metadata
            && let Some(c) = ceiling.filter(|c| *c > num(&m["revision"]))
        {
            let mut durable = m.clone();
            durable["revision"] = json!(c);
            felan_json::to_string(&durable)
        } else {
            felan_json::to_string(metadata.as_ref().unwrap_or(row))
        };
        let different = old.is_none_or(|r| r.data != data);
        if t == Table::Projections && !different && old.is_some_and(|r| r.ord == position) {
            return Ok(());
        }
        if different {
            let valid = metadata.as_ref().unwrap_or(row);
            if schema::parse_row(t.name(), valid).ok().as_ref() != Some(valid) {
                return Err(StoreError::new(
                    "invalid_state",
                    "Control state is invalid.",
                ));
            }
        }
        if old.is_none_or(|r| r.ord != position || r.data != data) {
            self.changes.upserts.push((
                t,
                ControlRow {
                    id: id.into(),
                    ord: position,
                    data: data.clone(),
                },
            ));
        }
        if t != Table::Projections {
            self.changed.insert((t, id.into()));
        }
        self.staged.push((
            t,
            id.into(),
            Cached {
                ord: position,
                data,
                source: source.map(Arc::downgrade),
            },
        ));
        Ok(())
    }

    fn project(&mut self, persisted: &Rows, id: &str, row: &Arc<Value>) -> Result<()> {
        if persisted
            .get(Table::Sessions, id)
            .is_some_and(|old| same_source(old, Some(row)))
        {
            return Ok(());
        }
        let mut last = 0;
        let mut keys = vec![];
        for r in row["projections"].as_array().into_iter().flatten() {
            let key = felan_json::to_string(&json!([id, r["key"]]));
            self.visit(
                persisted,
                Table::Projections,
                &key,
                &mut last,
                Source::Projection(r),
                None,
            )?;
            keys.push(key);
        }
        self.projection_edits.push((id.into(), keys));
        Ok(())
    }

    fn sweep_projections(&mut self, persisted: &Rows) {
        for (session, _) in &self.projection_edits {
            if let Some(old) = persisted.projection_keys.get(session) {
                for id in old {
                    if !self.seen.contains(&(Table::Projections, id.clone())) {
                        self.changes.deletes.push((Table::Projections, id.clone()));
                    }
                }
            }
        }
        for session in &self.removed_sessions {
            if let Some(old) = persisted.projection_keys.get(session) {
                self.changes
                    .deletes
                    .extend(old.iter().map(|id| (Table::Projections, id.clone())));
            }
        }
        self.changes.deletes.extend(
            persisted
                .orphan_projections
                .iter()
                .map(|id| (Table::Projections, id.clone())),
        );
    }
}

fn same_source(old: &Cached, source: Option<&Arc<Value>>) -> bool {
    source.is_some_and(|s| {
        old.source
            .as_ref()
            .is_some_and(|r| r.as_ptr() == Arc::as_ptr(s))
    })
}

impl Rows {
    fn get(&self, t: Table, id: &str) -> Option<&Cached> {
        self.tables.get(&t)?.get(id)
    }

    pub(crate) fn load(stored: &StoredControl) -> Result<Self> {
        let mut out = Self {
            initialized: true,
            ..Self::default()
        };
        for (t, rows) in &stored.rows {
            let table = out.tables.entry(*t).or_default();
            for r in rows {
                let id = if *t == Table::Projections {
                    let (owner, key) = projection_key(&r.id)
                        .ok_or_else(|| failure("Control state is invalid."))?;
                    let id = felan_json::to_string(&json!([owner, key]));
                    if let Some(session) = owner.as_str() {
                        if let Some(keys) = out.projection_keys.get_mut(session) {
                            keys.push(id.clone());
                        } else {
                            out.projection_keys.insert(session, vec![id.clone()]);
                        }
                    } else {
                        out.orphan_projections.push(id.clone());
                    }
                    id
                } else {
                    r.id.clone()
                };
                out.max_ord = out.max_ord.max(r.ord);
                table.insert(
                    &id,
                    Cached {
                        ord: r.ord,
                        data: r.data.clone(),
                        source: None,
                    },
                );
            }
        }
        Ok(out)
    }

    pub(crate) fn plan_full(
        &self,
        state: &ControlState,
        ceilings: &HashMap<String, i64>,
        protocol: &dyn Protocol,
    ) -> Result<Pending> {
        let mut pending = Pending::new(
            &state.namespace,
            &state.agent_dir,
            state.clock,
            self.max_ord,
        );
        for t in Table::ROWS {
            let mut last = 0;
            for row in state.table(t) {
                let id = string(&row["id"]);
                pending.visit(
                    self,
                    t,
                    id,
                    &mut last,
                    Source::Row(row),
                    ceilings.get(id).copied(),
                )?;
            }
        }
        let sessions: HashSet<_> = state.sessions.iter().map(|s| string(&s["id"])).collect();
        for row in &state.sessions {
            pending.project(self, string(&row["id"]), row)?;
        }
        for t in Table::ROWS {
            if let Some(table) = self.tables.get(&t) {
                for id in table.keys() {
                    if !pending.seen.contains(&(t, id.to_owned())) {
                        pending.changes.deletes.push((t, id.into()));
                    }
                }
            }
        }
        pending.removed_sessions.extend(
            self.projection_keys
                .keys()
                .filter(|id| !sessions.contains(id))
                .map(str::to_owned),
        );
        pending.sweep_projections(self);
        state.validate_refs(protocol, &pending.changed)?;
        Ok(pending)
    }

    pub(crate) fn plan(
        &self,
        draft: &Draft<'_>,
        now: i64,
        ceilings: &HashMap<String, i64>,
        protocol: &dyn Protocol,
    ) -> Result<Pending> {
        // At the safe integer limit the original can assign the same ordinal to two rows.
        if self.max_ord >= MAX_SAFE {
            let mut state = draft.snapshot();
            state.clock = now;
            return self.plan_full(&state, ceilings, protocol);
        }
        let mut pending = Pending::new(&draft.namespace, &draft.agent_dir, now, self.max_ord);
        for t in Table::ROWS {
            let Some(changes) = draft.undo.get(&t) else {
                continue;
            };
            let table = draft.table(t);
            let mut live: Vec<_> = changes
                .keys()
                .filter_map(|id| table.entry(id).map(|(pos, row)| (pos, id.as_str(), row)))
                .collect();
            live.sort_unstable_by_key(|(pos, _, _)| *pos);
            let mut last = 0;
            for (pos, id, row) in live {
                if let Some(previous) = table.preceding(pos).and_then(|id| self.get(t, id)) {
                    last = last.max(previous.ord);
                }
                pending.visit(
                    self,
                    t,
                    id,
                    &mut last,
                    Source::Row(row),
                    ceilings.get(id).copied(),
                )?;
            }
            if let Some(cache) = self.tables.get(&t) {
                let mut deleted: Vec<_> = changes
                    .keys()
                    .filter(|id| table.get(id).is_none())
                    .filter_map(|id| cache.entry(id).map(|(pos, _)| (pos, id)))
                    .collect();
                deleted.sort_unstable_by_key(|(pos, _)| *pos);
                pending
                    .changes
                    .deletes
                    .extend(deleted.into_iter().map(|(_, id)| (t, id.clone())));
            }
        }
        if let Some(changes) = draft.undo.get(&Table::Sessions) {
            let sessions = draft.table(Table::Sessions);
            let mut live = vec![];
            let mut removed = vec![];
            for id in changes.keys() {
                if let Some((pos, row)) = sessions.entry(id) {
                    if draft.projects(id) {
                        live.push((pos, id, row));
                    }
                } else if let Some((pos, _)) = self.projection_keys.entry(id) {
                    removed.push((pos, id));
                }
            }
            live.sort_unstable_by_key(|(pos, _, _)| *pos);
            for (_, id, row) in live {
                pending.project(self, id, row)?;
            }
            removed.sort_unstable_by_key(|(pos, _)| *pos);
            pending
                .removed_sessions
                .extend(removed.into_iter().map(|(_, id)| id.clone()));
        }
        pending.sweep_projections(self);
        draft.validate_refs(protocol, &pending.changed)?;
        Ok(pending)
    }

    pub(crate) fn apply(
        &mut self,
        db: &ControlDatabase,
        pending: Pending,
        ceilings: &mut HashMap<String, i64>,
    ) -> Result<()> {
        let changes = &pending.changes;
        if !self.initialized || !changes.upserts.is_empty() || !changes.deletes.is_empty() {
            db.write(changes)?;
        }
        self.accept(pending, ceilings);
        Ok(())
    }

    pub(crate) fn accept(&mut self, pending: Pending, ceilings: &mut HashMap<String, i64>) {
        self.initialized = true;
        for (t, id) in pending.changes.deletes {
            if t == Table::Sessions {
                ceilings.remove(&id);
            }
            if let Some(m) = self.tables.get_mut(&t) {
                m.remove(&id);
            }
        }
        for (t, id, row) in pending.staged {
            self.tables.entry(t).or_default().insert(&id, row);
        }
        for id in pending.removed_sessions {
            self.projection_keys.remove(&id);
        }
        for (id, keys) in pending.projection_edits {
            self.projection_keys.insert(&id, keys);
        }
        self.orphan_projections.clear();
        self.max_ord = pending.max_ord;
    }

    pub(crate) fn persist(
        &mut self,
        db: &ControlDatabase,
        state: &ControlState,
        ceilings: &mut HashMap<String, i64>,
        protocol: &dyn Protocol,
    ) -> Result<()> {
        self.apply(db, self.plan_full(state, ceilings, protocol)?, ceilings)
    }
}
pub(crate) fn assemble(stored: &StoredControl) -> Option<ControlState> {
    let mut projections: HashMap<String, Vec<Value>> = HashMap::new();
    for row in stored.rows.get(&Table::Projections)? {
        let (owner, _) = projection_key(&row.id)?;
        let record = felan_json::parse(&row.data).ok()?;
        if let Some(session) = owner.as_str() {
            projections.entry(session.into()).or_default().push(record);
        }
    }
    if !(0..=MAX_SAFE).contains(&stored.meta.clock)
        || stored.meta.namespace.is_empty()
        || stored.meta.namespace.len() > 128
    {
        return None;
    }
    let mut state = ControlState::empty(
        &stored.meta.namespace,
        &stored.meta.agent_dir,
        stored.meta.clock,
    );
    for t in Table::ROWS {
        for row in stored.rows.get(&t)? {
            let mut v = felan_json::parse(&row.data).ok()?;
            if t == Table::Sessions {
                v.as_object_mut()?.shift_remove("projections");
            }
            if schema::parse_row(t.name(), &v).ok()? != v {
                return None;
            }
            if t == Table::Sessions {
                let arr = projections
                    .get(string(&v["id"]))
                    .cloned()
                    .unwrap_or_default();
                if arr.len() > 256
                    || arr
                        .iter()
                        .any(|r| schema::parse_row("projections", r).ok().as_ref() != Some(r))
                {
                    return None;
                }
                v["projections"] = Value::Array(arr);
            }
            schema::check_json(&v, 2).ok()?;
            state.table_mut(t).push(Arc::new(v));
        }
    }
    Some(state)
}

// Array destructuring in the original also accepts strings and supplies undefined for absent keys.
fn projection_key(id: &str) -> Option<(Value, Value)> {
    match felan_json::parse(id).ok()? {
        Value::Array(a) => {
            let mut items = a.into_iter();
            Some((
                items.next().unwrap_or_default(),
                items.next().unwrap_or_default(),
            ))
        }
        Value::String(s) => {
            let mut c = s.chars().map(|c| Value::String(c.to_string()));
            Some((c.next().unwrap_or_default(), c.next().unwrap_or_default()))
        }
        _ => None,
    }
}
