use crate::{ordered::Ordered, store::not_found, *};
use indexmap::IndexSet;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ops::Deref,
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Link {
    Parent,
    Root,
    Path,
    Session,
    Interaction,
    InteractionRoot,
    ResourceRoot,
    ExitedRoot,
}

fn links(t: Table, r: &Value) -> [(Link, Option<&str>); 3] {
    use Link::*;
    use Table::{Continuations, Interactions, Requests, Resources, Sessions};
    match t {
        Sessions => [
            (Parent, r["parent"].as_str()),
            (Root, r["root"].as_str()),
            (Path, r["piPath"].as_str()),
        ],
        Requests => [
            (Session, r["session"].as_str()),
            (Session, None),
            (Session, None),
        ],
        Interactions => [
            (Session, r["scope"]["session"].as_str()),
            (InteractionRoot, r["scope"]["root"].as_str()),
            (Session, None),
        ],
        Continuations => [
            (Session, r["session"].as_str()),
            (Interaction, r["interaction"].as_str()),
            (Session, None),
        ],
        Resources => [
            (Session, r["session"].as_str()),
            (ResourceRoot, r["root"].as_str()),
            (
                ExitedRoot,
                if r["state"] == "exited" {
                    r["root"].as_str()
                } else {
                    None
                },
            ),
        ],
        Table::Projections => unreachable!("projections belong to sessions"),
    }
}

fn deadline(t: Table, r: &Value) -> Option<i64> {
    let at = |key| r.get(key).map(|v| num(v) + RETENTION_MS);
    match t {
        Table::Requests if r["phase"] == "terminal" => Some(num(&r["retainUntil"])),
        Table::Continuations
            if !matches!(
                string(&r["phase"]),
                "ready" | "dispatch_intent" | "indeterminate"
            ) =>
        {
            at("updatedAt")
        }
        Table::Interactions => at("resolvedAt"),
        Table::Resources if r["state"] == "exited" => at("updatedAt"),
        Table::Sessions => at("deletedAt"),
        _ => None,
    }
}

fn projection_deadline(row: &Value) -> Option<i64> {
    row["projections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["value"]["type"] != "queue")
        .map(|v| num(&v["updatedAt"]) + RETENTION_MS)
        .min()
}

type Targets = HashMap<String, BTreeSet<(u64, Table, String)>>;

pub(crate) struct Indexed {
    pub(crate) namespace: String,
    pub(crate) agent_dir: String,
    pub(crate) clock: i64,
    tables: HashMap<Table, Ordered<Arc<Value>>>,
    links: HashMap<Link, Targets>,
    expiry: HashMap<Table, BTreeSet<(i64, String)>>,
    projected_expiry: HashMap<String, i64>,
    overflow: HashSet<String>,
}

impl Indexed {
    pub(crate) fn new(state: ControlState) -> Self {
        let ControlState {
            namespace,
            agent_dir,
            clock,
            sessions,
            requests,
            interactions,
            continuations,
            resources,
            ..
        } = state;
        let mut this = Self {
            namespace,
            agent_dir,
            clock,
            tables: HashMap::new(),
            links: HashMap::new(),
            expiry: HashMap::new(),
            projected_expiry: HashMap::new(),
            overflow: HashSet::new(),
        };
        for (t, rows) in Table::ROWS.into_iter().zip([
            sessions,
            requests,
            interactions,
            continuations,
            resources,
        ]) {
            this.tables.insert(t, Ordered::default());
            for row in rows {
                let id = string(&row["id"]);
                let table = this.tables.get_mut(&t).expect("control table");
                table.insert(id, row.clone());
                let position = table.entry(id).expect("inserted row").0;
                this.reindex(t, id, None, Some((position, &row)), t == Table::Sessions);
            }
        }
        this
    }

    pub(crate) fn snapshot(&self) -> ControlState {
        let mut state = ControlState::empty(&self.namespace, &self.agent_dir, self.clock);
        for t in Table::ROWS {
            state.table_mut(t).extend(self.table(t).values().cloned());
        }
        state
    }

    pub(crate) fn table(&self, t: Table) -> &Ordered<Arc<Value>> {
        &self.tables[&t]
    }

    fn table_mut(&mut self, t: Table) -> &mut Ordered<Arc<Value>> {
        self.tables.get_mut(&t).expect("control table")
    }

    pub(crate) fn get(&self, t: Table, id: &str) -> Option<&Value> {
        self.table(t).get(id).map(Arc::as_ref)
    }

    pub(crate) fn find(&self, t: Table, id: &str) -> Result<&Value> {
        self.get(t, id).ok_or_else(|| not_found(t))
    }

    pub(crate) fn edit_revision(&mut self, id: &str, revision: i64) -> Result<()> {
        let row = self
            .table_mut(Table::Sessions)
            .get_mut(id)
            .ok_or_else(|| not_found(Table::Sessions))?;
        Arc::make_mut(row)["revision"] = json!(revision);
        Ok(())
    }

    pub(crate) fn linked(
        &self,
        link: Link,
        target: &str,
    ) -> impl DoubleEndedIterator<Item = (Table, &str)> {
        self.links
            .get(&link)
            .and_then(|map| map.get(target))
            .into_iter()
            .flatten()
            .map(|(_, t, id)| (*t, id.as_str()))
    }

    pub(crate) fn tree(&self, id: &str) -> Vec<String> {
        if self.get(Table::Sessions, id).is_none() {
            return vec![];
        }
        let mut tree = vec![id.to_owned()];
        let mut index = 0;
        while index < tree.len() {
            let children: Vec<_> = self
                .linked(Link::Parent, &tree[index])
                .map(|(_, id)| id.to_owned())
                .collect();
            tree.extend(children);
            index += 1;
        }
        tree
    }

    fn reindex(
        &mut self,
        t: Table,
        id: &str,
        old: Option<(u64, &Value)>,
        new: Option<(u64, &Value)>,
        projections_changed: bool,
    ) {
        let old_links = old.map(|(pos, row)| (pos, links(t, row)));
        let new_links = new.map(|(pos, row)| (pos, links(t, row)));
        for (add, entry) in [(false, old_links), (true, new_links)] {
            if old_links == new_links {
                break;
            }
            let Some((pos, keys)) = entry else { continue };
            for (link, key) in keys {
                let Some(key) = key else { continue };
                let map = self.links.entry(link).or_default();
                let count = if add {
                    let set = map.entry(key.to_owned()).or_default();
                    set.insert((pos, t, id.to_owned()));
                    set.len()
                } else if let Some(set) = map.get_mut(key) {
                    set.remove(&(pos, t, id.to_owned()));
                    let count = set.len();
                    if count == 0 {
                        map.remove(key);
                    }
                    count
                } else {
                    0
                };
                if link == Link::ExitedRoot {
                    if count > 1000 {
                        self.overflow.insert(key.to_owned());
                    } else {
                        self.overflow.remove(key);
                    }
                }
            }
        }
        let old_projection = if t == Table::Sessions {
            self.projected_expiry.get(id).copied()
        } else {
            None
        };
        let new_projection = if t == Table::Sessions && (projections_changed || new.is_none()) {
            let deadline = new.and_then(|(_, row)| projection_deadline(row));
            if old_projection != deadline {
                if let Some(deadline) = deadline {
                    self.projected_expiry.insert(id.to_owned(), deadline);
                } else {
                    self.projected_expiry.remove(id);
                }
            }
            deadline
        } else {
            old_projection
        };
        let old = old
            .and_then(|(_, row)| deadline(t, row))
            .into_iter()
            .chain(old_projection)
            .min();
        let new = new
            .and_then(|(_, row)| deadline(t, row))
            .into_iter()
            .chain(new_projection)
            .min();
        if old != new {
            let expiry = self.expiry.entry(t).or_default();
            if let Some(at) = old {
                expiry.remove(&(at, id.to_owned()));
            }
            if let Some(at) = new {
                expiry.insert((at, id.to_owned()));
            }
        }
    }

    pub(crate) fn due(&self, t: Table, now: i64) -> impl Iterator<Item = &str> {
        self.expiry
            .get(&t)
            .into_iter()
            .flatten()
            .take_while(move |(at, _)| *at < now)
            .map(|(_, id)| id.as_str())
    }
}

pub(crate) type Undo = HashMap<Table, BTreeMap<String, Option<(u64, Arc<Value>)>>>;

// Only the primary rows change during a draft. The secondary indexes describe the last committed state.
pub(crate) struct Draft<'a> {
    state: &'a mut Indexed,
    pub(crate) undo: Undo,
    projections: HashSet<String>,
}

impl<'a> Draft<'a> {
    pub(crate) fn new(state: &'a mut Indexed) -> Self {
        Self {
            state,
            undo: HashMap::new(),
            projections: HashSet::new(),
        }
    }

    fn save(&mut self, t: Table, id: &str) {
        let undo = self.undo.entry(t).or_default();
        if !undo.contains_key(id) {
            undo.insert(
                id.to_owned(),
                self.state.table(t).entry(id).map(|(p, r)| (p, r.clone())),
            );
        }
    }

    pub(crate) fn edit(&mut self, t: Table, id: &str) -> Result<&mut Value> {
        self.save(t, id);
        self.state
            .table_mut(t)
            .get_mut(id)
            .map(Arc::make_mut)
            .ok_or_else(|| not_found(t))
    }

    pub(crate) fn replace(&mut self, t: Table, id: &str, row: Value) -> Result<()> {
        self.save(t, id);
        let current = self
            .state
            .table_mut(t)
            .get_mut(id)
            .ok_or_else(|| not_found(t))?;
        *current = Arc::new(row);
        Ok(())
    }

    pub(crate) fn edit_projections(&mut self, id: &str) -> Result<&mut Value> {
        self.projections.insert(id.to_owned());
        Ok(&mut self.edit(Table::Sessions, id)?["projections"])
    }

    pub(crate) fn projects(&self, id: &str) -> bool {
        self.projections.contains(id)
    }

    pub(crate) fn remove(&mut self, t: Table, id: &str) {
        self.save(t, id);
        self.state.table_mut(t).remove(id);
    }

    pub(crate) fn insert(&mut self, t: Table, row: Arc<Value>) -> Result<()> {
        let id = string(&row["id"]);
        if self.get(t, id).is_some() {
            return Err(failure("Duplicate control identities."));
        }
        self.save(t, id);
        if t == Table::Sessions {
            self.projections.insert(id.to_owned());
        }
        self.state.table_mut(t).insert(id, row.clone());
        Ok(())
    }

    pub(crate) fn activity(&mut self, id: &str, at: i64) {
        let mut visited = HashSet::new();
        let mut id = id.to_owned();
        while visited.insert(id.clone()) {
            let Some(row) = self.get(Table::Sessions, &id) else {
                break;
            };
            let parent = row["parent"].as_str().map(str::to_owned);
            if num(&row["activityAt"]) < at
                && let Ok(row) = self.edit(Table::Sessions, &id)
            {
                row["activityAt"] = json!(at);
            }
            let Some(parent) = parent else { break };
            id = parent;
        }
    }

    pub(crate) fn finish(mut self, now: i64) {
        for (t, changes) in std::mem::take(&mut self.undo) {
            for (id, old) in changes {
                let new = self
                    .state
                    .table(t)
                    .entry(&id)
                    .map(|(pos, row)| (pos, row.clone()));
                self.state.reindex(
                    t,
                    &id,
                    old.as_ref().map(|(p, r)| (*p, r.as_ref())),
                    new.as_ref().map(|(p, r)| (*p, r.as_ref())),
                    t == Table::Sessions && self.projects(&id),
                );
            }
        }
        self.state.clock = now;
    }

    pub(crate) fn prune(&mut self, touched: &mut IndexSet<String>, now: i64) -> Result<()> {
        use Table::{Continuations, Interactions, Requests, Resources, Sessions};
        for t in [Requests, Continuations] {
            let due: Vec<_> = self.due(t, now).map(str::to_owned).collect();
            for id in due {
                self.remove(t, &id);
            }
        }
        let mut due: Vec<_> = self.due(Interactions, now).map(str::to_owned).collect();
        due.sort_unstable_by_key(|id| self.table(Interactions).entry(id).map(|(pos, _)| pos));
        for id in due {
            if self
                .linked(Link::Interaction, &id)
                .any(|(t, k)| self.get(t, k).is_some())
            {
                continue;
            }
            if let Some(session) = self.find(Interactions, &id)?["scope"]["session"].as_str() {
                touched.insert(session.to_owned());
            }
            self.remove(Interactions, &id);
        }
        let mut resources: HashSet<_> = self.due(Resources, now).map(str::to_owned).collect();
        for root in &self.overflow {
            let mut candidates: Vec<_> = self
                .linked(Link::ExitedRoot, root)
                .rev()
                .filter_map(|(_, id)| self.get(Resources, id))
                .filter(|r| num(&r["updatedAt"]) + RETENTION_MS >= now)
                .collect();
            candidates.sort_by_key(|r| std::cmp::Reverse(num(&r["updatedAt"])));
            resources.extend(
                candidates
                    .into_iter()
                    .skip(1000)
                    .map(|r| string(&r["id"]).to_owned()),
            );
        }
        let mut resources: Vec<_> = resources.into_iter().collect();
        resources.sort_unstable_by_key(|id| self.table(Resources).entry(id).map(|(pos, _)| pos));
        for id in resources {
            touched.insert(string(&self.find(Resources, &id)?["session"]).to_owned());
            self.remove(Resources, &id);
        }
        let mut due: Vec<_> = self.due(Sessions, now).map(str::to_owned).collect();
        due.sort_unstable_by_key(|id| self.table(Sessions).entry(id).map(|(pos, _)| pos));
        let drop: Vec<_> = due
            .iter()
            .filter(|id| {
                self.get(Sessions, id)
                    .and_then(|r| r.get("deletedAt"))
                    .is_some_and(|v| num(v) + RETENTION_MS < now)
                    && ![Link::Session, Link::Parent, Link::Root, Link::ResourceRoot]
                        .into_iter()
                        .any(|link| {
                            self.linked(link, id).any(|(t, k)| {
                                (t != Sessions || k != *id) && self.get(t, k).is_some()
                            })
                        })
            })
            .cloned()
            .collect();
        for id in drop {
            self.remove(Sessions, &id);
            touched.shift_remove(&id);
        }
        for id in due {
            let keep = |v: &Value| {
                num(&v["updatedAt"]) + RETENTION_MS >= now || v["value"]["type"] == "queue"
            };
            if self
                .get(Sessions, &id)
                .and_then(|r| r["projections"].as_array())
                .is_some_and(|a| a.iter().any(|r| !keep(r)))
            {
                if let Some(a) = self.edit_projections(&id)?.as_array_mut() {
                    a.retain(keep);
                }
                touched.insert(id);
            }
        }
        Ok(())
    }
}

impl Deref for Draft<'_> {
    type Target = Indexed;

    fn deref(&self) -> &Self::Target {
        self.state
    }
}

impl Drop for Draft<'_> {
    fn drop(&mut self) {
        for (t, changed) in std::mem::take(&mut self.undo) {
            let table = self.state.table_mut(t);
            for (id, old) in changed {
                table.remove(&id);
                if let Some((position, row)) = old {
                    table.place(&id, position, row);
                }
            }
        }
    }
}
