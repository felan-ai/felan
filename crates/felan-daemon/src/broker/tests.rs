use super::*;
use crate::{
    admission::StoreProtocol,
    host_config::{HostConfig, HostManager},
    ipc::{connect_local_ipc, listen_local_ipc},
    lifecycle::RegistryInputs,
    ownership::DaemonOwnership,
    provider::{LoadedProviders, ProviderPlan},
    server::output::Schedule,
    session_services::Unavailable,
    supervisor::BoundedDaemonLogs,
    target::DaemonTarget,
};
use felan_store::StoreOptions;
use std::os::unix::fs::PermissionsExt;
use tokio::io::{AsyncBufReadExt, BufReader};

#[test]
fn gated_form_resolution_waits_for_the_reply_or_disconnection() {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    for answered in [true, false] {
        let (queued, gate) = oneshot::channel();
        let resolution = Resolution {
            reply: Reply::Answered(json!({"kind":"form"})),
            response_queued: Some(gate),
        };
        let mut resolved = pin!(resolution.into_reply());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(resolved.as_mut().poll(&mut cx).is_pending());
        if answered {
            queued.send(()).unwrap();
        } else {
            drop(queued);
        }
        assert!(matches!(
            resolved.poll(&mut cx),
            Poll::Ready(Reply::Answered(_))
        ));
    }
}

#[test]
fn an_attachment_presents_only_the_kinds_its_client_advertised() {
    let broker = Broker::default();
    broker.attached("forms".into(), vec!["form"], None);
    broker.attached("no-forms".into(), vec!["confirm"], None);
    assert!(broker.can_present("forms", "form"));
    assert!(!broker.can_present("no-forms", "form"));
    assert!(!broker.can_present("unknown", "form"));
    broker.detached("forms");
    assert!(!broker.can_present("forms", "form"));
}

#[test]
fn acp_attachments_only_hold_the_policy_for_their_resident_tree() {
    let broker = Broker::default();
    broker.attached(
        "editor".into(),
        vec!["tool_approval"],
        Some(AcpAttachment {
            root: "root".into(),
            session: "child".into(),
        }),
    );
    assert!(broker.has_resident_acp("root", |session| session == "child"));
    assert!(!broker.has_resident_acp("root", |session| session == "root"));
    assert!(!broker.has_resident_acp("other", |_| true));
    broker.detached("editor");
    assert!(!broker.has_resident_acp("root", |_| true));
}

async fn frame(reader: &mut (impl AsyncBufReadExt + Unpin)) -> Value {
    let mut line = String::new();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap()
            > 0
    );
    felan_json::parse(&line).unwrap()
}

fn compare_frame(mut frame: Value, expected: &Value) {
    let item = frame["interaction"].as_object_mut().unwrap();
    let created = item.shift_remove("createdAt").unwrap().as_u64().unwrap();
    assert!(uuid::Uuid::parse_str(item.shift_remove("id").unwrap().as_str().unwrap()).is_ok());
    let resolved = item.shift_remove("resolvedAt").and_then(|v| v.as_u64());
    if let Some(expires) = item.shift_remove("expiresAt").and_then(|v| v.as_u64()) {
        item.insert("timeout".into(), json!(expires - created));
        if let Some(resolved) = resolved {
            item.insert("reachedDeadline".into(), json!(resolved >= expires));
        }
    }
    assert_eq!(
        felan_json::to_string(&frame),
        felan_json::to_string(expected)
    );
}

fn outcome(reply: Reply) -> Value {
    match reply {
        Reply::Answered(answer) => json!({"state":"answered","answer":answer}),
        Reply::Cancelled(reason) => json!({"state":"cancelled","reason":reason}),
        Reply::Deferred(id) => json!({"state":"deferred","interactionId":id}),
    }
}

#[tokio::test]
async fn host_forms_route_to_capable_consoles_and_expire_as_in_typescript() -> Result<()> {
    host_forms(false).await
}

#[tokio::test]
async fn threaded_host_form_waits_for_the_answer_reply() -> Result<()> {
    host_forms(true).await
}

async fn host_forms(use_workers: bool) -> Result<()> {
    let reference = felan_json::parse(include_str!("../../tests/broker/reference.json"))?;
    let root = tempfile::Builder::new()
        .prefix("felan-host-form-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let path = root.path().canonicalize()?;
    let owner = DaemonOwnership::acquire(
        &DaemonTarget {
            kind: Default::default(),
            directory: path.join("fixture"),
            namespace_id: "host-forms".into(),
            store_roots: None,
        },
        &path.join("coordinator"),
    )?;
    let store = Arc::new(Mutex::new(ControlStore::open(
        Arc::new(owner.clone()),
        Arc::new(StoreProtocol),
        StoreOptions::default(),
    )?));
    let config = HostConfig::parse(&json!({"version":1,"services":[],"extensions":[]}))?;
    let manager = HostManager {
        package: "@test/host".into(),
        version: "0.0.0".into(),
        default_config: None,
        exports: Default::default(),
        reported_digest: Default::default(),
        reported_config_digest: Default::default(),
    };
    let plan = ProviderPlan::resolve(&config, &manager, &Default::default(), &[])?;
    let mut registry = Registry::new(
        RegistryInputs {
            owner: owner.clone(),
            store: store.clone(),
            config,
            models: Arc::new(felan_models::ModelRegistry::load(
                owner.target().agent_dir(),
            )),
            providers: Arc::new(LoadedProviders::new(plan, Arc::new(Unavailable))),
            logs: Arc::new(Mutex::new(BoundedDaemonLogs::open(owner.clone(), 1024)?)),
        },
        Arc::new(|_| None),
        None,
        None,
    )?;
    if use_workers && registry.session_threads.is_none() {
        registry.session_threads = Some(crate::session_threads::SessionThreads::start(2)?);
    }
    let registry = Arc::new(registry);
    let schedule = Schedule::new();
    let (tx, mut outputs) = tokio::sync::mpsc::channel(1);
    let listener = listen_local_ipc(owner.clone(), move |conn| {
        let (_, writer) = tokio::io::split(conn);
        let out = schedule.connection(writer);
        let tx = tx.clone();
        async move {
            let _ = tx.send(out).await;
        }
    })
    .await?;
    let mut connection = BufReader::new(connect_local_ipc(owner.target()).await?);
    let out = outputs.recv().await.unwrap();
    let request = reference["frames"][0]["interaction"]["request"].clone();
    let form = UiForm::from_wire(request["form"].clone())?;
    let ui = Arc::new(SessionUi {
        entry: Default::default(),
        registry: Arc::downgrade(&registry),
        session: String::new(),
    });
    assert!(!ui.can_request(&form, Audience::Host));
    registry.console_connected("observer".into(), vec![], out.clone())?;
    assert!(!ui.can_request(&form, Audience::Host));
    registry.console_connected("console".into(), vec!["form"], out)?;
    assert!(ui.can_request(&form, Audience::Host));
    let ask = |timeout_ms, transient| {
        let (ui, request) = (ui.clone(), request.clone());
        async move {
            ui.ask(
                request,
                VocabularyRequest {
                    binding_id: String::new(),
                    signal: Default::default(),
                    audience: Audience::Host,
                    timeout_ms,
                    deferrable: None,
                    transient: Some(transient),
                },
            )
            .await
        }
    };

    let worker = registry
        .session_threads
        .as_ref()
        .map(|threads| threads.reserve("test-root"))
        .transpose()?;
    let runtime = worker.as_ref().map_or_else(
        tokio::runtime::Handle::current,
        crate::session_threads::SessionOwner::runtime,
    );
    let (probe, answer_returned) = oneshot::channel();
    let (report, pending_before_ack) = oneshot::channel();
    let question = ask(None, false);
    let answered = runtime.spawn(async move {
        let mut question = std::pin::pin!(question);
        assert!(futures::poll!(question.as_mut()).is_pending());
        answer_returned.await.unwrap();
        let resolved = futures::poll!(question.as_mut());
        report.send(resolved.is_pending()).unwrap();
        match resolved {
            std::task::Poll::Ready(result) => result,
            std::task::Poll::Pending => question.await,
        }
    });
    let waiting = frame(&mut connection).await;
    let id = waiting["interaction"]["id"].as_str().unwrap().to_owned();
    compare_frame(waiting, &reference["frames"][0]);
    assert_eq!(registry.question_counts()?, (1, 1));
    let sessions = HashMap::new();
    assert_eq!(
        registry
            .open_interaction(&id, "observer", &sessions, &[])
            .unwrap_err()
            .code,
        reference["opening"]["ineligible"]
    );
    let error = registry
        .open_interaction(&id, "console", &sessions, &["form"])
        .unwrap_err();
    assert_eq!(error.code, "unavailable");
    assert_eq!(error.message, reference["opening"]["unsupported"]);
    let request = json!({"v":1,"id":"01a3185c-5000-7000-8000-000000000001","op":"interaction.answer","params":{"interactionId":id,"answer":reference["answered"]["answer"]}});
    store
        .lock()
        .unwrap()
        .admit(&request, &registry.principal(), None)?;
    assert_eq!(
        registry
            .answer(&request, "observer", &[], oneshot::channel().1, false)
            .await
            .unwrap_err()
            .code,
        reference["ineligible"]
    );
    assert_eq!(
        registry
            .answer(&request, "console", &["form"], oneshot::channel().1, true)
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    let (queued, gate) = oneshot::channel();
    tokio::time::timeout(
        Duration::from_secs(5),
        registry.answer(&request, "console", &["form"], gate, false),
    )
    .await
    .expect("host answer must finish before the reply can be queued")?;
    compare_frame(frame(&mut connection).await, &reference["frames"][1]);
    probe.send(()).unwrap();
    assert_eq!(pending_before_ack.await.unwrap(), worker.is_some());
    if worker.is_some() {
        queued.send(()).unwrap();
    }
    assert_eq!(outcome(answered.await.unwrap()?), reference["answered"]);
    assert_eq!(store.lock().unwrap().interactions()?.len(), 1);

    let expired = tokio::spawn(ask(
        reference["frames"][2]["interaction"]["timeout"].as_u64(),
        true,
    ));
    compare_frame(frame(&mut connection).await, &reference["frames"][2]);
    compare_frame(frame(&mut connection).await, &reference["frames"][3]);
    assert_eq!(outcome(expired.await.unwrap()?), reference["expired"]);
    let detached = tokio::spawn(ask(None, true));
    compare_frame(frame(&mut connection).await, &reference["frames"][4]);
    registry.console_disconnected("console")?;
    assert_eq!(outcome(detached.await.unwrap()?), reference["detached"]);
    assert_eq!(registry.question_counts()?, (0, 0));
    assert_eq!(store.lock().unwrap().interactions()?.len(), 1);
    assert!(!ui.can_request(&form, Audience::Host));

    registry.console_disconnected("observer")?;
    drop(connection);
    listener.close().await;
    drop(worker);
    if let Some(threads) = &registry.session_threads {
        threads.stop().await?;
    }
    owner.release()?;
    Ok(())
}
