use super::*;
use async_trait::async_trait;
use felan_voice_protocol::{Cancellation, VoiceSessions, VoiceToolCall};
use indexmap::{IndexMap, IndexSet};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Default)]
struct ScriptState {
    sessions: IndexMap<String, Arc<Value>>,
    bindings: IndexSet<String>,
    expected: VecDeque<Value>,
    peak: usize,
    flags: Value,
}
struct ScriptIo {
    state: Mutex<ScriptState>,
    now: Arc<AtomicU64>,
}
impl ScriptIo {
    fn effect(&self, mut event: Value) -> Result<Arc<Value>, ToolError> {
        let mut state = self.state.lock().unwrap();
        let expected = state
            .expected
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected I/O {event}"));
        let mut expected_event = expected.clone();
        expected_event
            .as_object_mut()
            .unwrap()
            .shift_remove("response");
        expected_event
            .as_object_mut()
            .unwrap()
            .shift_remove("error");
        assert_eq!(
            felan_protocol::to_string(&event),
            felan_protocol::to_string(&expected_event),
            "I/O request"
        );
        if expected.get("error").is_some() {
            return Err(ToolError {
                message: string(&expected["error"]).into(),
                ..ToolError::transport()
            });
        }
        let reply = expected["response"].clone();
        let id = string(&event["session"]).to_owned();
        match string(&event["kind"]) {
            "attach" => {
                state
                    .sessions
                    .insert(id.clone(), Arc::new(reply["result"]["snapshot"].clone()));
                state.bindings.insert(id);
                state.peak = state.peak.max(state.bindings.len());
            }
            "detach" => {
                state.bindings.shift_remove(&id);
            }
            "request" if reply["outcome"] == "accepted" && !id.is_empty() => {
                let mut patch = json!({});
                let snapshot = state.sessions.get(&id).cloned().unwrap();
                match string(&event["op"]) {
                    "session.rename" => patch["title"] = event["params"]["name"].clone(),
                    "prompt" => {
                        let run = string(&reply["result"]["runId"]);
                        let mut entries = array(&snapshot["history"]["entries"]).to_vec();
                        let message = |id: String, role: &str, text: &str| json!({"id":id,"entryId":id,"role":role,"content":[{"type":"text","text":text}],"timestamp":self.now.load(Ordering::SeqCst)});
                        entries.push(message(
                            format!("{run}-user"),
                            "user",
                            string(&event["params"]["text"]),
                        ));
                        if state.flags["finishImmediately"] == true {
                            entries.push(message(
                                format!("{run}-assistant"),
                                "assistant",
                                "Fast result.",
                            ));
                        }
                        patch["run"] = json!({"id":run,"state":if state.flags["finishImmediately"]==true{"idle"}else{"running"}});
                        patch["history"] = snapshot["history"].clone();
                        patch["history"]["entries"] = json!(entries);
                    }
                    "interaction.answer" => {
                        patch["interactions"] = json!(
                            array(&snapshot["interactions"])
                                .iter()
                                .filter(|i| i["id"] != event["params"]["interactionId"])
                                .collect::<Vec<_>>()
                        );
                    }
                    _ => {}
                }
                if !patch.as_object().unwrap().is_empty() {
                    let mut next = (*snapshot).clone();
                    next["revision"] = json!(next["revision"].as_u64().unwrap() + 1);
                    for (k, v) in patch.as_object().unwrap() {
                        next[k] = v.clone();
                    }
                    state.sessions.insert(id, Arc::new(next));
                }
            }
            _ => {}
        }
        event["response"] = reply.clone();
        Ok(Arc::new(reply))
    }
}
#[async_trait]
impl SessionIo for ScriptIo {
    async fn request(
        &self,
        op: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Arc<Value>, ToolError> {
        let mut event = json!({"kind":"request","op":op,"params":params});
        if let Some(s) = session {
            event["session"] = json!(s);
        }
        self.effect(event)
    }
    async fn attach(&self, session: &str) -> Result<Arc<Value>, ToolError> {
        self.effect(json!({"kind":"attach","session":session}))
    }
    async fn detach(&self, session: &str) -> Result<Arc<Value>, ToolError> {
        self.effect(json!({"kind":"detach","session":session}))
    }
    fn snapshot(&self, session: &str) -> Option<Attachment> {
        let s = self.state.lock().unwrap();
        s.bindings.contains(session).then(|| Attachment {
            live: s.flags["offline"] != true,
            snapshot: s.sessions.get(session).cloned(),
        })
    }
}
fn cases() -> Value {
    felan_json::parse(include_str!("session-cases.json")).unwrap()
}
async fn replay(index: usize) {
    let source = cases();
    let case = &source["cases"][index];
    let initial = &case["initial"];
    let now = Arc::new(AtomicU64::new(initial["now"].as_u64().unwrap()));
    let io = Arc::new(ScriptIo {
        state: Mutex::new(ScriptState {
            sessions: array(&initial["sessions"])
                .iter()
                .map(|s| {
                    (
                        string(&s["snapshot"]["session"]).to_owned(),
                        Arc::new(s["snapshot"].clone()),
                    )
                })
                .collect(),
            flags: initial["flags"].clone(),
            ..Default::default()
        }),
        now: now.clone(),
    });
    let mut options = SessionsOptions::new(io.clone(), string(&initial["cwd"]));
    options.focus = initial["focus"].as_str().map(str::to_owned);
    let read_now = now.clone();
    options.now = Arc::new(move || read_now.load(Ordering::SeqCst) as f64);
    let voice = Sessions::new(options);
    let watcher_mode = case["kind"] == "watcher";
    let mut watcher = watcher::SessionWatcher::default();
    watcher.reset(now.load(Ordering::SeqCst) as f64);
    let mut attachments = client::Attachments::default();
    let mut full_framing = HashMap::new();
    let mut question_reads = HashMap::new();
    let mut focus = initial["focus"].as_str().map(str::to_owned);
    for (number, action) in array(&case["actions"]).iter().enumerate() {
        let input = &action["input"];
        let expected = &action["expected"];
        io.state.lock().unwrap().expected = array(&expected["io"]).iter().cloned().collect();
        let cancel = Cancellation::new();
        if input["aborted"] == true {
            cancel.cancel();
        }
        let mut output = None;
        let mut error = None;
        match string(&input["op"]) {
            "tool" => {
                let call = VoiceToolCall {
                    call_id: "call".into(),
                    name: string(&input["name"]).into(),
                    arguments: string(&input["arguments"]).into(),
                };
                let transcript: Vec<felan_voice_protocol::VoiceTranscriptLine> =
                    serde_json::from_value(input.get("transcript").cloned().unwrap_or(json!([])))
                        .unwrap();
                output = Some(if !watcher_mode {
                    felan_json::parse(&voice.execute(call, cancel.clone(), &transcript).await)
                        .unwrap()
                } else {
                    let clock = || now.load(Ordering::SeqCst) as f64;
                    let mut c = tools::ToolContext {
                        io: io.as_ref(),
                        attachments: &mut attachments,
                        cwd: string(&initial["cwd"]),
                        full_framing: &mut full_framing,
                        question_reads: &mut question_reads,
                        now: &clock,
                        transcript: &transcript,
                        focus: focus.clone(),
                        focus_changed: None,
                        watcher: Some(&mut watcher),
                    };
                    let result = tools::execute_tool(&mut c, &call, &cancel).await;
                    focus = c.focus;
                    for id in attachments.ids() {
                        if !watcher.keep(io.as_ref(), &id) {
                            attachments.detach(io.as_ref(), &id).await;
                        }
                    }
                    result.unwrap_or_else(|e| e.output(&cancel))
                });
            }
            "poll" => {
                now.fetch_add(input["advance"].as_u64().unwrap_or(2500), Ordering::SeqCst);
                match watcher
                    .poll(io.as_ref(), &mut attachments, focus.as_deref(), &cancel)
                    .await
                {
                    Ok(result) => output = Some(serde_json::to_value(result).unwrap()),
                    Err(e) => {
                        error = Some(json!(if cancel.is_cancelled() {
                            "This operation was aborted"
                        } else {
                            &e.message
                        }))
                    }
                }
            }
            "update" => {
                let id = string(&input["session"]);
                let mut s = io.state.lock().unwrap();
                let mut snapshot = (**s.sessions.get(id).unwrap()).clone();
                snapshot["revision"] = json!(snapshot["revision"].as_u64().unwrap() + 1);
                for (k, v) in input["patch"].as_object().unwrap() {
                    snapshot[k] = v.clone();
                }
                s.sessions.insert(id.into(), Arc::new(snapshot));
            }
            "add" => {
                let id = string(&input["session"]);
                let mut snapshot = source["cases"][0]["initial"]["sessions"][0]["snapshot"].clone();
                snapshot["session"] = json!(id);
                snapshot["root"] = json!(id);
                for (k, v) in input["patch"].as_object().unwrap() {
                    snapshot[k] = v.clone();
                }
                io.state
                    .lock()
                    .unwrap()
                    .sessions
                    .insert(id.into(), Arc::new(snapshot));
            }
            "remove" => {
                io.state
                    .lock()
                    .unwrap()
                    .sessions
                    .shift_remove(string(&input["session"]));
            }
            "flags" => {
                let mut s = io.state.lock().unwrap();
                for (k, v) in input["values"].as_object().unwrap() {
                    s.flags[k] = v.clone();
                }
            }
            "clock" => now.store(input["now"].as_u64().unwrap(), Ordering::SeqCst),
            "focus" => {
                let f = input["session"].as_str().map(str::to_owned);
                if watcher_mode {
                    focus = f
                } else {
                    voice.set_focus(f)
                }
            }
            "focus_context" => {
                if !watcher_mode {
                    output = voice
                        .focus_context(cancel.clone())
                        .await
                        .unwrap()
                        .map(|v| serde_json::to_value(v).unwrap());
                } else {
                    if let Some(f) = &focus
                        && !cancel.is_cancelled()
                        && let Ok(snapshot) = attachments.attach(io.as_ref(), f).await
                    {
                        output = tools::read_focus_context(io.as_ref(), &snapshot, &cancel)
                            .await
                            .ok()
                            .map(|v| serde_json::to_value(v).unwrap());
                    }
                    for id in attachments.ids() {
                        if !watcher.keep(io.as_ref(), &id) {
                            attachments.detach(io.as_ref(), &id).await;
                        }
                    }
                }
            }
            "delivered" => watcher.delivered(string(&input["id"])),
            "reset" => watcher.reset(now.load(Ordering::SeqCst) as f64),
            "close" => {
                if watcher_mode {
                    for id in attachments.ids() {
                        attachments.detach(io.as_ref(), &id).await;
                    }
                } else {
                    voice.close().await.unwrap();
                }
            }
            other => panic!("unhandled action {other}"),
        }
        let label = format!("{} action {number} {input}", string(&case["name"]));
        assert_eq!(output.as_ref(), expected.get("output"), "{label}");
        assert_eq!(error.as_ref(), expected.get("error"), "{label}");
        assert_eq!(
            json!(if watcher_mode {
                focus.clone()
            } else {
                voice.focus()
            }),
            expected["focus"],
            "{label}"
        );
        let s = io.state.lock().unwrap();
        assert!(
            s.expected.is_empty(),
            "{label} unused I/O {}",
            json!(s.expected)
        );
        assert_eq!(
            json!(s.bindings.iter().collect::<Vec<_>>()),
            expected["bindings"],
            "{label}"
        );
        assert_eq!(json!(s.peak), expected["peak"], "{label}");
    }
}
macro_rules! oracle{($($name:ident:$n:literal),*$(,)?)=>{$(#[tokio::test]async fn $name(){replay($n).await;})*};}
oracle! {validation:0,list_bounds:1,create:2,delivery:3,framing_boundary:4,framing_accepted:5,transcript:6,history:7,focus_history:8,focus_strip:9,focus_errors:10,stale_question:11,select_question:12,confirm_input:13,form_question:14,question_bounds:15,answer_validation:16,protected_questions:17,models:18,watcher_lifecycle:19,watcher_error:20,watcher_length:21,watcher_aborted:22,watcher_stop:23,watcher_notices:24,watcher_fast_run:25,watcher_cap:26,watcher_focus:27,watcher_children:28,watcher_progress:29,watcher_excluded:30,watcher_fifo:31,numeric_arguments:32}
#[test]
fn text_vectors() {
    let source = felan_json::parse(include_str!("text-cases.json")).unwrap();
    for case in array(&source["cases"]) {
        let args = &case["args"];
        let output = match string(&case["function"]) {
            "excerpt" => json!(text::excerpt(
                string(&args[0]),
                args[1].as_u64().unwrap() as usize
            )),
            "sessionTitle" => json!(text::session_title(string(&args[0]))),
            "rawMessageText" => json!(text::raw_message_text(&args[0])),
            "messageText" => json!(text::message_text(
                &args[0],
                args[1].as_u64().unwrap() as usize
            )),
            "questionText" => json!(text::question_text(&args[0])),
            "voiceQuestions" => questions::voice_questions(&args[0]).unwrap_or(Value::Null),
            "voiceRequest" => json!(voice_request::voice_request(
                string(&args[0]),
                args[1] == true,
                &serde_json::from_value::<Vec<_>>(args.get(2).cloned().unwrap_or(json!([])))
                    .unwrap()
            )),
            "stripVoiceRequest" => json!(voice_request::strip_voice_request(string(&args[0]))),
            other => panic!("unknown {other}"),
        };
        assert_eq!(output, case["expected"], "{}", case["name"]);
    }
}
#[test]
fn definitions_match() {
    let expected = felan_json::parse(include_str!("tool-definitions.json")).unwrap();
    assert_eq!(
        serde_json::to_value(tools::tools().as_ref()).unwrap(),
        expected["tools"]
    );
}

#[test]
#[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
fn original_recordings_match() {
    let output = std::process::Command::new("node")
        .arg("tests/record.mjs")
        .arg("--check")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
