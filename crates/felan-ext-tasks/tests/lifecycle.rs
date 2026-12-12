#![cfg(unix)]
mod support;
use async_trait::async_trait;
use felan_agent::CancellationToken;
use felan_ext_tasks::{TaskStore, TasksExtension, execute, presentation};
use felan_extension::{hooks::*, *};
use felan_models::Model;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use support::Runtime;

#[tokio::test]
async fn store_reopen_concurrent_claim_and_close() {
    let r = Runtime::new();
    let a = TaskStore::new(r.clone());
    let b = TaskStore::new(Runtime::at(r.dir.clone()));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let events = observed.clone();
    let sub = b
        .subscribe(Arc::new(move |s| events.lock().unwrap().push(s.revision())))
        .unwrap();
    let (_, t) = a.create(&json!({"title":"Claim once"})).await.unwrap();
    assert_eq!(*observed.lock().unwrap(), [1.]);
    sub.unsubscribe();
    let stale = Arc::new(AtomicUsize::new(0));
    let count = stale.clone();
    a.subscribe(Arc::new(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
    }))
    .unwrap();
    let claim = json!({"taskId":t["id"],"status":"in_progress"});
    let (x, y) = tokio::join!(a.update(&claim, "a"), b.update(&claim, "b"));
    assert_ne!(x.is_ok(), y.is_ok());
    let owner = if x.is_ok() { "a" } else { "b" };
    a.close();
    let before = stale.load(Ordering::Relaxed);
    b.update(
        &json!({"taskId":t["id"],"status":"completed","result":"Verified"}),
        owner,
    )
    .await
    .unwrap();
    assert_eq!(stale.load(Ordering::Relaxed), before);
    assert!(a.snapshot().await.is_err());
    b.close();
    let new = TaskStore::new(Runtime::at(r.dir.clone()));
    let (state, t) = new.get(t["id"].as_str().unwrap()).await.unwrap();
    assert_eq!(t["status"], "completed");
    assert_eq!(state.revision(), 3.);
}
#[tokio::test(flavor = "current_thread")]
async fn subscription_delivers_initial_and_foreign_updates_in_order_on_its_runtime() {
    let r = Runtime::new();
    let subscriber = TaskStore::new(r.clone());
    let initial = subscriber.snapshot().await.unwrap().revision();
    let owner = tokio::runtime::Handle::current().id();
    let (started, wait_for_initial) = tokio::sync::oneshot::channel();
    let (written, wait_for_updates) = std::sync::mpsc::channel();
    let (events, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let writer = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let publisher = TaskStore::new(r);
                wait_for_initial.await.unwrap();
                let mut revisions = Vec::new();
                for title in ["First update", "Second update"] {
                    let (state, _) = publisher.create(&json!({"title":title})).await.unwrap();
                    revisions.push(state.revision());
                }
                written.send(revisions).unwrap();
            });
    });
    let gate = Mutex::new(Some((started, wait_for_updates)));
    let revisions = Arc::new(Mutex::new(Vec::new()));
    let written_revisions = revisions.clone();
    let sub = subscriber
        .subscribe(Arc::new(move |state| {
            let gate = if state.revision() == initial {
                gate.lock().unwrap().take()
            } else {
                None
            };
            if let Some((started, wait_for_updates)) = gate {
                started.send(()).unwrap();
                *written_revisions.lock().unwrap() = wait_for_updates.recv().unwrap();
            }
            events
                .send((tokio::runtime::Handle::current().id(), state.revision()))
                .unwrap();
        }))
        .unwrap();
    writer.join().unwrap();
    let (last, _) = subscriber
        .create(&json!({"title":"Owner update"}))
        .await
        .unwrap();
    let expected = [initial]
        .into_iter()
        .chain(revisions.lock().unwrap().iter().copied())
        .chain([last.revision()])
        .map(|revision| (owner, revision))
        .collect::<Vec<_>>();
    let mut actual = Vec::new();
    for _ in &expected {
        actual.push(observed.recv().await.unwrap());
    }
    sub.unsubscribe();
    assert_eq!(actual, expected);
    assert!(observed.try_recv().is_err());
}

#[tokio::test]
async fn full_publications_and_listener_failure() {
    let r = Runtime::new();
    let store = TaskStore::new(r.clone());
    store
        .subscribe(Arc::new(|_| panic!("presentation failed")))
        .unwrap();
    let state = store.snapshot().await.unwrap();
    assert_eq!(r.published.lock().unwrap()[0], json!(state.tasks()));
    let (_,task)=store.create(&json!({"title":"Full task record","description":"Description","acceptanceCriteria":"Criteria","priority":0})).await.unwrap();
    let id = &task["id"];
    assert_eq!(r.published.lock().unwrap().last().unwrap(), &json!([task]));
    for changes in [
        json!({"status":"in_progress","notes":"Notes"}),
        json!({"status":"blocked","blockedReason":"Blocked"}),
        json!({"status":"pending"}),
        json!({"status":"in_progress"}),
        json!({"status":"completed","result":"Verified"}),
    ] {
        let mut input = changes;
        input["taskId"] = id.clone();
        let (_, t) = store.update(&input, "root").await.unwrap();
        assert_eq!(r.published.lock().unwrap().last().unwrap(), &json!([t]));
        assert_eq!(store.get(id.as_str().unwrap()).await.unwrap().1, t);
    }
}
struct Host;
#[async_trait]
impl HostActions for Host {
    fn context(&self) -> ExtensionContext {
        ExtensionContext {
            session_id: "worker".into(),
            ..Default::default()
        }
    }
    fn refresh_tools(&self) -> Result<()> {
        Ok(())
    }
    fn send_message(&self, _: CustomMessage, _: MessageOptions) -> Result<()> {
        unreachable!()
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        unreachable!()
    }
    fn set_active_tools(&self, _: Vec<String>) -> Result<()> {
        unreachable!()
    }
    async fn set_model(&self, _: Model, _: bool) -> Result<bool> {
        unreachable!()
    }
    fn set_thinking_level(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
}
fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[tokio::test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
async fn registered_tools_hooks_and_s08() {
    let runtime = Runtime::new();
    let mut runner = Runner::new(|e| panic!("{}", e.error));
    runner
        .load(
            &TasksExtension,
            &[],
            Binding::new(runtime.clone(), Arc::new(Host)),
        )
        .await
        .unwrap();
    let tools = runner.tools();
    assert_eq!(
        tools.keys().map(String::as_str).collect::<Vec<_>>(),
        ["TaskCreate", "TaskUpdate", "TaskList", "TaskGet"]
    );
    assert!(runner.shortcuts(&Default::default()).keys.is_empty());
    let updates = Arc::new(Mutex::new(vec![]));
    let out = updates.clone();
    let ctx = ExtensionContext {
        has_ui: true,
        status: Some(Arc::new(move |k, v| {
            out.lock().unwrap().push(json!([k, v]));
            Ok(())
        })),
        ..Host.context()
    };
    runner
        .notify(
            &mut SessionStart {
                reason: StartReason::Startup,
                previous_session_file: None,
            },
            &ctx,
        )
        .await;
    assert!(
        runner
            .shortcuts(&Default::default())
            .keys
            .contains_key("ctrl+shift+t")
    );
    assert_eq!(runner.commands()[0].name, "tasks");
    let cancel = CancellationToken::new();
    let call = |name: &str, args: Value| {
        let tool = tools[name].tool.clone();
        let cancel = cancel.clone();
        async move { tool.execute("call", args, &cancel, &|_| {}).await }
    };
    let mut hits = 0;
    for line in repository_text("migration/session-cases/reference/s08/server-frames.jsonl").lines()
    {
        let v = felan_json::parse(line).unwrap();
        let c = &v["frame"]["change"];
        let m = &c["message"];
        if c["type"] != "message.completed" || m["role"] != "tool" {
            continue;
        }
        let name = m["details"]["felanMessage"]["name"].as_str().unwrap();
        let r = call(
            name,
            if name == "TaskGet" {
                json!({"task_id":"T-000000"})
            } else {
                json!({})
            },
        )
        .await;
        let expected = &m["content"][0];
        if expected["isError"] == true {
            assert_eq!(r.unwrap_err(), expected["text"])
        } else {
            let r = r.unwrap();
            assert_eq!(r["content"][0]["text"], expected["text"]);
            assert_eq!(
                felan_json::to_string(&r["details"]),
                felan_json::to_string(&expected["details"])
            )
        }
        hits += 1
    }
    assert_eq!(hits, 2);
    let mut start = BeforeAgentStart::new(
        Trigger::User {
            prompt: "ask".into(),
            images: None,
        },
        Default::default(),
        Arc::new(|_| Ok(String::new())),
    );
    start.edit_options(|o| o.sections.insert("session_tasks".into(), "stale".into()));
    runner.before_agent_start(&mut start, &ctx).await;
    assert!(!start.options().sections.contains_key("session_tasks"));
    let r = call(
        "TaskCreate",
        json!({"title":"Root", "acceptance_criteria":"abc"}),
    )
    .await
    .unwrap();
    let t = &r["details"]["task"];
    assert_eq!(t["acceptanceCriteria"], "abc");
    let id = &t["id"];
    let t = call("TaskUpdate", json!({"task_id":id,"status":"in_progress"}))
        .await
        .unwrap();
    assert_eq!(t["details"]["task"]["ownerSessionId"], "worker");
    runner
        .notify(
            &mut SessionTree {
                new_leaf_id: None,
                old_leaf_id: None,
                summary_entry: None,
                from_extension: None,
            },
            &ctx,
        )
        .await;
    assert_eq!(
        runtime.published.lock().unwrap().last().unwrap(),
        &json!([{"id":id,"title":"Root","status":"in_progress","blockedBy":[]}])
    );
    let store = TaskStore::new(runtime);
    let state = store.snapshot().await.unwrap();
    runner.before_agent_start(&mut start, &ctx).await;
    assert_eq!(
        start.options().sections["session_tasks"],
        presentation::context(&state)
    );
    assert_eq!(
        updates.lock().unwrap().last().unwrap(),
        &json!(["tasks", "Tasks 0 · 1 · 0"])
    );
    runner
        .notify(
            &mut SessionShutdown {
                reason: ShutdownReason::Quit,
                target_session_file: None,
            },
            &ctx,
        )
        .await;
    assert_eq!(
        updates.lock().unwrap().last().unwrap(),
        &json!(["tasks", null])
    );
    assert!(call("TaskList", json!({})).await.is_err());
    assert!(execute("TaskList", json!({}), &store, "test").await.is_ok());
}
