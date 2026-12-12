use crate::{store::metadata_copy, *};
use indexmap::IndexMap;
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
pub(super) struct ReferenceRows {
    tables: HashMap<Table, IndexMap<String, Cached>>,
    projection_keys: IndexMap<String, Vec<String>>,
    orphan_projections: Vec<String>,
    max_ord: i64,
}
impl ReferenceRows {
    pub(super) fn persist(
        &mut self,
        state: &ControlState,
        ceilings: &mut HashMap<String, i64>,
        protocol: &dyn Protocol,
    ) -> Result<ControlChanges> {
        let mut changes = ControlChanges {
            meta: ControlMeta {
                namespace: state.namespace.clone(),
                agent_dir: state.agent_dir.clone(),
                clock: state.clock,
            },
            deletes: vec![],
            upserts: vec![],
        };
        let mut max_ord = self.max_ord;
        let mut staged = vec![];
        let mut changed = HashSet::new();
        let mut seen = HashSet::new();
        let mut visit = |t: Table,
                         id: String,
                         last: &mut i64,
                         row: &Value,
                         source: Option<&Arc<Value>>|
         -> Result<()> {
            let old = self.tables.get(&t).and_then(|m| m.get(&id));
            let position = old.filter(|r| r.ord > *last).map_or_else(
                || {
                    max_ord = ((max_ord as f64) + 1.) as i64;
                    max_ord
                },
                |r| r.ord,
            );
            *last = position;
            if !seen.insert((t, id.clone())) {
                return Err(failure("Duplicate control identities."));
            }
            if let Some(old) = old
                && source.is_some_and(|s| {
                    old.source
                        .as_ref()
                        .is_some_and(|r| r.ptr_eq(&Arc::downgrade(s)))
                })
                && old.ord == position
            {
                return Ok(());
            }
            let data = if t == Table::Sessions {
                let mut m = metadata_copy(row);
                if let Some(c) = ceilings.get(&id)
                    && *c > num(&m["revision"])
                {
                    m["revision"] = json!(c);
                }
                felan_json::to_string(&m)
            } else {
                felan_json::to_string(row)
            };
            let different = old.is_none_or(|r| r.data != data);
            if t == Table::Projections && !different && old.is_some_and(|r| r.ord == position) {
                return Ok(());
            }
            if different {
                let valid = if t == Table::Sessions {
                    metadata_copy(row)
                } else {
                    row.clone()
                };
                if schema::parse_row(t.name(), &valid).ok().as_ref() != Some(&valid) {
                    return Err(StoreError::new(
                        "invalid_state",
                        "Control state is invalid.",
                    ));
                }
            }
            if old.is_none_or(|r| r.ord != position || r.data != data) {
                changes.upserts.push((
                    t,
                    ControlRow {
                        id: id.clone(),
                        ord: position,
                        data: data.clone(),
                    },
                ));
            }
            if t != Table::Projections {
                changed.insert((t, id.clone()));
            }
            staged.push((
                t,
                id,
                Cached {
                    ord: position,
                    data,
                    source: source.map(Arc::downgrade),
                },
            ));
            Ok(())
        };
        for t in Table::ROWS {
            let mut last = 0;
            for row in state.table(t) {
                visit(t, string(&row["id"]).into(), &mut last, row, Some(row))?;
            }
        }
        let mut projection_edits = Vec::new();
        let sessions: HashSet<_> = state.sessions.iter().map(|s| string(&s["id"])).collect();
        for s in &state.sessions {
            let id = string(&s["id"]);
            if self
                .tables
                .get(&Table::Sessions)
                .and_then(|m| m.get(id))
                .and_then(|row| row.source.as_ref())
                .is_some_and(|source| source.ptr_eq(&Arc::downgrade(s)))
            {
                continue;
            }
            let mut last = 0;
            let mut keys = vec![];
            for r in s["projections"].as_array().into_iter().flatten() {
                let key = felan_json::to_string(&json!([id, r["key"]]));
                visit(Table::Projections, key.clone(), &mut last, r, None)?;
                keys.push(key);
            }
            projection_edits.push((id.to_owned(), keys));
        }
        for t in Table::ROWS {
            if let Some(table) = self.tables.get(&t) {
                for id in table.keys() {
                    if !seen.contains(&(t, id.clone())) {
                        changes.deletes.push((t, id.clone()));
                    }
                }
            }
        }
        for (session, _) in &projection_edits {
            if let Some(old) = self.projection_keys.get(session) {
                for id in old {
                    if !seen.contains(&(Table::Projections, id.clone())) {
                        changes.deletes.push((Table::Projections, id.clone()));
                    }
                }
            }
        }
        for (session, old) in &self.projection_keys {
            if !sessions.contains(session.as_str()) {
                changes
                    .deletes
                    .extend(old.iter().map(|id| (Table::Projections, id.clone())));
            }
        }
        changes.deletes.extend(
            self.orphan_projections
                .iter()
                .map(|id| (Table::Projections, id.clone())),
        );
        state.validate_refs(protocol, &changed)?;
        for (t, id) in &changes.deletes {
            if let Some(m) = self.tables.get_mut(t) {
                m.shift_remove(id);
            }
        }
        for (t, id, r) in staged {
            self.tables.entry(t).or_default().insert(id, r);
        }
        self.projection_keys
            .retain(|id, _| sessions.contains(id.as_str()));
        self.projection_keys.extend(projection_edits);
        self.orphan_projections.clear();
        self.max_ord = max_ord;
        ceilings.retain(|id, _| state.get(Table::Sessions, id).is_some());
        Ok(changes)
    }
}
