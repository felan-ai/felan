use super::*;
use crate::{
    admission::StoreProtocol,
    host_config::HostConfig,
    lifecycle::RegistryInputs,
    ownership::DaemonOwnership,
    provider::{LoadedProviders, ProviderPlan, local::local_installation},
    session_services::Unavailable,
    supervisor::BoundedDaemonLogs,
    target::DaemonTarget,
};
use felan_runtime::AgentRuntime;
use felan_store::{ControlStore, StoreOptions};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

struct Fixture {
    registry: Arc<Registry>,
    cwd: PathBuf,
    _temp: tempfile::TempDir,
}
impl Fixture {
    async fn new() -> Result<Self> {
        Self::with_model_endpoint("http://127.0.0.1:0/v1").await
    }
    async fn with_model_endpoint(base_url: &str) -> Result<Self> {
        let temp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let path = temp.path().canonicalize()?;
        let owner = DaemonOwnership::acquire(
            &DaemonTarget {
                kind: Default::default(),
                directory: path.join("fixture"),
                namespace_id: "execution-residency".into(),
                store_roots: None,
            },
            &path.join("coordinator"),
        )?;
        let agent = owner.target().agent_dir();
        let cwd = path.join("work");
        fs::create_dir(&cwd)?;
        fs::write(
            agent.join("settings.json"),
            br#"{"defaultProvider":"test","defaultModel":"fixture"}"#,
        )?;
        fs::write(
            agent.join("models.json"),
            felan_json::to_string(
                &json!({"providers":{"test":{"baseUrl":base_url,"api":"openai-completions","apiKey":"local-fixture","models":[{"id":"fixture","name":"Fixture"}]}}}),
            ),
        )?;
        fs::write(agent.join("auth.json"), b"{}")?;
        let config = HostConfig::parse(&json!({"version":1,"services":[
            {"id":"felan.runtime","major":1,"use":"@felan-ai/felan/providers/runtime"},
            {"id":"felan.session-runtime","major":1,"use":"@felan-ai/felan/providers/session-runtime"}
        ],"extensions":[]}))?;
        let (manager, factories) = local_installation([], Default::default())?;
        let providers = Arc::new(LoadedProviders::new(
            ProviderPlan::resolve(&config, &manager, &factories, &[])?,
            Arc::new(Unavailable),
        ));
        providers.create().await?;
        let store = ControlStore::open(
            Arc::new(owner.clone()),
            Arc::new(StoreProtocol),
            StoreOptions::default(),
        )?;
        let registry = Arc::new(Registry::new(
            RegistryInputs {
                models: Arc::new(felan_models::ModelRegistry::load(agent)),
                logs: Arc::new(Mutex::new(BoundedDaemonLogs::open(owner.clone(), 1024)?)),
                owner,
                store: Arc::new(Mutex::new(store)),
                config,
                providers,
            },
            Arc::new(|_| None),
            None,
            None,
        )?);
        Ok(Self {
            registry,
            cwd,
            _temp: temp,
        })
    }
    async fn root(&self) -> Result<String> {
        self.registry
            .create_with_id(&json!({"cwd":self.cwd}), None)
            .await
    }
    async fn child(&self, parent: &str, notify: bool) -> Result<String> {
        let parent = self.row(parent)?;
        let child = json!({"root":parent["root"],"parent":parent["id"],"execution":{
            "request":{"prompt":"Work","description":"Child work","notifyOnCompletion":notify},
            "createdAt":stamp(),"deliveryId":Uuid::new_v4().to_string(),"completionPending":false
        }});
        let path = Path::new(text(&parent["piPath"]));
        self.registry
            .open(
                &json!({"cwd":self.cwd,"sessionDir":path.parent()}),
                OpenTarget::Child(&child),
            )
            .await
    }
    fn row(&self, id: &str) -> Result<Value> {
        Ok(self
            .registry
            .input
            .store
            .lock()
            .unwrap()
            .session_metadata(id)?)
    }
}

#[tokio::test]
async fn execution_update_does_not_overtake_queued_projection_frames() -> Result<()> {
    use crate::{ipc::LocalConnection, server::output::Schedule};
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::UnixStream,
    };

    let fixture = Fixture::new().await?;
    let parent = fixture.root().await?;
    let child = fixture.child(&parent, false).await?;
    let entry = fixture.registry.entry(&child)?;
    entry.flush().await?;
    let row = fixture.row(&child)?;
    let mut revision = row["revision"].as_u64().unwrap();
    let (writer, reader) = UnixStream::pair()?;
    let (_, writer) = tokio::io::split(LocalConnection::for_test(writer));
    entry.attachments.attach(
        "observer".into(),
        Schedule::new().connection(writer),
        None,
        None,
    );

    // The current-thread pump cannot run until this task yields.
    entry.projection.with_state(|p, _, s| {
        p.set_executions_generation(s, "first")?;
        p.set_executions_generation(s, "second")
    })?;
    let mut execution = row["execution"].clone();
    execution["startedAt"] = stamp().into();
    fixture.registry.update_execution(&row, execution)?;
    entry.flush().await?;

    let end = fixture.row(&child)?["revision"].as_u64().unwrap();
    assert!(end >= revision + 3);
    let mut lines = BufReader::new(reader).lines();
    while revision < end {
        let line = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
            .await
            .expect("attachment did not receive the next revision")?
            .unwrap();
        let frame = felan_json::parse(&line)?;
        revision += 1;
        assert_eq!(frame["rev"], revision, "{frame}");
    }
    Ok(())
}

#[tokio::test]
async fn pending_completion_stays_resident_and_is_delivered_once() -> Result<()> {
    pending_completion(false).await
}

#[tokio::test]
async fn parent_delivers_a_retained_completion_once_without_the_child() -> Result<()> {
    pending_completion(true).await
}

#[tokio::test]
async fn restoring_parent_starts_the_owed_completion_without_a_prompt() -> Result<()> {
    let f = Fixture::new().await?;
    let registry = &f.registry;
    let root = f.root().await?;
    let child = f.child(&root, true).await?;
    registry.close(&root, false).await?;
    registry.finish_execution(&f.row(&child)?, "completed", None)?;
    registry.close(&child, false).await?;
    assert_eq!(f.row(&child)?["execution"]["completionPending"], true);

    let parent = registry.restore(&root).await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.row(&child)?["execution"]["completionPending"] == true {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<(), Error>(())
    })
    .await
    .expect("restored parent did not acknowledge the completion")?;
    parent.engine.wait_for_idle().await;
    registry.close(&root, false).await?;
    let child_row = f.row(&child)?;
    let mut execution = child_row["execution"].clone();
    execution["completionPending"] = true.into();
    registry.update_execution(&child_row, execution)?;
    let restored = registry.restore(&root).await?;
    assert_eq!(f.row(&child)?["execution"]["completionPending"], false);
    assert_eq!(
        restored.engine.read_transcript(|t| t
            .entries()
            .filter(|row| row["customType"] == COMPLETION)
            .count()),
        1
    );
    assert!(registry.entry(&child).is_err());
    Ok(())
}

async fn pending_completion(evict_child_directly: bool) -> Result<()> {
    let f = Fixture::new().await?;
    let r = &f.registry;
    let root = f.root().await?;
    let child = f.child(&root, true).await?;
    let parent = r.entry(&root)?;
    let entry = r.entry(&child)?;
    parent.closing.store(true, Ordering::Release);
    r.finish_execution(&f.row(&child)?, "completed", None)?;
    assert_eq!(f.row(&child)?["execution"]["completionPending"], true);
    let detached = entry.last_detached.load(Ordering::Acquire);
    if evict_child_directly {
        r.close(&child, false).await?;
        assert_eq!(f.row(&child)?["residency"], "evicted");
    } else {
        r.evict_idle_at(|| detached + 59_999).await?;
        assert!(r.entry(&child).is_ok());
        r.evict_idle_at(|| detached + 60_000).await?;
        assert!(
            r.entry(&child).is_ok(),
            "pending completion lost its resident child"
        );
    }

    let (observed, mut notice) = watch::channel(false);
    parent.engine.subscribe_events(Arc::new(move |event| {
        if let felan_engine::SessionEvent::Json(event) = event
            && event["type"] == "message_end"
            && event["message"]["customType"] == COMPLETION
        {
            observed.send_replace(true);
        }
    }));
    let (observed, mut changed) = watch::channel(());
    let unsubscribe = r.subscribe_executions(
        &root,
        Arc::new(move |_| {
            observed.send_replace(());
        }),
    );
    parent.closing.store(false, Ordering::Release);
    r.deliver_completions(&root, false)?;
    r.deliver_completions(&root, false)?;
    tokio::time::timeout(Duration::from_secs(5), notice.wait_for(|done| *done))
        .await
        .expect("parent did not receive the completion")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.row(&child)?["execution"]["completionPending"] == true {
            changed.changed().await.unwrap();
        }
        Ok::<(), Error>(())
    })
    .await
    .expect("parent did not acknowledge the completion")?;
    unsubscribe();

    r.evict_idle_at(|| detached + 60_000).await?;
    assert_eq!(f.row(&child)?["residency"], "evicted");
    r.deliver_completions(&root, false)?;
    assert_eq!(
        parent.engine.read_transcript(|t| t
            .entries()
            .filter(|row| row["customType"] == COMPLETION)
            .count()),
        1
    );
    parent.engine.abort().await;
    parent.engine.wait_for_idle().await;
    Ok(())
}

pub(crate) async fn respond_to_model(stream: &mut TcpStream, answer: &str) {
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    let (headers, body_len) = loop {
        let count = stream.read(&mut buffer).await.unwrap();
        assert!(count > 0 && request.len() <= 64 * 1024);
        request.extend_from_slice(&buffer[..count]);
        if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&request[..end]).unwrap();
            assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1"));
            let len = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            break (end + 4, len);
        }
    };
    while request.len() < headers + body_len {
        let count = stream.read(&mut buffer).await.unwrap();
        assert_ne!(count, 0);
        request.extend_from_slice(&buffer[..count]);
    }
    let chunk = json!({"id":"fixture","object":"chat.completion.chunk","created":1,"model":"fixture","choices":[{"index":0,"delta":{"role":"assistant","content":answer},"finish_reason":null}]});
    let done = json!({"id":"fixture","object":"chat.completion.chunk","created":1,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":12,"completion_tokens":3,"total_tokens":15}});
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        felan_json::to_string(&chunk),
        felan_json::to_string(&done)
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
}

#[tokio::test]
async fn runs_ten_children_at_once_by_default_and_queues_the_eleventh() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let f = Fixture::with_model_endpoint(&format!("http://{}/v1", listener.local_addr()?)).await?;
    let r = &f.registry;
    let root = f.root().await?;
    let mut ids = Vec::new();
    for index in 0..11 {
        let child = r
            .create_execution(
                &root,
                ExecutionInput {
                    prompt: "Work".into(),
                    description: format!("Child {index}"),
                    append_system_prompt: None,
                    model: None,
                    thinking: None,
                    max_turns: None,
                    timeout_ms: None,
                    label: None,
                    allow_children: None,
                    excluded_tools: None,
                    notify_on_completion: Some(false),
                },
                None,
            )
            .await
            .map_err(command_error)?;
        ids.push(child.id);
    }
    let status = |id| r.execution_read(&root, id, false).map_err(command_error);
    for id in &ids[..10] {
        assert!(matches!(status(id)?.state, ExecutionState::Running));
    }
    assert!(matches!(status(&ids[10])?.state, ExecutionState::Queued));

    tokio::time::timeout(Duration::from_secs(10), async {
        let mut running = Vec::new();
        for _ in 0..10 {
            running.push(listener.accept().await?.0);
        }
        respond_to_model(&mut running.pop().unwrap(), "Done.").await;
        let (mut queued, _) = listener.accept().await?;
        assert!(matches!(status(&ids[10])?.state, ExecutionState::Running));
        respond_to_model(&mut queued, "Done.").await;
        for mut stream in running {
            respond_to_model(&mut stream, "Done.").await;
        }
        for id in &ids {
            let entry = r.entry(id)?;
            entry
                .run_done
                .subscribe()
                .wait_for(|done| *done)
                .await
                .unwrap();
            assert!(matches!(status(id)?.state, ExecutionState::Completed));
        }
        Ok(())
    })
    .await
    .expect("the eleven executions did not start and finish")
}

#[tokio::test]
async fn execution_list_reuses_retained_usage_and_result_after_continuation() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let f = Fixture::with_model_endpoint(&format!("http://{}/v1", listener.local_addr()?)).await?;
    let r = &f.registry;
    let root = f.root().await?;
    let child = f.child(&root, false).await?;
    let serve = tokio::spawn(async move {
        for answer in ["First result.", "Continued result."] {
            let (mut stream, _) = listener.accept().await.unwrap();
            respond_to_model(&mut stream, answer).await;
        }
    });
    for (index, answer) in ["First result.", "Continued result."]
        .into_iter()
        .enumerate()
    {
        if index == 0 {
            r.start_queued(&root)?;
        } else {
            r.steer_execution(&root, &child, "Continue the work.")
                .await
                .map_err(command_error)?;
        }
        let entry = r.entry(&child)?;
        tokio::time::timeout(
            Duration::from_secs(10),
            entry.run_done.subscribe().wait_for(|done| *done),
        )
        .await
        .expect("child did not finish")
        .unwrap();
        assert_eq!(f.row(&child)?["execution"]["outcome"], "completed");
        let list = || {
            r.execution_list(
                &root,
                false,
                PageOptions {
                    cursor: None,
                    limit: None,
                    signal: None,
                },
            )
            .map_err(command_error)
        };
        let warm = list()?.items.pop().unwrap();
        assert_eq!(warm.result.as_ref().unwrap().text, answer);
        assert_eq!(
            warm.usage.as_ref().unwrap().input,
            ((index + 1) * 12) as f64
        );
        assert_eq!(r.executions.summaries.opens(), index);
        let detached = entry.last_detached.load(Ordering::Acquire);
        r.evict_idle_at(|| detached + 60_000).await?;
        assert_eq!(f.row(&child)?["residency"], "evicted");
        for _ in 0..2 {
            let cold = list()?.items.pop().unwrap();
            assert_eq!(records::wire(&cold), records::wire(&warm));
            assert_eq!(r.executions.summaries.opens(), index + 1);
        }
    }
    serve.await.unwrap();
    Ok(())
}

#[tokio::test]
async fn eviction_keeps_scoped_blockers_and_the_root_but_not_the_idle_sibling() -> Result<()> {
    let f = Fixture::new().await?;
    let r = &f.registry;
    let root = f.root().await?;
    let idle = f.child(&root, false).await?;
    let working = f.child(&root, false).await?;
    let asking = f.child(&root, false).await?;
    for id in [&idle, &working, &asking] {
        r.finish_execution(&f.row(id)?, "completed", None)?;
    }
    for (_, e) in r.residents() {
        e.last_detached.store(100, Ordering::Release);
    }
    let process = Uuid::new_v4().to_string();
    let question = Uuid::new_v4().to_string();
    let mut resource = json!({"id":process,"session":working,"root":root,"kind":"pty","state":"reconciling","updatedAt":100});
    {
        let mut store = r.input.store.lock().unwrap();
        store.put_resource(&resource)?;
        store.put_interaction(&json!({"id":question,"scope":{"kind":"session","session":asking,"root":root},"state":"waiting","request":{"kind":"confirm","title":"Waiting","message":"Continue?"},"createdAt":100}))?;
    }
    r.evict_idle_at(|| 60_099).await?;
    assert!(r.entry(&idle).is_ok());
    r.evict_idle_at(|| 60_100).await?;
    assert_eq!(f.row(&idle)?["residency"], "evicted");
    assert!(r.entry(&working).is_ok());
    assert!(r.entry(&asking).is_ok());
    assert!(r.entry(&root).is_ok());

    r.close(&working, false).await?;
    r.close(&asking, false).await?;
    r.evict_idle_at(|| 60_100).await?;
    assert!(r.entry(&root).is_ok(), "a cold descendant still has work");
    resource["state"] = "exited".into();
    r.input.store.lock().unwrap().put_resource(&resource)?;
    r.evict_idle_at(|| 60_100).await?;
    assert!(
        r.entry(&root).is_ok(),
        "a cold descendant still has a question"
    );
    r.input
        .store
        .lock()
        .unwrap()
        .cancel_interaction(&question, "abort")?;
    r.evict_idle_at(|| 60_100).await?;
    assert_eq!(f.row(&root)?["residency"], "evicted");
    Ok(())
}

#[tokio::test]
async fn more_than_eight_detached_sessions_evict_the_longest_detached_at_once() -> Result<()> {
    let f = Fixture::new().await?;
    let r = &f.registry;
    let mut roots = Vec::new();
    for detached in 1..=11u64 {
        let root = f.root().await?;
        r.entry(&root)?
            .last_detached
            .store(detached, Ordering::Release);
        roots.push(root);
    }
    // The session detached longest ago is at work, so the limit passes it over.
    r.entry(&roots[0])?.busy.store(true, Ordering::Release);

    r.evict_excess_detached().await?;

    assert!(r.entry(&roots[0]).is_ok());
    for root in &roots[1..3] {
        assert_eq!(f.row(root)?["residency"], "evicted");
    }
    for root in &roots[3..] {
        assert!(r.entry(root).is_ok(), "one of the eight newest was evicted");
    }

    // Eight sessions without a client are within the limit, and none of them is 60 s old on this clock.
    r.entry(&roots[0])?.busy.store(false, Ordering::Release);
    r.evict_excess_detached().await?;
    assert_eq!(f.row(&roots[0])?["residency"], "evicted");
    r.evict_idle_at(|| 60_000).await?;
    assert_eq!(r.residents().len(), 8);
    Ok(())
}

#[tokio::test]
async fn drain_settles_only_unexpired_early_evictions_that_stay_evicted() -> Result<()> {
    let f = Fixture::new().await?;
    let r = &f.registry;
    let mut roots = Vec::new();
    for detached in 1..=12u64 {
        let id = f.root().await?;
        r.entry(&id)?
            .last_detached
            .store(detached, Ordering::Release);
        let run = json!({"state":"interrupted","id":Uuid::new_v4().to_string()});
        r.input
            .store
            .lock()
            .unwrap()
            .update_session(&id, json!({"draft":false,"run":run}))?;
        roots.push(id);
    }
    let [expired, recent, restored, closed] = &roots[..4] else {
        unreachable!()
    };
    r.evict_idle_at(|| 100).await?;
    for id in &roots[..4] {
        assert_eq!(f.row(id)?["residency"], "evicted");
        assert_eq!(f.row(id)?["run"]["state"], "interrupted");
    }
    let restored_run = f.row(restored)?["run"].clone();
    r.restore(restored).await?;
    assert_eq!(f.row(restored)?["residency"], "warm");
    assert!(
        !r.entries
            .lock()
            .unwrap()
            .early_evictions
            .contains_key(restored)
    );
    r.input
        .store
        .lock()
        .unwrap()
        .transition_session_for_safety(closed, "closed")?;
    let closed_row = f.row(closed)?;

    r.settle_early_evictions(60_001).await?;

    assert_eq!(f.row(expired)?["run"]["state"], "interrupted");
    assert_eq!(f.row(recent)?["run"]["state"], "idle");
    assert_eq!(f.row(restored)?["run"], restored_run);
    assert_eq!(f.row(closed)?, closed_row);
    assert!(r.entries.lock().unwrap().early_evictions.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_childs_stdio_transport_does_not_block_eviction() -> Result<()> {
    let f = Fixture::new().await?;
    let r = &f.registry;
    let root = f.root().await?;
    let child = f.child(&root, false).await?;
    r.finish_execution(&f.row(&child)?, "completed", None)?;
    let e = r.entry(&child)?;
    let options = felan_runtime::StdioProcessOptions::default();
    let _process = e
        .process_runtime
        .processes()
        .unwrap()
        .start_stdio("/bin/cat", &[], &options)
        .await
        .map_err(|error| Error::new("unavailable", error.to_string()))?;
    let rows = r.input.store.lock().unwrap().resources(Some(&root))?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["session"], child);
    assert_eq!(rows[0]["state"], "running");
    let detached = e.last_detached.load(Ordering::Acquire);
    r.evict_idle_at(|| detached + 60_000).await?;
    assert_eq!(f.row(&child)?["residency"], "evicted");
    assert!(r.processes.handle(text(&rows[0]["id"])).is_none());
    assert_eq!(
        r.input
            .store
            .lock()
            .unwrap()
            .resource(text(&rows[0]["id"]))?
            .unwrap()["state"],
        "exited"
    );
    Ok(())
}

#[tokio::test]
async fn fresh_session_directory_is_private_and_an_unsafe_parent_gets_no_transcript() -> Result<()>
{
    let f = Fixture::new().await?;
    let r = &f.registry;
    let agent = r.input.owner.target().agent_dir();
    let first = agent.join("private");
    let dir = first.join("nested");
    let id = r
        .create_with_id(&json!({"cwd":f.cwd,"sessionDir":dir}), None)
        .await?;
    let m = f.row(&id)?;
    let file = Path::new(text(&m["piPath"]));
    let first_line = fs::read_to_string(file)?;
    assert_eq!(
        felan_json::parse(first_line.lines().next().unwrap())?["id"],
        id
    );
    assert_eq!(first.metadata()?.permissions().mode() & 0o777, 0o700);
    assert_eq!(dir.metadata()?.permissions().mode() & 0o777, 0o700);
    assert_eq!(file.metadata()?.permissions().mode() & 0o777, 0o600);
    let shared = agent.join("shared");
    fs::create_dir(&shared)?;
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o777))?;
    let err = r
        .create_with_id(
            &json!({"cwd":f.cwd,"sessionDir":shared.join("nested")}),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "unsafe_path");
    assert_eq!(shared.read_dir()?.count(), 0);
    Ok(())
}
