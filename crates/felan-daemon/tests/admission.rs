#![cfg(unix)]
mod support;
use felan_daemon::{Error, Result, admission::*, ownership::DaemonOwnership};
use felan_store::{ControlStore, PersistenceBoundary, StoreOptions};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
};
use support::{Fixture, REF, isolated};
use tokio::sync::oneshot;
const NOW: i64 = 1800000000000;
fn open(o: &DaemonOwnership, options: StoreOptions) -> Result<ControlStore> {
    Ok(ControlStore::open(
        Arc::new(o.clone()),
        Arc::new(StoreProtocol),
        StoreOptions {
            now: Arc::new(|| NOW),
            ..options
        },
    )?)
}
fn fixture(
    f: &Fixture,
    options: StoreOptions,
) -> Result<(DaemonOwnership, Arc<Mutex<ControlStore>>)> {
    let o = f.owner()?;
    let mut s = open(&o, options)?;
    for id in ["s", "other"] {
        s.create_session(json!({"id":id,"root":id,"cwd":o.target().directory(),"piPath":o.target().directory().join(format!("{id}.jsonl")),"state":"open","residency":"warm","run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""}))?;
    }
    Ok((o, Arc::new(Mutex::new(s))))
}
fn prompt(n: usize) -> Value {
    json!({"v":1,"id":format!("01a3185c-5000-7000-8000-{n:012}"),"op":"prompt","session":"s","params":{"text":"offline"}})
}
fn accepted(c: &Command) -> Value {
    json!({"v":1,"re":c.request["id"],"outcome":"accepted","result":{"runId":"run"}})
}
fn success() -> Handler {
    Box::new(|c| Box::pin(async move { Ok(c.dispatch(|| Outcome::ready(accepted(c)))?) }))
}
fn delayed(wait: oneshot::Receiver<()>) -> Handler {
    Box::new(|c| {
        Box::pin(async move {
            let v = accepted(c);
            Ok(c.dispatch(|| {
                Outcome::pending(async move {
                    wait.await.unwrap();
                    Ok(v)
                })
            })?)
        })
    })
}
fn observe(st: &Arc<Mutex<ControlStore>>, req: &Value) -> Option<Value> {
    st.lock()
        .unwrap()
        .request(req["id"].as_str().unwrap())
        .unwrap()
}
#[tokio::test]
async fn outcomes_and_identity() -> Result<()> {
    let Some(f) = isolated("outcomes_and_identity") else {
        return Ok(());
    };
    let (o, st) = fixture(&f, StoreOptions::default())?;
    let a = OrderedAdmission::new(st.clone(), Options::default())?;
    let checkpoint = st.clone();
    let cases: [(&str, Option<Handler>); 7] = [
        (
            "accepted",
            Some(Box::new(move |c| {
                Box::pin(async move {
                    assert_eq!(
                        observe(&checkpoint, &c.request).unwrap()["phase"],
                        REF["phases"][0]
                    );
                    let mut v = accepted(c);
                    v["ignored"] = json!(true);
                    Ok(c.dispatch(|| {
                        assert_eq!(
                            observe(&checkpoint, &c.request).unwrap()["phase"],
                            REF["phases"][1]
                        );
                        Outcome::ready(v)
                    })?)
                })
            })),
        ),
        ("unwired", None),
        (
            "withdrawn",
            Some(Box::new(|_| {
                Box::pin(async {
                    Err(HandlerError::Withdrawn(Error::new(
                        "busy",
                        "Daemon is draining.",
                    )))
                })
            })),
        ),
        (
            "late",
            Some(Box::new(|c| {
                Box::pin(async move {
                    c.dispatch(|| ())?;
                    Err(HandlerError::Withdrawn(Error::new(
                        "unavailable",
                        "private",
                    )))
                })
            })),
        ),
        (
            "noDispatch",
            Some(Box::new(|c| {
                Box::pin(async move { Ok(Outcome::ready(accepted(c))) })
            })),
        ),
        (
            "badResult",
            Some(Box::new(|c| {
                Box::pin(async move {
                    let mut v = accepted(c);
                    v["re"] = json!("wrong");
                    Ok(c.dispatch(|| Outcome::ready(v))?)
                })
            })),
        ),
        (
            "preFailure",
            Some(Box::new(|_| {
                Box::pin(async { Err(Error::new("request_conflict", "Readable\nfailure").into()) })
            })),
        ),
    ];
    for (i, (key, h)) in cases.into_iter().enumerate() {
        let req = prompt(i + 1);
        let got = a.submit(&req, "owner", h, None)?.await?;
        assert_eq!(
            felan_json::to_string(&got),
            felan_json::to_string(&REF[key])
        );
        if key == "withdrawn" {
            assert!(observe(&st, &req).is_none());
            let retry = a.submit(&req, "owner", Some(success()), None)?;
            let duplicate = a.submit(&req, "owner", None, None)?;
            assert_eq!(retry.await?, duplicate.await?);
        } else {
            assert_eq!(observe(&st, &req).unwrap()["response"], got);
            assert_eq!(a.submit(&req, "owner", None, None)?.await?, got);
        }
    }
    let retained = prompt(8);
    st.lock().unwrap().admit(&retained, "owner", None)?;
    assert_eq!(
        a.submit(&retained, "owner", None, None)?.await?,
        REF["retained"]
    );
    let mut changed = retained.clone();
    changed["params"]["text"] = json!("changed");
    assert_eq!(
        a.submit(&changed, "owner", None, None).err().unwrap().code,
        REF["conflict"]
    );
    let req = prompt(9);
    assert_eq!(
        a.submit(&req, "", None, None).err().unwrap().code,
        REF["principalError"]
    );
    for mut invalid in [
        req.clone(),
        json!({"v":1,"id":"read","op":"host.status","params":{}}),
    ] {
        if invalid["op"] == "prompt" {
            invalid["op"] = json!("missing");
        }
        assert_eq!(
            a.submit(&invalid, "owner", None, None).err().unwrap().code,
            REF["invalidOp"]
        );
    }
    for opt in [
        Options {
            max_pending: 1,
            ..Default::default()
        },
        Options {
            max_pending: 65,
            ..Default::default()
        },
        Options {
            max_bytes: SAFETY_BYTES,
            ..Default::default()
        },
    ] {
        assert_eq!(
            OrderedAdmission::new(st.clone(), opt)
                .err()
                .unwrap()
                .message,
            REF["invalidLimits"]
        );
    }
    let msg = "401 from provider: Authorization: Bearer abc.def apiKey=\"sk-live-1234567890abcdef\" {\"refresh_token\": \"r-secret-value\"} ghp_abcdefghijklmnop";
    assert_eq!(diagnostic_message(msg), REF["diagnostic"]);
    assert!(diagnostic_message(&"𝄞".repeat(2000)).len() <= 4096);
    let req = prompt(11);
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    let result = a
        .submit(
            &req,
            "owner",
            Some(Box::new(move |c| {
                Box::pin(async move {
                    for _ in 0..2 {
                        c.dispatch(|| n.fetch_add(1, SeqCst))?;
                    }
                    Ok(Outcome::ready(accepted(c)))
                })
            })),
            None,
        )?
        .await?;
    assert_eq!(result["outcome"], REF["late"]["outcome"]);
    assert_eq!(calls.load(SeqCst), 1);
    st.lock().unwrap().close();
    o.release()
}
#[tokio::test]
async fn capacity_duplicates_and_lanes() -> Result<()> {
    let Some(f) = isolated("capacity_duplicates_and_lanes") else {
        return Ok(());
    };
    let (o, st) = fixture(&f, StoreOptions::default())?;
    let a = OrderedAdmission::new(
        st.clone(),
        Options {
            max_pending: 3,
            ..Default::default()
        },
    )?;
    let (release, wait) = oneshot::channel();
    let mut req = prompt(1);
    let run = a.submit(&req, "owner", Some(delayed(wait)), None)?;
    req["params"]["text"] = json!("changed");
    let mut other = prompt(1);
    other["session"] = json!("other");
    let cancel = json!({"v":1,"id":req["id"],"op":"cancel","session":"s","params":{}});
    for (r, p) in [
        (&req, "owner"),
        (&prompt(1), "other"),
        (&other, "owner"),
        (&cancel, "owner"),
    ] {
        assert_eq!(
            a.submit(r, p, None, None).err().unwrap().code,
            REF["conflict"]
        );
    }
    let mut retry = prompt(1);
    retry["id"] = json!(retry["id"].as_str().unwrap().to_uppercase());
    retry["params"]["extra"] = json!(123);
    let mut dups = vec![];
    for _ in 0..3 {
        dups.push(a.submit(&retry, "owner", None, None)?);
    }
    assert_eq!(
        a.submit(&retry, "owner", None, None).err().unwrap().code,
        REF["duplicateCapacity"]
    );
    let (done, next) = oneshot::channel();
    let next = a.submit(&prompt(2), "owner", Some(delayed(next)), None)?;
    assert_eq!(
        a.submit(&prompt(3), "owner", None, None)
            .err()
            .unwrap()
            .code,
        REF["capacity"]
    );
    let mut cancel = prompt(4);
    cancel["op"] = json!("cancel");
    cancel["params"] = json!({});
    assert_eq!(
        a.submit(&cancel, "owner", None, None)?.await?["outcome"],
        REF["unwired"]["outcome"]
    );
    done.send(()).unwrap();
    next.await?;
    release.send(()).unwrap();
    let mut first = run.await?;
    first["re"] = json!("changed");
    for d in dups {
        assert_eq!(d.await?, REF["accepted"]);
    }
    assert_eq!(
        OrderedAdmission::new(st.clone(), Options::default())?
            .submit(&prompt(1), "owner", None, None)?
            .await?,
        REF["accepted"]
    );
    let a = OrderedAdmission::new(
        st.clone(),
        Options {
            max_bytes: SAFETY_BYTES + 512,
            ..Default::default()
        },
    )?;
    let mut req = prompt(5);
    req["params"]["text"] = json!("x".repeat(200));
    let (tx, rx) = oneshot::channel();
    let first = a.submit(&req, "owner", Some(delayed(rx)), None)?;
    assert_eq!(
        a.submit(&req, "owner", None, None).err().unwrap().code,
        REF["duplicateCapacity"]
    );
    req["id"] = prompt(6)["id"].clone();
    assert_eq!(
        a.submit(&req, "owner", None, None).err().unwrap().code,
        REF["capacity"]
    );
    tx.send(()).unwrap();
    first.await?;
    a.submit(&req, "owner", None, None)?.await?;
    let a = OrderedAdmission::new(st.clone(), Options::default())?;
    let (release, gate) = oneshot::channel();
    let (complete, pending) = oneshot::channel();
    let order = Arc::new(Mutex::new(vec![]));
    let first = order.clone();
    let one = a.submit(
        &prompt(10),
        "owner",
        Some(Box::new(move |c| {
            Box::pin(async move {
                first.lock().unwrap().push("prepare-first");
                gate.await.unwrap();
                let v = accepted(c);
                Ok(c.dispatch(|| {
                    first.lock().unwrap().push("dispatch-first");
                    Outcome::pending(async move {
                        pending.await.unwrap();
                        Ok(v)
                    })
                })?)
            })
        })),
        None,
    )?;
    let second = order.clone();
    let two = a.submit(
        &prompt(11),
        "owner",
        Some(Box::new(move |c| {
            Box::pin(async move {
                Ok(c.dispatch(|| {
                    second.lock().unwrap().push("dispatch-second");
                    Outcome::ready(accepted(c))
                })?)
            })
        })),
        None,
    )?;
    let mut other = prompt(12);
    other["session"] = json!("other");
    a.submit(&other, "owner", Some(success()), None)?.await?;
    let host =
        json!({"v":1,"id":prompt(13)["id"],"op":"sessions.create","params":{"cwd":"/fixture"}});
    a.submit(&host, "owner", None, None)?.await?;
    assert_eq!(*order.lock().unwrap(), ["prepare-first"]);
    release.send(()).unwrap();
    two.await?;
    assert_eq!(
        *order.lock().unwrap(),
        ["prepare-first", "dispatch-first", "dispatch-second"]
    );
    assert_eq!(
        observe(&st, &prompt(10)).unwrap()["phase"],
        "dispatch_intent"
    );
    complete.send(()).unwrap();
    one.await?;
    st.lock().unwrap().close();
    o.release()
}
#[tokio::test]
async fn maintenance_and_fenced_preparation() -> Result<()> {
    let Some(f) = isolated("maintenance_and_fenced_preparation") else {
        return Ok(());
    };
    let (o, st) = fixture(&f, StoreOptions::default())?;
    let calls = Arc::new(Mutex::new(vec![]));
    let hook = |name| -> RevisionHook {
        let calls = calls.clone();
        Arc::new(move |_| {
            calls.lock().unwrap().push(name);
            Ok(())
        })
    };
    let a = OrderedAdmission::new(
        st.clone(),
        Options {
            committed: Some(hook("global")),
            dispatched: Some(hook("dispatch")),
            ..Default::default()
        },
    )?;
    let req = prompt(1);
    let reject: RevisionHook = Arc::new(|_| {
        Err(Error::new(
            "resync_required",
            "Reconnect before admitting this request.",
        ))
    });
    assert_eq!(
        a.submit(&req, "owner", Some(success()), Some(reject))
            .err()
            .unwrap()
            .code,
        "resync_required"
    );
    assert!(observe(&st, &req).is_none());
    a.submit(&req, "owner", Some(success()), Some(hook("submit")))?
        .await?;
    a.submit(&req, "owner", None, Some(hook("retry")))?.await?;
    assert_eq!(*calls.lock().unwrap(), ["submit", "dispatch"]);
    let (release, gate) = oneshot::channel();
    let (entered, started) = oneshot::channel();
    let run = a.submit(
        &prompt(2),
        "owner",
        Some(Box::new(move |c| {
            Box::pin(async move {
                entered.send(()).unwrap();
                gate.await.unwrap();
                Ok(c.dispatch(|| panic!("effect after fence"))?)
            })
        })),
        None,
    )?;
    started.await.unwrap();
    std::fs::rename(
        o.target().agent_dir(),
        f.input().directory.join("old-agent"),
    )?;
    release.send(()).unwrap();
    assert_eq!(run.await.unwrap_err().code, REF["fenced"]);
    st.lock().unwrap().close();
    o.release()
}
#[tokio::test]
async fn persistence_boundaries_and_recovery() -> Result<()> {
    let Some(f) = isolated("persistence_boundaries_and_recovery") else {
        return Ok(());
    };
    let o = f.owner()?;
    for (bi, boundary) in [
        PersistenceBoundary::BeforeCommit,
        PersistenceBoundary::AfterCommit,
    ]
    .into_iter()
    .enumerate()
    {
        for stage in 0..3 {
            let fail = Arc::new(AtomicBool::new(false));
            let enabled = fail.clone();
            let dir = o.target().agent_dir().join(format!("fault-{bi}-{stage}"));
            let options = StoreOptions {
                directory: Some(dir.clone()),
                fault: Some(Arc::new(move |at| {
                    if enabled.load(SeqCst) && at == boundary {
                        Err(felan_store::StoreError::new(
                            "storage_failure",
                            "synthetic disk failure",
                        ))
                    } else {
                        Ok(())
                    }
                })),
                ..Default::default()
            };
            let mut st = open(&o, options)?;
            st.create_session(json!({"id":"s","root":"s","cwd":o.target().directory(),"piPath":o.target().directory().join("s.jsonl"),"state":"open","residency":"warm","run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""}))?;
            let st = Arc::new(Mutex::new(st));
            let a = OrderedAdmission::new(st.clone(), Options::default())?;
            let count = Arc::new(AtomicUsize::new(0));
            let n = count.clone();
            let gate = fail.clone();
            let req = prompt(1);
            fail.store(stage == 0, SeqCst);
            let result = a.submit(
                &req,
                "owner",
                Some(Box::new(move |c| {
                    Box::pin(async move {
                        if stage == 1 {
                            gate.store(true, SeqCst);
                        }
                        Ok(c.dispatch(|| {
                            n.fetch_add(1, SeqCst);
                            gate.store(true, SeqCst);
                            Outcome::ready(accepted(c))
                        })?)
                    })
                })),
                None,
            );
            let err = match result {
                Err(e) => e,
                Ok(r) => r.await.unwrap_err(),
            };
            let expected = &REF["faults"][bi * 3 + stage];
            assert_eq!(err.code, expected["error"]);
            assert_eq!(json!(count.load(SeqCst)), expected["effects"]);
            st.lock().unwrap().close();
            let mut reopened = open(
                &o,
                StoreOptions {
                    directory: Some(dir),
                    ..Default::default()
                },
            )?;
            reopened.recover(&[])?;
            if let Some(row) = reopened.request(req["id"].as_str().unwrap())? {
                let a = OrderedAdmission::new(Arc::new(Mutex::new(reopened)), Options::default())?;
                let v = a
                    .submit(&req, "owner", Some(Box::new(|_| panic!("replayed"))), None)?
                    .await?;
                assert_eq!(v, row["response"]);
                assert_eq!(v["outcome"], expected["retained"]);
            } else {
                assert!(expected["retained"].is_null());
            }
        }
    }
    o.release()
}

#[tokio::test]
async fn pending_failure_and_retained_intents() -> Result<()> {
    let Some(f) = isolated("pending_failure_and_retained_intents") else {
        return Ok(());
    };
    let (o, st) = fixture(&f, Default::default())?;
    let a = OrderedAdmission::new(st.clone(), Options::default())?;
    let req = prompt(1);
    let (tx, rx) = oneshot::channel();
    let first = a.submit(
        &req,
        "owner",
        Some(Box::new(|c| {
            Box::pin(async move {
                Ok(c.dispatch(|| {
                    Outcome::pending(async move {
                        rx.await.unwrap();
                        Err(Error::new("unavailable", "private asynchronous error"))
                    })
                })?)
            })
        })),
        None,
    )?;
    let next = a.submit(&prompt(2), "owner", None, None)?.await?;
    assert_eq!(next, REF["unwired"]);
    tx.send(()).unwrap();
    let previous = first.await?;
    assert_eq!(previous["error"], REF["late"]["error"]);
    assert_eq!(a.submit(&req, "owner", None, None)?.await?, previous);
    let req = prompt(3);
    {
        let mut s = st.lock().unwrap();
        s.admit(&req, "owner", None)?;
        s.mark_dispatched(req["id"].as_str().unwrap())?;
    }
    let v = a
        .submit(&req, "owner", Some(Box::new(|_| panic!("replayed"))), None)?
        .await?;
    assert_eq!(v["error"], REF["late"]["error"]);
    let req = prompt(4);
    let mut interaction = req.clone();
    interaction["op"] = json!("interaction.answer");
    interaction["params"] =
        json!({"interactionId":"missing","answer":{"cancelled":true,"reason":"user"}});
    let v = a.submit(&interaction, "owner", None, None)?.await?;
    assert_eq!(v["error"], REF["unwired"]["error"]);
    assert!(st.lock().unwrap().interactions()?.is_empty());
    let e = Error::from(felan_json::parse("{").unwrap_err());
    assert_eq!(diagnostic_message(&e.message), REF["jsonDiagnostic"]);
    let deferred = AdmissionResponse::Deferred(v.clone());
    assert!(deferred.is_deferred());
    assert_eq!(
        felan_json::serialize(&deferred).unwrap(),
        felan_json::to_string(&v)
    );
    st.lock().unwrap().close();
    o.release()
}

#[tokio::test]
async fn maintenance_commits_and_tombstones() -> Result<()> {
    use std::sync::atomic::AtomicI64;
    let Some(f) = isolated("maintenance_commits_and_tombstones") else {
        return Ok(());
    };
    let o = f.owner()?;
    let clock = Arc::new(AtomicI64::new(NOW));
    let open = || {
        let clock = clock.clone();
        ControlStore::open(
            Arc::new(o.clone()),
            Arc::new(StoreProtocol),
            StoreOptions {
                now: Arc::new(move || clock.load(SeqCst)),
                ..Default::default()
            },
        )
    };
    let mut st = open()?;
    st.create_session(json!({"id":"s","root":"s","cwd":o.target().directory(),"piPath":o.target().directory().join("s.jsonl"),"state":"open","residency":"warm","run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},"title":""}))?;
    st.put_resource(&json!({"id":"expired","session":"s","root":"s","kind":"detached","state":"exited","updatedAt":0}))?;
    let st = Arc::new(Mutex::new(st));
    clock.fetch_add(felan_store::RETENTION_MS + 1, SeqCst);
    let expected = &REF["maintenance"];
    let mut req = prompt(33);
    req["id"] = expected["id"].clone();
    let a = OrderedAdmission::new(
        st.clone(),
        Options {
            dispatched: Some(Arc::new(|r| {
                assert_eq!(json!(r), REF["maintenance"]["dispatch"]);
                Ok(())
            })),
            ..Default::default()
        },
    )?;
    let hook: RevisionHook = Arc::new(|r| {
        assert_eq!(json!(r), REF["maintenance"]["pruned"]);
        Err(Error::new("resync_required", "reconnect"))
    });
    assert_eq!(
        a.submit(&req, "owner", None, Some(hook))
            .err()
            .unwrap()
            .code,
        expected["interrupt"]
    );
    assert!(observe(&st, &req).is_none());
    assert_eq!(
        json!(st.lock().unwrap().resources(None)?.len()),
        expected["resources"]
    );
    let hook: RevisionHook = Arc::new(|r| {
        assert_eq!(json!(r), REF["maintenance"]["retry"]);
        Ok(())
    });
    a.submit(&req, "owner", Some(success()), Some(hook))?
        .await?;
    let expected = &REF["deleted"];
    let id = expected["id"].as_str().unwrap();
    let del = json!({"v":1,"id":id,"op":"session.delete","session":"s","params":{}});
    {
        let mut s = st.lock().unwrap();
        s.project(
            "s",
            &[json!({"type":"message","id":"history","entryId":"entry","state":"observed"})],
            false,
        )?;
        s.admit(&del, "owner", None)?;
        let commit = s.mark_session_deleted(id)?;
        assert_eq!(commit.value["deletedAt"], expected["at"]);
        for key in ["projections", "residency", "state"] {
            assert_eq!(commit.value[key], expected[key]);
        }
        assert_eq!(json!(commit.revisions), expected["revisions"]);
        s.finish_request(id, &json!({"v":1,"re":id,"outcome":"accepted","result":{}}))?;
        for err in [
            s.update_session("s", json!({"state":"open"})).unwrap_err(),
            s.transition_session_for_safety("s", "idle").unwrap_err(),
            s.project("s", &[], false).unwrap_err(),
        ] {
            assert_eq!(err.code, expected["reopen"]);
        }
        s.close();
    }
    let mut s = open()?;
    s.recover(&[])?;
    assert_eq!(s.session("s")?["deletedAt"], expected["restored"]);
    clock.fetch_add(felan_store::RETENTION_MS + 1, SeqCst);
    s.compact()?;
    let snapshot = s.snapshot()?;
    assert_eq!(
        json!([snapshot.requests.len(), snapshot.sessions.len()]),
        expected["remaining"]
    );
    s.close();
    o.release()
}
