use super::*;
use std::{hint::black_box, time::Instant};

pub(super) struct IdentityProtocol;
impl Protocol for IdentityProtocol {
    fn client_envelope(&self, value: &Value) -> Result<Value> {
        Ok(value.clone())
    }
    fn response(&self, _: &str, value: &Value) -> Result<Value> {
        Ok(value.clone())
    }
    fn interaction(&self, value: &Value) -> Result<Value> {
        Ok(value.clone())
    }
    fn interaction_answer(&self, _: &Value, value: &Value) -> Result<Value> {
        Ok(value.clone())
    }
}

pub(super) fn session_row(agent: &Path, id: &str, root: &str, parent: Option<&str>) -> Value {
    let mut row = json!({"id":id,"root":root,"cwd":"/tmp","piPath":agent.join(format!("{id}.jsonl")),
        "state":"open","residency":"warm","run":{"state":"idle"},
        "policy":{"effective":"host-default","generation":0},"title":"","revision":1,
        "updatedAt":NOW,"activityAt":NOW});
    if let Some(parent) = parent {
        row["parent"] = json!(parent);
    }
    row
}

fn uuid(n: usize) -> String {
    format!("01a3185c-5000-7000-8000-{n:012}")
}
fn request(n: usize, op: &str, session: &str, params: Value) -> Value {
    json!({"v":1,"id":uuid(n),"op":op,"session":session,"params":params})
}
fn message(n: usize) -> Value {
    json!({"type":"message","id":format!("m{n}"),"state":"observed","entryId":format!("e{n}")})
}
pub(super) fn seed_rows(agent: &Path, size: usize) -> ControlChanges {
    let roots = size / 3;
    let mut changes = ControlChanges {
        meta: ControlMeta {
            namespace: "b4".into(),
            agent_dir: agent.to_str().unwrap().into(),
            clock: NOW,
        },
        upserts: vec![],
        deletes: vec![],
    };
    let mut push = |t, id: String, data: Value| {
        changes.upserts.push((
            t,
            ControlRow {
                id,
                ord: changes.upserts.len() as i64 + 1,
                data: felan_json::to_string(&data),
            },
        ));
    };
    for i in 0..size {
        let id = format!("s{i}");
        let root = format!("s{}", i % roots);
        push(
            Table::Sessions,
            id.clone(),
            session_row(agent, &id, &root, (i >= roots).then_some(root.as_str())),
        );
    }
    for i in 0..size {
        let count = if size == 30 {
            12
        } else if i < 100 {
            250
        } else if i < 1400 {
            4
        } else {
            3
        };
        let id = format!("s{i}");
        for n in 0..count {
            let key = format!("message:m{n}");
            push(
                Table::Projections,
                felan_json::to_string(&json!([id, key])),
                json!({"key":key,"updatedAt":NOW,"value":message(n)}),
            );
        }
    }
    for i in 0..(size * 1300 / 3000) {
        let id = format!("resource-{i}");
        push(
            Table::Resources,
            id.clone(),
            json!({"id":id,"session":format!("s{}",i%size),"root":format!("s{}",i%roots),"kind":"foreground","state":"exited","updatedAt":NOW}),
        );
    }
    for i in 0..(size * 500 / 3000) {
        let id = uuid(i);
        push(
            Table::Requests,
            id.clone(),
            json!({"id":id,"principal":"owner","session":"s0","op":"prompt","admittedAt":NOW,"retainUntil":NOW+RETENTION_MS,"identity":{"sha256":"a".repeat(64),"bytes":1},"phase":"terminal","response":{"v":1,"re":id,"outcome":"rejected","error":{"code":"busy","message":"Busy","retryable":true}}}),
        );
    }
    for i in 0..(size * 20 / 3000) {
        let id = format!("ask-{i}");
        push(
            Table::Interactions,
            id.clone(),
            json!({"id":id,"scope":{"kind":"session","session":"s0","root":"s0"},"request":{"kind":"input","title":"Continue?"},"deferrable":true,"state":"waiting","createdAt":NOW}),
        );
    }
    changes
}

fn measure<T>(size: usize, name: &str, mut run: impl FnMut(usize) -> (Instant, T)) {
    let mut times = Vec::new();
    for i in 0..140 {
        let (start, value) = run(i);
        let end = start.elapsed().as_nanos();
        black_box(value);
        if i >= 20 {
            times.push(end);
        }
    }
    times.sort_unstable();
    println!(
        "{size},{name},{},{:.3},{:.3}",
        times.len(),
        (times[59] + times[60]) as f64 / 2000.,
        times[118] as f64 / 1000.
    );
}

#[test]
#[ignore = "manual release benchmark"]
fn control_commit_benchmark() {
    println!("sessions,operation,samples,median_us,p99_us");
    for size in [30, 3000] {
        let (_dir, owner) = sandbox();
        let open = || {
            ControlStore::open(
                owner.clone(),
                Arc::new(IdentityProtocol),
                StoreOptions {
                    now: Arc::new(|| NOW),
                    ..StoreOptions::default()
                },
            )
            .unwrap()
        };
        let mut s = open();
        s.database()
            .write(&seed_rows(owner.agent_dir(), size))
            .unwrap();
        s.close();
        let mut s = open();
        s.recover(&[]).unwrap();
        let target = format!("s{}", size - 1);
        measure(size, "update_session", |i| {
            (
                Instant::now(),
                s.update_session(&target, json!({"title":i.to_string()}))
                    .unwrap(),
            )
        });
        s.advance_transient_revision(&target).unwrap();
        measure(size, "advance_under", |_| {
            (
                Instant::now(),
                s.advance_transient_revision(&target).unwrap(),
            )
        });
        measure(size, "advance_over", |_| {
            let rev = num(&s.session_metadata(&target).unwrap()["revision"]);
            s.update_session(&target, json!({"revision":rev+4096}))
                .unwrap();
            (
                Instant::now(),
                s.advance_transient_revision(&target).unwrap(),
            )
        });
        measure(size, "admit_finish", |i| {
            let r = request(i + 1000, "prompt", &target, json!({"text":"hello"}));
            let response = json!({"v":1,"re":r["id"],"outcome":"rejected","error":{"code":"busy","message":"Busy","retryable":true}});
            let start = Instant::now();
            s.admit(&r, "owner", None).unwrap();
            (
                start,
                s.finish_request(string(&r["id"]), &response).unwrap(),
            )
        });
        measure(size, "project_small", |i| {
            (
                Instant::now(),
                s.project(&target, &[message(i % 3)], false).unwrap(),
            )
        });
        measure(size, "project_large", |i| {
            (
                Instant::now(),
                s.project("s0", &[message(i % 12)], false).unwrap(),
            )
        });
        measure(size, "transition_session_for_safety", |_| {
            s.update_session(&target, json!({"residency":"warm"}))
                .unwrap();
            (
                Instant::now(),
                s.transition_session_for_safety(&target, "evicted").unwrap(),
            )
        });
        measure(size, "session_metadata", |_| {
            (Instant::now(), s.session_metadata(&target).unwrap())
        });
        measure(size, "session_metadatas", |_| {
            (Instant::now(), s.session_metadatas().unwrap())
        });
        measure(size, "snapshot", |_| {
            (Instant::now(), s.snapshot().unwrap())
        });
        measure(size, "delete_tree", |i| {
            let root = &format!("delete-root-{i}");
            s.create_session(session_row(owner.agent_dir(), root, root, None))
                .unwrap();
            for id in [&format!("delete-a-{i}"), &format!("delete-b-{i}")] {
                s.create_session(session_row(owner.agent_dir(), id, root, Some(root)))
                    .unwrap();
            }
            let r = request(i + 2000, "session.delete", root, json!({}));
            s.admit(&r, "owner", None).unwrap();
            (
                Instant::now(),
                s.mark_session_deleted(string(&r["id"])).unwrap(),
            )
        });
    }
}
