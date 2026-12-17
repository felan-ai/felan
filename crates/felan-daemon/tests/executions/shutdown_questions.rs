use super::*;
use felan_extension::{
    ExtensionTool, ToolMetadata,
    ui::{RequestOptions, UiRequestResult},
};
use tokio::{io::AsyncReadExt, sync::mpsc};

type InspectCancellation = Arc<dyn Fn(&str) -> Value + Send + Sync>;

struct Question {
    results: mpsc::UnboundedSender<Value>,
    inspect_cancel: Option<InspectCancellation>,
}

#[async_trait]
impl Extension for Question {
    fn name(&self) -> &str {
        "@fixture/shutdown-question"
    }

    async fn register(&self, init: &mut Init<'_>) -> felan_extension::Result<()> {
        GateShutdown.register(init).await?;
        let ui = init.api.ui.clone();
        let results = self.results.clone();
        let inspect_cancel = self.inspect_cancel.clone();
        init.api.registration.register_tool(Arc::new(ExtensionTool {
            declaration: felan_models::Tool {
                name: "question".into(),
                description: "Ask a question.".into(),
                parameters: json!({"type":"object","properties":{}}),
                constrained_sampling: None,
            },
            label: "Question".into(),
            mode: None,
            replay: None,
            output_schema: None,
            prepare: None,
            host: init.api.actions.clone(),
            execute: Arc::new(move |_, _, signal, _, context| {
                let ui = ui.clone();
                let results = results.clone();
                let inspect_cancel = inspect_cancel.clone();
                Box::pin(async move {
                    let reference = felan_json::parse(include_str!("../ui_vocabulary/reference.json")).unwrap();
                    let form = serde_json::from_value(reference["form"].clone()).unwrap();
                    let answer = ui.start_request(form, RequestOptions {
                        signal: Some(signal.clone()),
                        deferrable: Some(true),
                        ..Default::default()
                    }).await?;
                    if let Some(inspect) = inspect_cancel {
                        signal.cancelled().await;
                        results.send(inspect(&context.session_id)).unwrap();
                        return Ok(json!({"content":[{"type":"text","text":"Cancelled"}]}).as_object().unwrap().clone());
                    }
                    let reply = answer.await?;
                    let result = if signal.is_cancelled() {
                        json!({"status":"cancelled"})
                    } else {
                        match reply {
                            UiRequestResult::Deferred { interaction_id } => json!({"status":"deferred","interactionId":interaction_id}),
                            _ => json!({"status":"other"}),
                        }
                    };
                    results.send(result.clone()).unwrap();
                    Ok(json!({"content":[{"type":"text","text":felan_json::to_string(&result)}],"details":result}).as_object().unwrap().clone())
                })
            }),
        }), ToolMetadata::default())
    }
}

async fn question_model(socket: &mut tokio::net::TcpStream) {
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    let (headers, body_len) = loop {
        let count = socket.read(&mut buffer).await.unwrap();
        assert_ne!(count, 0);
        request.extend_from_slice(&buffer[..count]);
        if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&request[..end]).unwrap();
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
        let count = socket.read(&mut buffer).await.unwrap();
        assert_ne!(count, 0);
        request.extend_from_slice(&buffer[..count]);
    }
    let chunk = json!({"id":"fixture","object":"chat.completion.chunk","created":1,"model":"fixture","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_question","type":"function","function":{"name":"question","arguments":"{}"}}]},"finish_reason":null}]});
    let done = json!({"id":"fixture","object":"chat.completion.chunk","created":1,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        felan_json::to_string(&chunk),
        felan_json::to_string(&done)
    );
    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
}

async fn force_keeps_question(fixture: Fixture) {
    timeout(Duration::from_secs(30), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let model = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            question_model(&mut socket).await;
            drop(socket);
            let (mut socket, _) = listener.accept().await.unwrap();
            respond_to_model(&mut socket, "Unexpected continuation.").await;
            panic!("a forced restart continued the interrupted tool run");
        });
        let (results, mut received) = mpsc::unbounded_channel();
        let server = Arc::new(SessionServer::new(Arc::new(move |name| {
            (name == "@fixture/shutdown-question").then(|| {
                Box::new(Question {
                    results: results.clone(),
                    inspect_cancel: None,
                }) as Box<dyn Extension>
            })
        })));
        let (daemon, mut peer) = start_questions(&fixture, &base_url, server.clone()).await;
        let (_, root) = peer
            .call("sessions.create", json!({"cwd":fixture.0}), None)
            .await;
        let root = root["sessionId"].as_str().unwrap();
        peer.call(
            "attach",
            json!({"expected":daemon.owner.identity()}),
            Some(root),
        )
        .await;
        peer.call("prompt", json!({"text":"Ask a question."}), Some(root))
            .await;
        let question = loop {
            let frame = peer.next().await;
            if frame["change"]["type"] == "interaction.requested" {
                break frame["change"]["interaction"].clone();
            }
        };
        let (entered, ready) = oneshot::channel();
        let (release, gate) = oneshot::channel();
        *SHUTDOWN_GATE.lock().unwrap() = Some((entered, gate));
        peer.call(
            "host.restart",
            json!({"expected":daemon.owner.identity(),"mode":"force"}),
            None,
        )
        .await;
        ready.await.unwrap();
        assert_eq!(received.recv().await.unwrap()["status"], "cancelled");
        let stored = server
            .reg()
            .input
            .store
            .lock()
            .unwrap()
            .interaction(question["id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(stored["state"], "deferred");
        release.send(()).unwrap();
        daemon.lifecycle.stopped().await;
        assert!(
            !model.is_finished(),
            "the model received another request before restart"
        );
        model.abort();
        let _ = model.await;
    })
    .await
    .expect("the question did not survive the forced restart");
}

#[tokio::test]
async fn force_keeps_question_with_four_threads() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::shutdown_questions::force_keeps_question_with_four_threads",
        &[("FELAN_DAEMON_THREADS", "4")],
    ) else {
        return;
    };
    force_keeps_question(fixture).await;
}

#[tokio::test]
async fn force_keeps_question_with_one_thread() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::shutdown_questions::force_keeps_question_with_one_thread",
        &[("FELAN_DAEMON_THREADS", "1")],
    ) else {
        return;
    };
    force_keeps_question(fixture).await;
}

#[tokio::test]
async fn cancel_settles_question_before_aborting_tool_with_four_threads() {
    let Some(fixture) = isolated_with_env(
        "server::thread_tests::shutdown_questions::cancel_settles_question_before_aborting_tool_with_four_threads",
        &[("FELAN_DAEMON_THREADS", "4")],
    ) else {
        return;
    };
    timeout(Duration::from_secs(30), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let model = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            question_model(&mut socket).await;
        });
        let (results, mut received) = mpsc::unbounded_channel();
        let owner = Arc::new(Mutex::new(None::<std::sync::Weak<SessionServer>>));
        let inspect_cancel = {
            let owner = owner.clone();
            Arc::new(move |session: &str| {
                let server = owner.lock().unwrap().as_ref().unwrap().upgrade().unwrap();
                let rows = server
                    .reg()
                    .input
                    .store
                    .lock()
                    .unwrap()
                    .interactions_for_session(session)
                    .unwrap();
                json!(
                    rows.iter()
                        .map(|row| row["state"].clone())
                        .collect::<Vec<_>>()
                )
            })
        };
        let server = Arc::new(SessionServer::new(Arc::new(move |name| {
            (name == "@fixture/shutdown-question").then(|| {
                Box::new(Question {
                    results: results.clone(),
                    inspect_cancel: Some(inspect_cancel.clone()),
                }) as Box<dyn Extension>
            })
        })));
        *owner.lock().unwrap() = Some(Arc::downgrade(&server));
        let (daemon, mut peer) = start_questions(&fixture, &base_url, server).await;
        let (_, root) = peer
            .call("sessions.create", json!({"cwd":fixture.0}), None)
            .await;
        let root = root["sessionId"].as_str().unwrap();
        peer.call(
            "attach",
            json!({"expected":daemon.owner.identity()}),
            Some(root),
        )
        .await;
        peer.call("prompt", json!({"text":"Ask a question."}), Some(root))
            .await;
        let question = loop {
            let frame = peer.next().await;
            if frame["change"]["type"] == "interaction.requested" {
                break frame["change"]["interaction"].clone();
            }
        };
        peer.call("cancel", json!({}), Some(root)).await;
        assert_eq!(received.recv().await.unwrap(), json!(["cancelled"]));
        let resolved = peer
            .frames
            .iter()
            .position(|frame| {
                frame["change"]["type"] == "interaction.resolved"
                    && frame["change"]["interaction"]["id"] == question["id"]
            })
            .expect("the question was not resolved");
        let completed = peer
            .frames
            .iter()
            .position(|frame| {
                frame["change"]["type"] == "message.completed"
                    && frame["change"]["message"]["role"] == "tool"
            })
            .expect("the tool did not finish");
        assert!(
            resolved < completed,
            "question resolution followed tool completion"
        );
        peer.call(
            "host.stop",
            json!({"expected":daemon.owner.identity(),"mode":"force"}),
            None,
        )
        .await;
        daemon.lifecycle.stopped().await;
        model.await.unwrap();
    })
    .await
    .expect("question cancellation did not finish");
}

async fn start_questions(
    fixture: &Fixture,
    base_url: &str,
    server: Arc<SessionServer>,
) -> (DaemonService, Peer) {
    let target = fixture.input();
    let host = fixture.0.join("host.json");
    let services = ["runtime", "session-runtime", "models"].map(|id|
        json!({"id":format!("felan.{id}"),"major":1,"use":format!("@felan-ai/felan/providers/{id}")})
    );
    std::fs::write(&host, felan_json::to_string(&json!({"version":1,"services":services,"extensions":[{"package":"@fixture/shutdown-question"}]}))).unwrap();
    let agent = target.directory.join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("settings.json"),
        br#"{"defaultProvider":"fixture","defaultModel":"fixture"}"#,
    )
    .unwrap();
    std::fs::write(agent.join("models.json"), felan_json::to_string(&json!({"providers":{"fixture":{"baseUrl":base_url,"api":"openai-completions","apiKey":"fixture","models":[{"id":"fixture"}]}}}))).unwrap();
    let (manager, factories) =
        local_installation(["@fixture/shutdown-question".into()], Default::default()).unwrap();
    let daemon = start_service(
        LaunchArgs {
            target,
            foreground: true,
            host_config: Some(host),
            replacing: None,
            provider_digest: None,
            config_digest: None,
        },
        ServiceOptions::new(manager, factories, fixture.coord()),
        server,
    )
    .await
    .unwrap();
    let mut peer = Peer {
        reader: BufReader::new(connect_local_ipc(daemon.owner.target()).await.unwrap()),
        frames: Vec::new(),
    };
    peer.call("hello", json!({"clientVersion":"fixture","protocol":1,"kind":"headless","interactionKinds":["form"],"capabilities":[],"target":daemon.owner.target().protocol_target()}), None).await;
    (daemon, peer)
}
