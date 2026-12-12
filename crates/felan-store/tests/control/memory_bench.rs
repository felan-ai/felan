use super::{commit_bench::*, *};
use std::fs;

const TABLES: [Table; 6] = [
    Table::Sessions,
    Table::Projections,
    Table::Resources,
    Table::Requests,
    Table::Interactions,
    Table::Continuations,
];

fn live() -> i64 {
    std::env::var("FELAN_STORE_ALLOCATOR_BYTES")
        .expect("Run the test binary with the counting allocator probe")
        .parse()
        .unwrap()
}

fn metadata(row: &Value, agent: &Path, id: &str) -> Value {
    let mut row = felan_json::parse(string(&row["data"])).unwrap();
    row["id"] = json!(id);
    row["root"] = json!(id);
    row["cwd"] = json!(agent);
    row["piPath"] = json!(agent.join(format!("{id}.jsonl")));
    row["updatedAt"] = json!(NOW);
    row["activityAt"] = json!(NOW);
    row
}

fn replay(s: &mut ControlStore, agent: &Path, opened: &Value, id: &str) -> usize {
    let rows = opened["rows"].as_array().unwrap();
    let [first, project, projections @ .., reserve, last] = rows.as_slice() else {
        panic!("Missing attach commits in allocator fixture");
    };
    for row in [first, project, reserve, last] {
        assert_eq!(row["table_name"], "sessions");
        assert_eq!(row["operation"], "UPDATE");
        assert_eq!(row["id"], opened["session"]);
    }
    let mut first = metadata(first, agent, id);
    first.as_object_mut().unwrap().shift_remove("revision");
    s.update_session(id, first).unwrap();
    let values: Vec<_> = projections
        .iter()
        .map(|row| {
            assert_eq!(row["table_name"], "projections");
            assert_eq!(row["operation"], "INSERT");
            felan_json::parse(string(&row["data"])).unwrap()["value"].take()
        })
        .collect();
    s.project(id, &values, false).unwrap();
    s.advance_transient_revision(id).unwrap();
    let mut patch = metadata(last, agent, id);
    patch.as_object_mut().unwrap().shift_remove("revision");
    s.update_session(id, patch).unwrap();
    projections.len()
}

fn verify_replay(s: &ControlStore, agent: &Path, opened: &Value) {
    let id = string(&opened["session"]);
    let rows = opened["rows"].as_array().unwrap();
    let [_, _, projections @ .., _, last] = rows.as_slice() else {
        panic!("Missing attach commits in allocator fixture");
    };
    let stored = s.database().read().unwrap().unwrap();
    let session = stored.rows[&Table::Sessions]
        .iter()
        .find(|row| row.id == id)
        .unwrap();
    assert_eq!(
        felan_json::parse(&session.data).unwrap(),
        metadata(last, agent, id)
    );
    let controls = &stored.rows[&Table::Projections];
    let tail = &controls[controls.len() - projections.len()..];
    for (saved, captured) in tail.iter().zip(projections) {
        assert_eq!(saved.id, captured["id"].as_str().unwrap());
        let mut expected = felan_json::parse(string(&captured["data"])).unwrap();
        expected["updatedAt"] = json!(NOW);
        assert_eq!(felan_json::parse(&saved.data).unwrap(), expected);
    }
}

fn open_store(owner: &Arc<Owner>) -> ControlStore {
    ControlStore::open(
        owner.clone(),
        Arc::new(IdentityProtocol),
        StoreOptions {
            now: Arc::new(|| NOW),
            ..StoreOptions::default()
        },
    )
    .unwrap()
}

fn store_bytes(
    tables: &[Table],
    session: Option<&Value>,
    opened: Option<&Value>,
) -> (i64, usize, usize) {
    let (_dir, owner) = sandbox();
    let mut seed = seed_rows(owner.agent_dir(), 3000);
    seed.upserts.retain(|(table, _)| tables.contains(table));
    if let Some(session) = session {
        let id = string(&session["id"]);
        seed.upserts.push((
            Table::Sessions,
            ControlRow {
                id: id.into(),
                ord: seed.upserts.len() as i64 + 1,
                data: felan_json::to_string(&metadata(session, owner.agent_dir(), id)),
            },
        ));
    }
    let count = seed.upserts.len();
    let text = seed.upserts.iter().map(|(_, row)| row.data.len()).sum();
    open_store(&owner).database().write(&seed).unwrap();
    drop(seed);
    let mut store = open_store(&owner);
    store.recover(&[]).unwrap();
    if let Some(opened) = opened {
        replay(
            &mut store,
            owner.agent_dir(),
            opened,
            string(&opened["session"]),
        );
        verify_replay(&store, owner.agent_dir(), opened);
    }
    store.close();
    let with_store = live();
    drop(store);
    let without_store = live();
    (with_store - without_store, count, text)
}

fn replay_sweep(trace: &Value) {
    let (_dir, owner) = sandbox();
    let agent = owner.agent_dir();
    let initial = trace["initial"]["sessions"].as_array().unwrap();
    let opened = trace["opened"].as_array().unwrap();
    let plan: Vec<_> = trace["sizes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|size| match size.as_u64() {
            Some(300) => 0,
            Some(2048) => 1,
            Some(10240) => 2,
            _ => panic!("Unexpected sweep size {size}"),
        })
        .collect();
    let seed = ControlChanges {
        meta: ControlMeta {
            namespace: "b4".into(),
            agent_dir: agent.to_str().unwrap().into(),
            clock: NOW,
        },
        upserts: plan
            .iter()
            .enumerate()
            .map(|(i, &shape)| {
                let id = format!("memory-{i:03}");
                let data = felan_json::to_string(&metadata(&initial[shape], agent, &id));
                (
                    Table::Sessions,
                    ControlRow {
                        id,
                        ord: i as i64 + 1,
                        data,
                    },
                )
            })
            .collect(),
        deletes: vec![],
    };
    open_store(&owner).database().write(&seed).unwrap();
    drop(seed);
    let mut s = open_store(&owner);
    s.recover(&[]).unwrap();
    println!("incremental_sweep,opened,projections,live_bytes_added");
    let baseline = live();
    let mut projections = 0;
    for (i, &shape) in plan.iter().enumerate() {
        projections += replay(&mut s, agent, &opened[shape], &format!("memory-{i:03}"));
        if matches!(i + 1, 1 | 100 | 201 | 301 | 400) {
            let bytes = live() - baseline;
            println!("incremental_sweep,{},{projections},{bytes}", i + 1);
        }
    }
}

fn projection_values() {
    let (_dir, owner) = sandbox();
    let raw: Vec<_> = seed_rows(owner.agent_dir(), 3000)
        .upserts
        .into_iter()
        .filter_map(|(table, row)| (table == Table::Projections).then_some(row.data))
        .collect();
    let len = raw.len();
    let text: usize = raw.iter().map(String::len).sum();
    let baseline = live();
    let parsed: Vec<_> = raw
        .iter()
        .map(|row| felan_json::parse(row).unwrap())
        .collect();
    let trees = live() - baseline;
    drop(parsed);
    let compact: Vec<_> = raw
        .iter()
        .map(|row| row.as_str().into())
        .collect::<Vec<Box<str>>>();
    let boxed = live() - baseline;
    drop(compact);
    println!("projection_values,{len},{text},{trees},{boxed}");
}

#[test]
#[ignore = "manual release benchmark with the native allocator probe"]
fn control_store_live_bytes() {
    live();
    let baseline = live();
    let check = std::hint::black_box(Vec::<u8>::with_capacity(4096));
    assert_eq!(live() - baseline, check.capacity() as i64);
    drop(check);
    assert_eq!(live(), baseline);
    println!("table,rows,json_bytes,live_bytes");
    let (base, _, _) = store_bytes(&[], None, None);
    let (sessions, count, text) = store_bytes(&TABLES[..1], None, None);
    println!("base,0,0,{base}");
    println!("sessions,{count},{text},{}", sessions - base);
    for table in &TABLES[1..] {
        let (live, rows, json) = store_bytes(&[Table::Sessions, *table], None, None);
        println!(
            "{},{},{},{}",
            table.name(),
            rows - count,
            json - text,
            live - sessions
        );
    }
    let (total, rows, json) = store_bytes(&TABLES, None, None);
    println!("total,{rows},{json},{total}");
    projection_values();

    let trace = std::env::var_os("FELAN_STORE_OPEN_TRACE").unwrap();
    let trace = felan_json::parse(&fs::read_to_string(trace).unwrap()).unwrap();
    println!("opened_id,new_projection_rows,projection_json_bytes,store_delta_bytes");
    for opened in trace["opened"].as_array().unwrap() {
        let id = string(&opened["session"]);
        let session = trace["initial"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap();
        let (unopened, _, _) = store_bytes(&TABLES, Some(session), None);
        let (warm, _, _) = store_bytes(&TABLES, Some(session), Some(opened));
        let rows: Vec<_> = opened["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["table_name"] == "projections")
            .collect();
        let bytes: usize = rows.iter().map(|row| string(&row["data"]).len()).sum();
        println!("{id},{},{bytes},{}", rows.len(), warm - unopened);
    }
    replay_sweep(&trace);
}
