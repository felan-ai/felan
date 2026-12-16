use felan_agent::Clock;
use felan_engine::{AgentSession, SessionHandle, SessionOptions, prompt};
use felan_extension::{Command, ExtensionTool, Runner, ToolMetadata, hooks as h};
use felan_models::{
    AssistantMessageEvent as E, AssistantMessageEventStream, Context, InputContent, Model,
    ModelRegistry, StreamFn, StreamOptions, Tool,
};
use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};
use felan_session::{Sources, Transcript};
use futures::{FutureExt, StreamExt};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
const STAMP: i64 = 1700000000123;
struct Fixed(Arc<AtomicUsize>);
impl Sources for Fixed {
    fn session_id(&mut self) -> io::Result<String> {
        Err(io::Error::other("Expected an explicit session ID"))
    }
    fn now_ms(&mut self) -> i64 {
        STAMP
    }
    fn entry_uuid(&mut self) -> String {
        format!(
            "{:08x}-0000-4000-8000-000000000000",
            self.0.fetch_add(1, Ordering::Relaxed) + 1
        )
    }
}
impl Clock for Fixed {
    fn timestamp(&self) -> i64 {
        STAMP
    }
    fn monotonic_ms(&self) -> f64 {
        1000.
    }
}
struct Timed(Arc<ModelRegistry>);
impl StreamFn for Timed {
    fn stream(
        &self,
        m: &Model,
        c: &Context,
        o: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        let mut actual = self.0.stream(m, c, o)?;
        let (tx, rx) = AssistantMessageEventStream::channel();
        tokio::spawn(async move {
            while let Some(mut e) = actual.next().await {
                let (timestamp, duration) = match &mut e {
                    E::Start { partial }
                    | E::TextStart { partial, .. }
                    | E::TextDelta { partial, .. }
                    | E::TextEnd { partial, .. }
                    | E::ThinkingStart { partial, .. }
                    | E::ThinkingDelta { partial, .. }
                    | E::ThinkingEnd { partial, .. }
                    | E::ToolcallStart { partial, .. }
                    | E::ToolcallDelta { partial, .. }
                    | E::ToolcallEnd { partial, .. } => {
                        (&mut partial.timestamp, &mut partial.duration_ms)
                    }
                    E::Done { message, .. } => (&mut message.timestamp, &mut message.duration_ms),
                    E::Error { error, .. } => (&mut error.timestamp, &mut error.duration_ms),
                };
                *timestamp = STAMP;
                if duration.is_some() {
                    *duration = Some(0);
                }
                tx.push(e);
            }
        });
        Ok(rx)
    }
}
fn model_section(rendered: &str) -> Option<&str> {
    let start = rendered.find("<model>")?;
    let end = rendered.find("</model>")? + "</model>".len();
    rendered.get(start..end)
}
fn identity_probe(runner: &mut Runner, log: Arc<Mutex<Vec<String>>>, probe_on: bool) {
    let reg = runner.add_group("identity").unwrap();
    let get_prompt = Arc::new(Mutex::new(None));
    let saved = get_prompt.clone();
    reg.on::<h::SessionStart>(move |_, ctx| {
        *saved.lock().unwrap() = ctx.get_system_prompt.clone();
        async { Ok(None) }.boxed()
    })
    .unwrap();
    let l = log.clone();
    reg.register_command(
        "inspect_model",
        Command {
            description: None,
            handler: Arc::new(move |_, ctx| {
                let get = get_prompt.lock().unwrap().clone().unwrap();
                let value = (|| {
                    let prompt = get()?;
                    let options = ctx
                        .session_access
                        .as_ref()
                        .unwrap()
                        .system_prompt_options()?;
                    let record = json!([model_section(&prompt), options.model]);
                    l.lock().unwrap().push(felan_json::to_string(&record));
                    Ok(())
                })();
                async move { value }.boxed()
            }),
        },
    )
    .unwrap();
    reg.on::<h::BeforeAgentStart>(move |e, ctx| {
        let prompt = ctx.get_system_prompt.as_ref().unwrap()();
        let log = log.clone();
        async move {
            let record = json!([e.options().model, model_section(&prompt?)]);
            log.lock().unwrap().push(felan_json::to_string(&record));
            if let h::Trigger::User { prompt, .. } = &e.trigger {
                if !probe_on && prompt == "Read fixture" {
                    e.edit_options(|o| {
                        o.sections
                            .insert("codemode".into(), "Prompt hook section.".into())
                    });
                }
                if prompt == "Queue prompt" {
                    e.edit_options(|o| {
                        o.model = Some(h::PromptModel {
                            id: "stale".into(),
                            name: "stale".into(),
                            provider: "old".into(),
                        })
                    });
                }
            }
            Ok(None)
        }
        .boxed()
    })
    .unwrap();
}
fn probe(log: Arc<Mutex<Vec<String>>>, actions: SessionHandle) -> Runner {
    let extend = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut runner = Runner::default();
    let reg = runner.add_group("probe").unwrap();
    for name in ["structured_probe", "plain_probe"] {
        reg.register_tool(Arc::new(ExtensionTool {
            declaration: Tool {
                name: name.into(), description: name.into(),
                parameters: json!({"type":"object","properties":{}}),
                constrained_sampling: None,
            },
            label: name.into(),
            mode: None,
            replay: None,
            output_schema: (name == "structured_probe").then(|| json!({"type":"object","properties":{"word":{"type":"string"}},"required":["word"]})),
            prepare: None,
            execute: Arc::new(|_, _, _, _, _| async { Err("Projection probes are never called".into()) }.boxed()),
            host: Arc::new(actions.clone()),
        }), ToolMetadata {default_active: Some(false), ..Default::default()}).unwrap();
    }
    let l = log.clone();
    reg.on::<h::SessionStart>(move |_, ctx| {
        let l = l.clone();
        async move {
            let all = ctx.session_access.as_ref().unwrap().all_tools()?;
            let selected = all
                .iter()
                .filter_map(|tool| {
                    let name = &tool.tool.declaration().name;
                    if !name.ends_with("_probe") {
                        return None;
                    }
                    let mut projected = json!({"name":name});
                    if let Some(schema) = tool.tool.output_schema() {
                        projected["outputSchema"] = schema.clone();
                    }
                    Some(projected)
                })
                .collect::<Vec<_>>();
            l.lock().unwrap().extend([
                "session_start".into(),
                felan_json::to_string(&json!(selected)),
            ]);
            Ok(None)
        }
        .boxed()
    })
    .unwrap();
    reg.on::<h::Input>(|e, _| {
        async move {
            Ok(Some(h::InputReply::Transform {
                text: format!("{}!", e.text),
                images: None,
            }))
        }
        .boxed()
    })
    .unwrap();
    let gate = extend.clone();
    reg.on::<h::AgentBeforeSettle>(move |_, _| {
        let reply = gate
            .swap(false, Ordering::Relaxed)
            .then(|| h::BoundaryReply {
                entries: Some(vec![h::BoundaryDraft::CustomMessage {
                    message: h::CustomMessage {
                        custom_type: "more".into(),
                        content: InputContent::Text("Continue".into()),
                        display: false,
                        details: None,
                    },
                }]),
                should_continue: Some(true),
            });
        async move { Ok(reply) }.boxed()
    })
    .unwrap();
    reg.on::<h::BeforeAgentStart>(move |e, _| {
        let force =
            matches!(&e.trigger,h::Trigger::User{prompt,..}if prompt.contains("<skill name="));
        extend.store(force, Ordering::Relaxed);
        async move {
            e.edit_options(|o| o.sections.insert("probe".into(), "Only the test.".into()));
            Ok(Some(h::BeforeAgentReply {
                system_prompt: force.then(|| "Forced prompt.".into()),
                message: Some(h::CustomMessage {
                    custom_type: "oracle".into(),
                    content: InputContent::Text("Hidden note".into()),
                    display: false,
                    details: Some(json!({"x":1})),
                }),
            }))
        }
        .boxed()
    })
    .unwrap();
    let l = log.clone();
    reg.on::<h::BeforeProviderRequest>(|e, _| {
        e.payload["user"] = json!("probe");
        async { Ok(None) }.boxed()
    })
    .unwrap();
    reg.on::<h::MessageEnd>(|e, _| {
        let v =
            if e.message["role"] == "user" && e.message["content"][0]["text"] == "Resume prompt!" {
                let mut m = e.message.clone();
                m["content"] = json!([{"type":"text","text":"Edited prompt."}]);
                Some(m)
            } else {
                None
            };
        async move { Ok(v) }.boxed()
    })
    .unwrap();
    reg.on::<h::ToolCall>(move |e, _| {
        l.lock()
            .unwrap()
            .push(format!("tool_call:{}", e.tool.tool_name));
        e.input.insert("path".into(), json!("AGENTS.md"));
        async { Ok(None) }.boxed()
    })
    .unwrap();
    let l = log.clone();
    reg.on::<h::ToolResult>(move |e, _| {
        l.lock().unwrap().push(format!(
            "tool_result:{}:{}:{}",
            e.tool.tool_name,
            e.input["path"].as_str().unwrap(),
            json!(e.content)[0]["text"].as_str().unwrap()
        ));
        async {
            Ok(Some(h::ToolResultReply {
                content: Some(
                    serde_json::from_value(json!([{"type":"text","text":"Probe read."}])).unwrap(),
                ),
                ..Default::default()
            }))
        }
        .boxed()
    })
    .unwrap();
    reg.on::<h::AgentSettled>(move |_, _| {
        log.lock().unwrap().push("agent_settled".into());
        async { Ok(None) }.boxed()
    })
    .unwrap();
    runner
}
async fn server(
    s: TcpListener,
    replies: Vec<Value>,
    gates: tokio::sync::mpsc::Sender<tokio::sync::oneshot::Sender<()>>,
) -> Vec<String> {
    let gated = replies.iter().any(Value::is_null);
    let mut requests = vec![];
    for reply in replies {
        let (mut socket, _) = s.accept().await.unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut len = None;
        loop {
            let mut l = String::new();
            assert_ne!(reader.read_line(&mut l).await.unwrap(), 0);
            if l == "\r\n" {
                break;
            }
            if let Some((_, n)) = l
                .split_once(':')
                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            {
                len = Some(n.trim().parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; len.unwrap()];
        reader.read_exact(&mut body).await.unwrap();
        requests.push(String::from_utf8(body).unwrap());
        if gated && matches!(requests.len(), 4 | 7) {
            let (tx, rx) = tokio::sync::oneshot::channel();
            gates.send(tx).await.unwrap();
            rx.await.unwrap();
        }
        if reply.is_null() {
            continue;
        }
        let sse = reply.as_str().unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            sse.len()
        );
        socket.write_all(header.as_bytes()).await.unwrap();
        socket.write_all(sse.as_bytes()).await.unwrap();
    }
    requests
}
fn parse(s: &str) -> Value {
    felan_json::parse(s).unwrap()
}
fn compare_json(path: &str, actual: &Value, expected: &Value) {
    match (actual, expected) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                assert!(a.contains_key(k), "missing {path}/{k}");
                compare_json(&format!("{path}/{k}"), &a[k], v);
            }
            assert_eq!(
                a.len(),
                b.len(),
                "extra keys at {path}: {:?}",
                a.keys().filter(|k| !b.contains_key(*k)).collect::<Vec<_>>()
            );
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path} length");
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                compare_json(&format!("{path}/{i}"), x, y);
            }
        }
        _ => assert_eq!(
            felan_json::to_string(actual),
            felan_json::to_string(expected),
            "{path}"
        ),
    }
}
/// Pi hands listeners one live message, so a recorded streaming event already shows content from
/// provider chunks that arrived after it. Rust events hold the message as of the event. The
/// deltas, the final message and the transcript are still compared.
fn without_streaming_snapshots(mut events: Value) -> Value {
    for event in events.as_array_mut().into_iter().flatten() {
        if event["type"] == "message_update" {
            let fields = event.as_object_mut().unwrap();
            fields.shift_remove("message");
            if let Some(inner) = fields
                .get_mut("assistantMessageEvent")
                .and_then(Value::as_object_mut)
            {
                inner.shift_remove("partial");
            }
        }
    }
    events
}
struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[tokio::test]
async fn original_sessions() {
    let f = parse(include_str!("oracle.json"));
    let cwd = Path::new(f["cwd"].as_str().unwrap());
    let root = cwd.parent().unwrap();
    fs::create_dir(root).expect("Exclusive fixed fixture directory");
    let _dir = Dir(root.into());
    fs::create_dir(cwd).unwrap();
    let a = root.join("agent");
    fs::create_dir(&a).unwrap();
    fs::write(cwd.join("fixture.txt"), "A violet bicycle.\n").unwrap();
    for case in f["sessions"].as_array().unwrap() {
        let probe_on = case["probe"] == true;
        let id = if probe_on { "probe" } else { "plain" };
        if probe_on {
            fs::write(cwd.join("SKILL.md"), f["skillFile"].as_str().unwrap()).unwrap();
            fs::write(cwd.join("AGENTS.md"), "Use the fixture.\n").unwrap();
        }
        let sock = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let spec = json!({"providers":{"m1":{"api":"openai-completions","apiKey":"fixture-only","baseUrl":format!("http://{}/v1",sock.local_addr().unwrap()),"models":[f["spec"].clone(),f["reasoningSpec"].clone()]}}});
        fs::write(a.join("models.json"), felan_json::to_string(&spec)).unwrap();
        let (tx, mut gates) = tokio::sync::mpsc::channel(1);
        let serving = tokio::spawn(server(
            sock,
            case["replies"].as_array().unwrap().clone(),
            tx,
        ));
        let registry = Arc::new(ModelRegistry::load(&a));
        let rt = Arc::new(
            HostAgentRuntime::new(
                cwd,
                HostAgentRuntimeOptions::new(root.join("session"), a.clone()),
            )
            .unwrap(),
        );
        let log = Arc::new(Mutex::new(vec![]));
        let serial = Arc::new(AtomicUsize::new(0));
        let mut file = None::<PathBuf>;
        let mut outputs = vec![];
        for phase in case["phases"].as_array().unwrap() {
            let source = Box::new(Fixed(serial.clone()));
            let t = if let Some(path) = &file {
                Transcript::open_with(path, None, None, &a, source).unwrap()
            } else {
                Transcript::create_with(
                    cwd,
                    &root.join("sessions"),
                    felan_session::SessionOptions {
                        id: Some(id.into()),
                        ..Default::default()
                    },
                    source,
                )
                .unwrap()
            };
            file = t.session_file().map(Path::to_owned);
            let mut o = SessionOptions::new(rt.clone(), t, registry.clone());
            o.clock = Some(Arc::new(Fixed(serial.clone())));
            o.stream_fn = Some(Arc::new(Timed(registry.clone())));
            o.settings = f["settings"].clone();
            if probe_on {
                o.skill_paths = vec![cwd.join("SKILL.md")];
                let sequence = serial.clone();
                o.preview_sources = Arc::new(move || Box::new(Fixed(sequence.clone())));
                o.append_system_prompt = vec![" ".into(), "  Appended.  ".into()];
                o.runner = probe(log.clone(), o.actions.clone());
            }
            identity_probe(&mut o.runner, log.clone(), probe_on);
            let session = AgentSession::create(o).await.unwrap();
            let events = Arc::new(Mutex::new(vec![]));
            let sink = events.clone();
            session.subscribe(Arc::new(move |e| sink.lock().unwrap().push(e.clone())));
            let text = phase["prompt"].as_str().unwrap();
            if text == "Queue prompt" {
                session
                    .set_model(registry.find("m1", "reason").unwrap().clone(), false)
                    .await
                    .unwrap();
                session.set_thinking_level("high", false).await.unwrap();
                session.prompt("/inspect_model").await.unwrap();
            }
            let submit = session.prompt(text);
            let action = async {
                if matches!(text, "Queue prompt" | "Abort prompt") {
                    let send = gates.recv().await.unwrap();
                    if text == "Queue prompt" {
                        session.steer("A steering message").await.unwrap();
                        session.follow_up("A follow up").await.unwrap();
                    } else {
                        session.abort().await;
                    }
                    send.send(()).unwrap();
                }
            };
            let (r, _) = tokio::join!(submit, action);
            r.unwrap();
            let text = fs::read_to_string(file.as_ref().unwrap()).unwrap();
            outputs.push((events.lock().unwrap().clone(), text));
            session.shutdown(h::ShutdownReason::Quit, None).await;
        }
        let requests = serving.await.unwrap();
        assert_eq!(requests.len(), case["requests"].as_array().unwrap().len());
        for (n, s) in requests.iter().enumerate() {
            let expected = case["requests"][n].as_str().unwrap();
            if s != expected {
                let byte = s
                    .bytes()
                    .zip(expected.bytes())
                    .position(|(a, b)| a != b)
                    .unwrap_or(s.len().min(expected.len()));
                panic!(
                    "{id} request {n} differs at byte {byte}: actual {:?}, expected {:?}",
                    s.get(byte..)
                        .unwrap_or("")
                        .chars()
                        .take(90)
                        .collect::<String>(),
                    expected
                        .get(byte..)
                        .unwrap_or("")
                        .chars()
                        .take(90)
                        .collect::<String>()
                );
            }
        }
        assert_eq!(json!(*log.lock().unwrap()), case["hooks"]);
        for (n, (events, text)) in outputs.iter().enumerate() {
            let p = &case["phases"][n];
            let actual: Vec<_> = text.lines().map(parse).collect();
            let expected: Vec<_> = p["transcript"]
                .as_str()
                .unwrap()
                .lines()
                .map(parse)
                .collect();
            compare_json("transcript", &json!(actual), &json!(expected));
            compare_json(
                "event",
                &without_streaming_snapshots(json!(events)),
                &without_streaming_snapshots(p["events"].clone()),
            );
            let expected_text = p["transcript"].as_str().unwrap();
            if text != expected_text {
                let n = text
                    .bytes()
                    .zip(expected_text.bytes())
                    .position(|(a, b)| a != b)
                    .unwrap_or(text.len().min(expected_text.len()));
                panic!(
                    "transcript {id} differs at byte {n}: {:?} vs {:?}",
                    text.get(n..)
                        .unwrap_or("")
                        .chars()
                        .take(100)
                        .collect::<String>(),
                    expected_text
                        .get(n..)
                        .unwrap_or("")
                        .chars()
                        .take(100)
                        .collect::<String>()
                );
            }
        }
    }
}
fn repository_text(path: &str) -> &'static str {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    Box::leak(std::fs::read_to_string(path).unwrap().into_boxed_str())
}
#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn reference_system_prompt() {
    let r = parse(
        repository_text("migration/session-cases/reference/s01/provider-requests.jsonl")
            .lines()
            .next()
            .unwrap(),
    );
    let body = parse(r["body"].as_str().unwrap());
    let full = body["messages"][0]["content"].as_str().unwrap();
    let (start, end) = (
        full.find("<addendum>").unwrap(),
        full.find("</addendum>\n\n").unwrap() + "</addendum>\n\n".len(),
    );
    let independent = format!("{}{}", &full[..start], &full[end..]);
    let f = parse(include_str!("oracle.json"));
    let mut model = f["spec"].clone();
    model["provider"] = json!(f["settings"]["defaultProvider"]);
    model["api"] = json!("openai-completions");
    model["baseUrl"] = json!("http://127.0.0.1/v1");
    let model: Model = serde_json::from_value(model).unwrap();
    assert_eq!(model.id, f["settings"]["defaultModel"]);
    let fixture = parse(repository_text(
        "migration/session-cases/reference/s01/fixture.json",
    ));
    let o = h::PromptOptions {
        cwd: format!("{}/work", fixture["root"].as_str().unwrap()),
        custom_prompt: Some(prompt::PREAMBLE.into()),
        model: Some((&model).into()),
        ..Default::default()
    };
    assert_eq!(prompt::render(&o).unwrap(), independent);

    let rt = HostAgentRuntime::new(&o.cwd, HostAgentRuntimeOptions::new(&o.cwd, &o.cwd)).unwrap();
    let registry =
        felan_engine::tools::registry(Arc::new(rt), model.clone(), &Runner::default(), &[]);
    let decls = registry
        .values()
        .map(|t| t.tool.declaration().clone())
        .collect::<Vec<_>>();
    let msg = json!({"role":"system","sections":prompt::sections(&o).unwrap(),"content":"","toolsAdded":decls,"timestamp":STAMP});
    let ctx = Context {
        messages: vec![serde_json::from_value(msg).unwrap()],
        ..Default::default()
    };
    let request = felan_models::build_request(&model, &ctx, &Default::default()).unwrap();
    assert_eq!(request["messages"][0]["content"], independent);
    let coding = request["tools"].as_array().unwrap();
    let matching: Vec<_> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| {
            t["function"]["name"] != "bash"
                && coding
                    .iter()
                    .any(|c| c["function"]["name"] == t["function"]["name"])
        })
        .collect();
    assert_eq!(
        matching,
        coding
            .iter()
            .filter(|c| c["function"]["name"] != "bash")
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn tree_hooks_observe_the_resolved_destination() {
    let fixture = parse(include_str!("tree.json"));
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let agent = root.path().join("agent");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&agent).unwrap();
    let transcript = Transcript::in_memory_with(
        &work,
        Default::default(),
        fixture["entries"].as_array().unwrap().clone(),
        Box::new(felan_session::SystemSources),
    )
    .unwrap();
    let rt = Arc::new(
        HostAgentRuntime::new(
            &work,
            HostAgentRuntimeOptions::new(root.path().join("session"), agent.clone()),
        )
        .unwrap(),
    );
    let mut options = SessionOptions::new(rt, transcript, Arc::new(ModelRegistry::load(&agent)));
    let reg = options.runner.add_group("tree-probe").unwrap();
    let before = Arc::new(Mutex::new(Value::Null));
    let after = Arc::new(Mutex::new(Value::Null));
    let capture = before.clone();
    reg.on::<h::SessionBeforeTree>(move |event, _| {
        let p = &event.preparation;
        let entries = p.entries_to_summarize.iter().map(|e| &e["id"]).collect::<Vec<_>>();
        *capture.lock().unwrap() = json!({"target":p.target_id,"old":p.old_leaf_id,"common":p.common_ancestor_id,"entries":entries});
        async { Ok(None) }.boxed()
    }).unwrap();
    let capture = after.clone();
    reg.on::<h::SessionTree>(move |event, _| {
        *capture.lock().unwrap() = json!({"old":event.old_leaf_id,"leaf":event.new_leaf_id});
        async { Ok(None) }.boxed()
    })
    .unwrap();
    let session = AgentSession::create(options).await.unwrap();
    let active_tools = vec!["read".to_owned()];
    session.apply_tools(&active_tools);
    for case in fixture["cases"].as_array().unwrap() {
        let target = case["target"].as_str().unwrap();
        assert!(session.navigate_tree(target, false).await.unwrap());
        assert_eq!(session.active_tools(), active_tools, "{target}");
        assert_eq!(
            std::mem::take(&mut *before.lock().unwrap()),
            case["before"],
            "{target}"
        );
        assert_eq!(
            std::mem::take(&mut *after.lock().unwrap()),
            case["after"],
            "{target}"
        );
        assert_eq!(
            session.read_transcript(|t| json!(t.leaf_id())),
            case["leaf"],
            "{target}"
        );
    }
}
