use super::{commit_bench::IdentityProtocol, reference_rows::ReferenceRows, *};
use crate::{
    indexed::{Draft, Indexed},
    rows::{Pending, Rows},
};
use indexmap::IndexSet;
use std::collections::HashMap;

trait EditRows {
    fn edit(&mut self, t: Table, id: &str) -> Result<&mut Value>;
    fn projections(&mut self, id: &str) -> Result<&mut Value>;
    fn insert(&mut self, t: Table, row: Value) -> Result<()>;
    fn remove(&mut self, t: Table, id: &str);
    fn prune(&mut self, touched: &mut IndexSet<String>, now: i64) -> Result<()>;
}

impl EditRows for Draft<'_> {
    fn edit(&mut self, t: Table, id: &str) -> Result<&mut Value> {
        self.edit(t, id)
    }
    fn projections(&mut self, id: &str) -> Result<&mut Value> {
        self.edit_projections(id)
    }
    fn insert(&mut self, t: Table, row: Value) -> Result<()> {
        self.insert(t, Arc::new(row))
    }
    fn remove(&mut self, t: Table, id: &str) {
        self.remove(t, id);
    }
    fn prune(&mut self, touched: &mut IndexSet<String>, now: i64) -> Result<()> {
        self.prune(touched, now)
    }
}

impl EditRows for ControlState {
    fn edit(&mut self, t: Table, id: &str) -> Result<&mut Value> {
        self.edit(t, id)
    }
    fn projections(&mut self, id: &str) -> Result<&mut Value> {
        Ok(&mut self.edit(Table::Sessions, id)?["projections"])
    }
    fn insert(&mut self, t: Table, row: Value) -> Result<()> {
        self.table_mut(t).push(Arc::new(row));
        Ok(())
    }
    fn remove(&mut self, t: Table, id: &str) {
        self.table_mut(t).retain(|v| v["id"] != id);
    }
    fn prune(&mut self, touched: &mut IndexSet<String>, now: i64) -> Result<()> {
        recovery::prune(self, touched, now);
        Ok(())
    }
}

struct Rng(u64);
impl Rng {
    fn draw(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

fn projection(n: u64, now: i64) -> Value {
    let id = format!("m{n}");
    json!({"key":format!("message:{id}"),"updatedAt":now,"value":{"type":"message","id":id,"entryId":id,"state":"observed"}})
}

fn session(id: &str, root: &str, parent: Option<&str>, now: i64) -> Value {
    let mut row = commit_bench::session_row(Path::new("/tmp/agent"), id, root, parent);
    row["activityAt"] = json!(now);
    row["projections"] = json!([]);
    row
}

fn interaction(id: &str, session: &str, root: &str, when: i64) -> Value {
    json!({"id":id,"scope":{"kind":"session","session":session,"root":root},"request":{"kind":"input","title":"Continue?"},"deferrable":true,"state":"waiting","createdAt":when})
}

fn resource(id: &str, sid: &str, root: &str, when: i64) -> Value {
    json!({"id":id,"session":sid,"root":root,"kind":"foreground","state":"exited","updatedAt":when})
}

fn apply(rows: &mut dyn EditRows, step: usize, draw: [u64; 4], now: i64) -> Result<()> {
    use Table::{Continuations, Interactions, Requests, Resources, Sessions};
    let [kind, slot, n, other] = draw;
    let child = ["a", "b", "x"][slot as usize];
    let root = if child == "x" { "q" } else { "r" };
    let i = format!("ask-{slot}");
    let rid = format!("resource-{slot}");
    let cid = format!("continue-{slot}");
    let req = format!("01a3185c-5000-7000-8000-{slot:012}");
    if step < 5 {
        let (id, root, parent) = [
            ("r", "r", None),
            ("q", "q", None),
            ("a", "r", Some("r")),
            ("b", "r", Some("a")),
            ("x", "q", Some("q")),
        ][step];
        return rows.insert(Sessions, session(id, root, parent, now));
    }
    match kind {
        0 => rows.edit(Sessions, child)?["title"] = json!(format!("title-{n}")),
        1 => {
            let records = rows.projections(child)?.as_array_mut().unwrap();
            for k in 0..=other {
                let record = projection((n + k) % 17, now);
                records.retain(|old| old["key"] != record["key"]);
                records.push(record);
            }
        }
        2 => rows
            .projections(child)?
            .as_array_mut()
            .unwrap()
            .retain(|v| v["key"] != format!("message:m{n}")),
        3 => {
            rows.remove(Resources, &rid);
            rows.insert(Resources, resource(&rid, child, root, now))?;
        }
        4 => {
            rows.remove(Requests, &req);
            rows.insert(Requests, json!({"id":req,"principal":"owner","session":child,"op":"prompt","admittedAt":now,"retainUntil":now+RETENTION_MS,"identity":{"sha256":"a".repeat(64),"bytes":1},"phase":"intent"}))?;
        }
        5 => {
            let r = rows.edit(Requests, &req)?;
            r["phase"] = json!("terminal");
            r["response"] = json!({"v":1,"re":req,"outcome":"rejected","error":{"code":"busy","message":"Busy","retryable":true}});
        }
        6 => {
            rows.remove(Interactions, &i);
            rows.insert(Interactions, interaction(&i, child, root, now))?;
        }
        7 => {
            let interaction = rows.edit(Interactions, &i)?;
            interaction["state"] = json!("answered");
            interaction["resolvedAt"] = json!(now);
            interaction["responder"] = json!("owner");
            interaction["result"] = json!({"kind":"input","text":"yes"});
            rows.remove(Continuations, &cid);
            rows.insert(Continuations, json!({"id":cid,"interaction":i,"session":child,"phase":"ready","createdAt":now,"updatedAt":now}))?;
        }
        8 => {
            let c = rows.edit(Continuations, &cid)?;
            c["phase"] = json!("completed");
            c["updatedAt"] = json!(now);
        }
        9 => rows.remove(Interactions, &i),
        10 => rows.edit(Sessions, child)?["parent"] = json!(if n % 2 == 0 { "q" } else { child }),
        11 => rows.edit(Sessions, child)?["title"] = json!(42),
        12 => rows.remove(Sessions, if n % 2 == 0 { root } else { child }),
        13 => {
            for id in if root == "r" {
                &(["r", "a", "b"])[..]
            } else {
                &(["q", "x"])[..]
            } {
                let s = rows.edit(Sessions, id)?;
                s["state"] = json!("closed");
                s["residency"] = json!("evicted");
                s["deletedAt"] = json!(now);
                *rows.projections(id)? = json!([]);
            }
        }
        14 => {
            let mut touched = IndexSet::new();
            rows.prune(&mut touched, now)?;
            for id in touched {
                let row = rows.edit(Sessions, &id)?;
                row["revision"] = json!(num(&row["revision"]) + 1);
                row["updatedAt"] = json!(now);
            }
        }
        15 => {
            for index in 0..3 {
                rows.remove(Requests, &format!("01a3185c-5000-7000-8000-{index:012}"));
                rows.remove(Continuations, &format!("continue-{index}"));
                rows.remove(Resources, &format!("resource-{index}"));
                rows.remove(Interactions, &format!("ask-{index}"));
            }
            for id in ["r", "a", "b"] {
                rows.remove(Sessions, id);
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn writes(changes: &ControlChanges) -> (String, &[(Table, String)]) {
    let serialized = felan_json::to_string(&json!([
        changes.meta.namespace,
        changes.meta.agent_dir,
        changes.meta.clock,
        changes
            .upserts
            .iter()
            .map(|(table, row)| (table.name(), row))
            .collect::<Vec<_>>(),
    ]));
    (serialized, &changes.deletes)
}

#[test]
fn indexed_commits_match_full_persist() {
    const SEQUENCES: usize = 3000;
    const STEPS: usize = 24;
    let mut passed = 0;
    let mut refused = 0;
    for seed in 1..=SEQUENCES {
        let mut rng = Rng((seed as u64).wrapping_mul(0x9e3779b97f4a7c15));
        let mut clock = NOW;
        let mut full = ReferenceRows::default();
        let mut fast = Rows::default();
        let mut old = ControlState::empty("ns", "/tmp/agent", clock);
        let mut indexed = Indexed::new(old.clone());
        let mut old_ceilings = HashMap::new();
        let mut new_ceilings = HashMap::new();
        for step in 0..STEPS {
            let draw = if step == 5 {
                [0, 0, 0, 0]
            } else {
                [rng.draw(16), rng.draw(3), rng.draw(17), rng.draw(5)]
            };
            clock += if step > 5 && rng.draw(8) == 0 {
                RETENTION_MS + 1
            } else {
                1
            };
            if step == 5 {
                old_ceilings.insert("a".into(), 1024);
                new_ceilings.insert("a".into(), 1024);
            }
            if step == 6 {
                indexed.edit_revision("a", 2).unwrap();
                old.edit(Table::Sessions, "a").unwrap()["revision"] = json!(2);
            }
            let mut expected = old.clone();
            expected.clock = clock;
            let reference = apply(&mut expected, step, draw, clock)
                .and_then(|()| full.persist(&expected, &mut old_ceilings, &IdentityProtocol));
            let mut draft = Draft::new(&mut indexed);
            let actual: Result<Pending> = apply(&mut draft, step, draw, clock)
                .and_then(|()| fast.plan(&draft, clock, &new_ceilings, &IdentityProtocol));
            match (reference, actual) {
                (Ok(reference), Ok(actual)) => {
                    assert_eq!(
                        writes(&reference),
                        writes(&actual.changes),
                        "seed {seed} step {step} {draw:?}"
                    );
                    fast.accept(actual, &mut new_ceilings);
                    draft.finish(clock);
                    old = expected;
                    passed += 1;
                }
                (Err(reference), Err(actual)) => {
                    assert_eq!(
                        (reference.code, reference.message),
                        (actual.code, actual.message),
                        "seed {seed} step {step} {draw:?}"
                    );
                    drop(draft);
                    refused += 1;
                }
                (reference, actual) => panic!(
                    "seed {seed} step {step} {draw:?}: reference {:?}, indexed {:?}",
                    reference.err(),
                    actual.err()
                ),
            }
            assert_eq!(
                new_ceilings, old_ceilings,
                "seed {seed} step {step} {draw:?}"
            );
            assert_eq!(
                felan_json::serialize(&indexed.snapshot()).unwrap(),
                felan_json::serialize(&old).unwrap(),
                "seed {seed} step {step} {draw:?}"
            );
        }
    }
    println!(
        "{SEQUENCES} sequences, {} commit attempts, {passed} matching writes and {refused} matching refusals",
        SEQUENCES * STEPS
    );
}
