use super::*;
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn replay_control_mutations_and_recovery() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("mutations.mjs", &[], None);
    let mut s = f.open(None);
    let trace = original["rows"].as_array().unwrap();
    for (n, row) in trace.iter().enumerate() {
        f.now.store(num(&row["clock"]), SeqCst);
        let a = &row["args"];
        let at = |i: usize| string(&a[i]);
        let method = string(&row["method"]);
        let result: Result<Value> = (|| {
            Ok(match method {
                "createSession" => json!(s.create_session(a[0].clone())?),
                "updateSession" => json!(s.update_session(at(0), a[1].clone())?),
                "discardDraft" => json!(s.discard_draft(at(0))?),
                "evictHeldSession" => json!(s.evict_held_session(at(0))?),
                "interruptSessionRun" => json!(s.interrupt_session_run(at(0), at(1))?),
                "transitionSessionForSafety" => {
                    json!(s.transition_session_for_safety(at(0), at(1))?)
                }
                "project" => json!(s.project(at(0), a[1].as_array().unwrap(), a[2] == true)?),
                "reconcilePi" => {
                    let present = a[1]["present"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|r| (string(&r["id"]).into(), string(&r["entryId"]).into()))
                        .collect::<Vec<_>>();
                    json!(
                        s.reconcile_pi(
                            at(0),
                            &present,
                            &serde_json::from_value::<Vec<String>>(a[1]["absentEntryIds"].clone())
                                .unwrap()
                        )?
                    )
                }
                "advanceTransientRevision" => json!(s.advance_transient_revision(at(0))?),
                "admit" => json!(s.admit(&a[0], at(1), None)?),
                "markDispatched" => json!(s.mark_dispatched(at(0))?),
                "finishRequest" => json!(s.finish_request(at(0), &a[1])?),
                "withdrawRequest" => json!(s.withdraw_request(at(0))?),
                "configureSession" => {
                    json!(s.configure_session(at(0), a[1].clone(), a[2].clone())?)
                }
                "putResource" => json!(s.put_resource(&a[0])?),
                "putInteraction" => json!(s.put_interaction(&a[0])?),
                "deferInteraction" => json!(s.defer_interaction(at(0))?),
                "cancelInteraction" => json!(s.cancel_interaction(at(0), at(1))?),
                "answerInteraction" => {
                    json!(s.answer_interaction(at(0), &a[1], a[2].as_str(), None)?)
                }
                "transitionContinuation" => json!(s.transition_continuation(at(0), at(1))?),
                "markSessionDeleted" => json!(s.mark_session_deleted(at(0))?),
                "putHeldRuns" => json!(s.put_held_runs(a[0].as_array().unwrap())?),
                "heldRuns" => json!(s.held_runs()?),
                "clearHeldRuns" => json!(s.clear_held_runs()?),
                "recover" => json!(s.recover(a[0].as_array().unwrap())?),
                "compact" => json!({"revisions":s.compact()?.revisions}),
                "reopen" => {
                    s.close();
                    s = f.open(None);
                    Value::Null
                }
                other => panic!("unknown reference operation {other}"),
            })
        })();
        let label = format!("step {n}: {method}");
        match result {
            Err(e) => assert_eq!(
                json!({"code":e.code,"message":e.message}),
                row["error"],
                "{label}"
            ),
            Ok(v) => {
                assert!(
                    row.get("error").is_none(),
                    "{label}: expected {}",
                    row["error"]
                );
                assert_eq!(v, row["result"], "{label}");
            }
        }
        let snapshot = felan_json::serialize(&s.snapshot().unwrap()).unwrap();
        assert_eq!(
            json!(digest(&snapshot)),
            row["snapshot"],
            "{label}: {snapshot}"
        );
    }
    assert_eq!(inspect(&s), original["final"]);
    s.close();
    assert_eq!(
        f.script("read-store.mjs", &[], Some(&original["final"])),
        original["final"]
    );
}
fn session(f: &Fixture, id: &str) -> Value {
    json!({"id":id,"root":id,"cwd":"/fixture","piPath":f.owner.agent.join(format!("{id}.jsonl")),"state":"open","residency":"warm","run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""})
}
fn r(n: u32, op: &str, params: Value) -> Value {
    json!({"v":1,"id":format!("01a3185c-5000-7000-8000-{n:012}"),"op":op,"session":"s","params":params})
}
fn ask() -> Value {
    json!({"id":"first","scope":{"kind":"session","session":"s","root":"s"},"request":{"kind":"input","title":"Continue?"},"deferrable":true,"state":"waiting","createdAt":NOW})
}
fn logged<T: serde::Serialize>(result: Result<T>) -> Value {
    match result {
        Ok(v) => json!({"ok":v}),
        Err(e) => json!({"error":e.message}),
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn local_and_remote_transaction_boundaries() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("boundaries.mjs", &[], None);
    for row in original.as_array().unwrap() {
        let mode = string(&row["mode"]);
        let dir = f.owner.agent.join(format!("actual-{mode}"));
        let fail = Arc::new(AtomicBool::new(false));
        let flag = fail.clone();
        let boundary = if mode.ends_with("before_commit") {
            PersistenceBoundary::BeforeCommit
        } else {
            PersistenceBoundary::AfterCommit
        };
        let fault: Fault = Arc::new(move |b| {
            if flag.load(SeqCst) && b == boundary {
                Err(failure("test fault"))
            } else {
                Ok(())
            }
        });
        let open = || {
            ControlStore::open(
                f.owner.clone(),
                f.p.clone(),
                StoreOptions {
                    directory: Some(dir.clone()),
                    now: Arc::new(|| NOW),
                    fault: Some(fault.clone()),
                },
            )
            .unwrap()
        };
        let mut s = open();
        s.create_session(session(&f, "s")).unwrap();
        let d = s.database();
        let mut ops = vec![];
        match mode {
            "transaction" => {
                let put = |d: &ControlDatabase, x: &str| d.put_record("remote", "id", x);
                ops.push(logged(put(d, "outside")));
                ops.push(logged(d.delete_record("remote", "id")));
                ops.push(logged(d.insert_outbox("s", 1, 1, "outside")));
                ops.push(logged(d.delete_outbox("s", None)));
                ops.push(logged(
                    d.transaction(|d| d.transaction(|d| put(d, "nested"))),
                ));
                ops.push(logged(d.transaction(|d| {
                    put(d, "rollback")?;
                    Err::<(), _>(failure("test rollback"))
                })));
                ops.push(logged(d.transaction(|d| {
                    put(d, "duplicate")?;
                    d.insert_outbox("s", 1, 2, "a")?;
                    d.insert_outbox("s", 1, 2, "b")
                })));
                ops.push(logged(d.transaction(|d| {
                    put(d, "old")?;
                    put(d, "new")?;
                    d.put_record("kind'; DROP TABLE meta; --", "id", "opaque")?;
                    for n in [3, 1, 2] {
                        d.insert_outbox("s", n, n * 10, &format!("row-{n}"))?;
                    }
                    Ok("result")
                })));
                for (after, limit) in [(1, Some(1)), (0, Some(0)), (-2, None)] {
                    ops.push(logged(d.outbox("s", Some(after), limit)));
                }
                ops.push(logged(
                    d.transaction(|d| d.insert_outbox("s", -1, 2, "bad")),
                ));
                ops.push(logged(d.transaction(|d| d.delete_outbox("s", Some(-1)))));
                ops.push(logged(d.transaction(|d| {
                    d.delete_outbox("s", Some(2))?;
                    d.delete_record("remote", "id")
                })));
                ops.push(logged(d.record("kind'; DROP TABLE meta; --", "id")));
            }
            "local_trigger" => {
                d.connection().execute_batch("CREATE TRIGGER reject_update BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT, 'rejected'); END").unwrap();
                ops.push(logged(s.update_session("s", json!({"title":"rejected"}))));
                ops.push(logged(s.snapshot()));
            }
            "local_busy" | "remote_busy" => {
                let lock = rusqlite::Connection::open(dir.join("control.sqlite")).unwrap();
                lock.execute_batch("BEGIN IMMEDIATE").unwrap();
                ops.push(if mode == "local_busy" {
                    logged(s.update_session("s", json!({"title":"busy"})))
                } else {
                    logged(d.transaction(|d| d.put_record("remote", "id", "busy")))
                });
                lock.execute_batch("ROLLBACK").unwrap();
                ops.push(logged(s.update_session("s", json!({"title":"available"}))));
            }
            mode if mode.starts_with("remote") => {
                d.transaction(|d| d.put_record("remote", "id", "old"))
                    .unwrap();
                fail.store(true, SeqCst);
                ops.push(logged(d.transaction(|d| {
                    d.put_record("remote", "id", "new")?;
                    d.insert_outbox("s", 1, 2, "data")
                })));
                ops.push(logged(d.record("remote", "id")));
            }
            mode if mode.starts_with("answer") => {
                let answer = json!({"kind":"input","text":"yes"});
                s.put_interaction(&ask()).unwrap();
                let req = r(
                    1,
                    "interaction.answer",
                    json!({"interactionId":"first","answer":answer}),
                );
                s.admit(&req, "winner", None).unwrap();
                fail.store(true, SeqCst);
                ops.push(logged(s.answer_interaction(
                    string(&req["id"]),
                    &answer,
                    Some("cont"),
                    None,
                )));
                ops.push(logged(s.snapshot()));
            }
            _ => {
                s.update_session("s", json!({"run":{"state":"running","id":"r"}}))
                    .unwrap();
                let req = r(2, "prompt", json!({"text":"x"}));
                s.admit(&req, "owner", None).unwrap();
                s.mark_dispatched(string(&req["id"])).unwrap();
                fail.store(true, SeqCst);
                ops.push(logged(s.transition_session_for_safety("s", "cancelling")));
                ops.push(logged(s.transition_session_for_safety("s", "idle")));
            }
        }
        assert_eq!(json!(ops), row["ops"], "{mode}");
        fail.store(false, SeqCst);
        s.close();
        let mut s = open();
        assert_eq!(json!(s.snapshot().unwrap()), row["snapshot"], "{mode}");
        if mode == "local_trigger" {
            s.database()
                .connection()
                .execute_batch("DROP TRIGGER reject_update")
                .unwrap();
        }
        assert_eq!(json!(s.recover(&[]).unwrap()), row["recovery"], "{mode}");
        assert_eq!(json!(s.snapshot().unwrap()), row["after"], "{mode}");
        assert_eq!(
            json!(s.database().outbox("s", None, None).unwrap()),
            row["outbox"],
            "{mode}"
        );
        assert_eq!(inspect(&s)["records"], row["records"], "{mode}");
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn quarantine_repair_and_retryable_errors() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("damage.mjs", &[], None);
    for row in original.as_array().unwrap() {
        let mode = string(&row["mode"]);
        let dir = f.owner.agent.join(format!("rs-{mode}"));
        let open = || {
            ControlStore::open(
                f.owner.clone(),
                f.p.clone(),
                StoreOptions {
                    directory: Some(dir.clone()),
                    now: Arc::new(|| NOW),
                    fault: None,
                },
            )
        };
        let result = open();
        if let Some(error) = row["error"].as_str() {
            assert_eq!(result.err().unwrap().message, error, "{mode}");
            continue;
        }
        let mut s = result.unwrap();
        assert_eq!(json!(s.database().rebuilt()), row["rebuilt"], "{mode}");
        assert_eq!(json!(s.needs_recovery()), row["needs"], "{mode}");
        assert_eq!(json!(s.snapshot().unwrap()), row["snapshot"], "{mode}");
        assert_eq!(inspect(&s)["records"], row["records"], "{mode}");
        s.own_persisted_roots().unwrap();
        assert_eq!(json!(s.snapshot().unwrap()), row["owned"], "{mode}");
        if s.needs_recovery() {
            s.recover(&[]).unwrap();
        }
        s.close();
        let s = open().unwrap();
        assert_eq!(json!(s.database().rebuilt()), row["next"], "{mode}");
        assert_eq!(json!(s.snapshot().unwrap()), row["after"], "{mode}");
        let raw = s.database().read().unwrap().unwrap();
        assert_eq!(
            json!(
                raw.rows[&Table::Projections]
                    .iter()
                    .map(|r| &r.id)
                    .collect::<Vec<_>>()
            ),
            row["projectionIds"],
            "{mode}"
        );
        let mut suffixes = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| {
                let n = e.unwrap().file_name().to_string_lossy().to_string();
                n.starts_with("control-corrupt-")
                    .then(|| n[n.find(".sqlite").unwrap()..].to_string())
            })
            .collect::<Vec<_>>();
        suffixes.sort();
        assert_eq!(json!(suffixes), row["files"], "{mode}");
        let prefix = format!("rs-{mode}.corrupt-");
        assert_eq!(
            json!(std::fs::read_dir(&f.owner.agent).unwrap().any(|e| {
                e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&prefix)
            })),
            row["quarantined"],
            "{mode}"
        );
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn terminal_resource_retention_and_noop_commits() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("retention.mjs", &[], None);
    for row in original.as_array().unwrap() {
        let mode = string(&row["mode"]);
        let mut s = ControlStore::open(
            f.owner.clone(),
            f.p.clone(),
            StoreOptions {
                directory: Some(f.owner.agent.join(format!("rs-{mode}"))),
                now: Arc::new(|| NOW),
                fault: None,
            },
        )
        .unwrap();
        assert_eq!(json!(s.recover(&[]).unwrap()), row["recovery"]);
        if mode != "recover" {
            s.put_resource(&json!({"id":"overflow","session":"s","root":"s","kind":"detached","state":"exited","updatedAt":NOW})).unwrap();
            if mode == "compact" {
                s.compact().unwrap();
            } else {
                s.admit(&r(1, "prompt", json!({"text":"x"})), "owner", None)
                    .unwrap();
            }
        }
        let before = s.database().connection().total_changes();
        assert_eq!(
            json!({"revisions":s.compact().unwrap().revisions}),
            row["compact"]
        );
        assert_eq!(
            json!(s.database().connection().total_changes() - before),
            row["written"]
        );
        assert_eq!(
            digest(&felan_json::serialize(&s.snapshot().unwrap()).unwrap()),
            row["snapshot"],
            "{mode}"
        );
    }
}
#[cfg(unix)]
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn recovers_committed_wal_after_sigkill_without_replaying_effects() {
    for mode in [
        "intent",
        "dispatch",
        "effect",
        "outcome",
        "answer-ready",
        "answer-intent",
        "answer-effect",
        "answer-completed",
        "pi-content-first",
        "pi-control-first",
        "pi-both",
    ] {
        let Some(f) = Fixture::new() else { return };
        let original = f.script("crash.mjs", &[mode], None);
        let mut s = f.open(None);
        assert_eq!(
            json!(s.recover(&[]).unwrap()),
            original["recovery"],
            "{mode}"
        );
        if mode.starts_with("pi-") {
            let path = f.owner.agent.join("s.jsonl");
            let found = std::fs::read_to_string(path).unwrap().contains("\"entry\"");
            let entry = [("m".into(), "entry".into())];
            let absent = ["entry".into()];
            s.reconcile_pi(
                "s",
                if found { &entry } else { &[] },
                if found { &[] } else { &absent },
            )
            .unwrap();
        }
        assert_eq!(inspect(&s), original["after"], "{mode}");
        assert_eq!(
            json!(std::fs::read_to_string(f.owner.agent.join("effects")).unwrap_or_default()),
            original["effects"],
            "{mode}"
        );
    }
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn large_attachment_identity_form_and_held_input_limit() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("large.mjs", &[], None);
    let mut s = f.open(None);
    s.create_session(session(&f, "s")).unwrap();
    let padded = "A".repeat(4 * (7 * 1024 * 1024usize).div_ceil(3) - 2) + "==";
    let mut req = r(
        1,
        "prompt",
        json!({"text":"","attachments":[{"type":"image","mimeType":"image/png","data":padded}]}),
    );
    req["env"] = json!({"SECRET":"unknown-launch-field"});
    assert_eq!(
        json!(s.admit(&req, "owner", None).unwrap()),
        original["admission"]
    );
    s.put_interaction(&original["interaction"]).unwrap();
    let req = &original["answerRequest"];
    s.admit(req, "winner", None).unwrap();
    s.answer_interaction(
        string(&req["id"]),
        &req["params"]["answer"],
        Some("cont"),
        None,
    )
    .unwrap();
    let held = json!({"version":1,"session":"s","root":"s","run":{"id":"run"},"leaf":"entry","queue":[{"kind":"steer","origin":{"kind":"headless","attachment":"a"},"message":{"role":"user","timestamp":NOW,"content":"x".repeat(32*1024*1024)}}]});
    let e = s.put_held_runs(&[held]).unwrap_err();
    assert_eq!(
        json!({"code":e.code,"message":e.message}),
        original["error"]
    );
    assert_eq!(
        digest(&felan_json::serialize(&s.snapshot().unwrap()).unwrap()),
        original["snapshot"]
    );
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn checks_live_ownership_and_file_identity() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("guards.mjs", &[], None);
    let mut s = f.open(None);
    s.create_session(session(&f, "s")).unwrap();
    #[cfg(unix)]
    {
        let sync = f.owner.agent.join("rs-sync");
        let other = f.owner.agent.join("rs-other");
        std::fs::create_dir(&sync).unwrap();
        std::fs::create_dir(&other).unwrap();
        let e =
            paths::sync_directory_with(f.owner.as_ref(), &sync, |_| std::fs::File::open(&other))
                .unwrap_err();
        assert_eq!(
            json!({"code":e.code,"message":e.message}),
            original["substitution"]
        );
        std::os::unix::fs::symlink(
            f.owner.agent.join("other.jsonl"),
            f.owner.agent.join("s.jsonl"),
        )
        .unwrap();
        s.close();
        s = f.open(None);
        assert_eq!(json!(s.snapshot().unwrap()), original["substituted"]);
        std::fs::remove_file(f.owner.agent.join("s.jsonl")).unwrap();
    }
    s.close();
    s = f.open(None);
    s.recover(&[]).unwrap();
    f.owner.live.store(false, SeqCst);
    let errors = [
        s.database().record("kind", "id").unwrap_err(),
        s.database()
            .transaction(|d| d.put_record("kind", "id", "secret"))
            .unwrap_err(),
        s.snapshot().unwrap_err(),
    ];
    assert_eq!(
        json!(errors.map(|e| json!({"code":e.code,"message":e.message}))),
        original["revoked"]
    );
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn backfills_activity_and_commits_pruning_before_admission() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("maintenance.mjs", &[], None);
    let mut s = f.open(None);
    assert_eq!(json!(s.snapshot().unwrap()), original["restored"]);
    assert_eq!(json!(s.recover(&[]).unwrap()), original["recovery"]);
    f.now.store(NOW + 2 * RETENTION_MS, SeqCst);
    let req = r(2, "prompt", json!({"text":"new"}));
    let mut revisions = None;
    let error = s
        .admit(
            &req,
            "owner",
            Some(&mut |r| {
                revisions = Some(r.clone());
                Err(failure("reconnect before admission"))
            }),
        )
        .unwrap_err();
    assert_eq!(error.message, original["error"]);
    assert_eq!(json!(revisions), original["revisions"]);
    assert_eq!(json!(s.snapshot().unwrap()), original["pruned"]);
    assert_eq!(
        json!(s.admit(&req, "owner", None).unwrap()),
        original["retried"]
    );
    assert_eq!(json!(s.snapshot().unwrap()), original["after"]);
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn holds_parents_before_children_and_clears_unreadable_records() {
    let Some(f) = Fixture::new() else { return };
    let original = f.script("held.mjs", &[], None);
    let mut s = f.open(None);
    let held = s.held_runs().unwrap();
    assert_eq!(json!(held), original["held"]);
    assert_eq!(json!(s.recover(&held).unwrap()), original["recovery"]);
    s.clear_held_runs().unwrap();
    assert_eq!(
        json!(s.database().held_runs().unwrap()),
        original["remaining"]
    );
    assert_eq!(json!(s.snapshot().unwrap()), original["state"]);
}
