use crate::{
    ToolError, array, cancelled,
    client::{
        Attachments, SessionIo, accepted, list_recent, pending_questions, summarize, voice_state,
    },
    questions::{answer_for, spoken, voice_questions, words},
    string,
    text::{excerpt, raw_message_text, session_title},
    voice_request::{strip_voice_request, voice_request},
    watcher::SessionWatcher,
};
use felan_protocol::limits;
use felan_voice_protocol::{
    Cancellation, VoiceFocusContext, VoiceSessionState, VoiceToolCall, VoiceToolDefinition,
    VoiceTranscriptLine,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};
static TOOLS: LazyLock<Arc<[VoiceToolDefinition]>> = LazyLock::new(|| {
    serde_json::from_value::<Vec<VoiceToolDefinition>>(
        felan_json::parse(include_str!("tools.json")).expect("fixed tool definitions"),
    )
    .expect("valid tool definitions")
    .into()
});
pub fn tools() -> Arc<[VoiceToolDefinition]> {
    TOOLS.clone()
}
fn validate(value: &Value, schema: &Value, key: &str) -> Result<(), ToolError> {
    let invalid = || ToolError::new(format!("Invalid {key}."));
    match string(&schema["type"]) {
        "string" => {
            let s = value.as_str().ok_or_else(invalid)?;
            if s.contains('\0')
                || s.len()
                    > schema["maxLength"]
                        .as_u64()
                        .unwrap_or(limits::INSTRUCTIONS_BYTES as u64) as usize
                || schema
                    .get("enum")
                    .is_some_and(|e| !array(e).contains(value))
            {
                return Err(invalid());
            }
        }
        "integer" => {
            let n = value.as_f64().ok_or_else(invalid)?;
            if n.fract() != 0.
                || n.abs() > 9_007_199_254_740_991.
                || n < schema["minimum"].as_f64().unwrap_or(f64::MIN)
                || n > schema["maximum"].as_f64().unwrap_or(f64::MAX)
            {
                return Err(invalid());
            }
        }
        "array" => {
            let a = value.as_array().ok_or_else(invalid)?;
            if a.len() < schema["minItems"].as_u64().unwrap_or(0) as usize
                || schema["maxItems"]
                    .as_u64()
                    .is_some_and(|max| a.len() > max as usize)
            {
                return Err(invalid());
            }
            if schema["uniqueItems"] == true
                && a.iter().enumerate().any(|(i, v)| a[..i].contains(v))
            {
                return Err(ToolError::new(format!(
                    "Use unique option numbers in {key}."
                )));
            }
            for (i, v) in a.iter().enumerate() {
                validate(v, &schema["items"], &format!("{key}[{i}]"))?;
            }
        }
        "object" => {
            let o = value.as_object().ok_or_else(invalid)?;
            if o.keys().any(|k| schema["properties"].get(k).is_none())
                || array(&schema["required"])
                    .iter()
                    .any(|k| !o.contains_key(string(k)))
            {
                return Err(ToolError::new(format!(
                    "Missing required or unexpected {key}."
                )));
            }
            if let Some(one) = schema.get("oneOf")
                && array(one)
                    .iter()
                    .filter(|s| {
                        array(&s["required"])
                            .iter()
                            .all(|k| o.contains_key(string(k)))
                    })
                    .count()
                    != 1
            {
                return Err(ToolError::new(format!(
                    "Provide exactly one of choices or text for {key}."
                )));
            }
            for (k, v) in o {
                validate(v, &schema["properties"][k], &format!("{key}.{k}"))?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn arguments_for(call: &VoiceToolCall) -> Result<Value, ToolError> {
    let tools = tools();
    let tool = tools
        .iter()
        .find(|t| t.name == call.name)
        .ok_or_else(|| ToolError::new("Unknown voice tool."))?;
    let mut value = felan_json::parse(&call.arguments)
        .map_err(|_| ToolError::new("Invalid tool arguments JSON."))?;
    normalize_numbers(&mut value);
    validate(&value, &tool.parameters, "tool arguments")?;
    Ok(value)
}
fn string_arg<'a>(args: &'a Value, key: &str, max: usize) -> Result<Option<&'a str>, ToolError> {
    let Some(v) = args.get(key) else {
        return Ok(None);
    };
    let v = v
        .as_str()
        .filter(|v| {
            (key == "query" || !crate::text::js_trim(v).is_empty())
                && v.len() <= max
                && !v.contains('\0')
        })
        .ok_or_else(|| ToolError::new(format!("Invalid {key}.")))?;
    Ok(Some(v))
}
async fn history_messages(
    io: &dyn SessionIo,
    snapshot: &Value,
    cancel: &Cancellation,
    limit: Option<usize>,
    stop_on_user: bool,
) -> Result<Vec<Value>, ToolError> {
    let mut messages = Vec::new();
    let mut cursor: Option<String> = None;
    let mut count = 0;
    for page in 0..3 {
        cancelled(cancel)?;
        let mut params =
            json!({"revision":snapshot["revision"],"branch":snapshot["branch"],"limit":20});
        if let Some(c) = &cursor {
            params["cursor"] = json!(c);
        }
        let reply = io
            .request(
                "session.history",
                params,
                Some(string(&snapshot["session"])),
            )
            .await?;
        let stale = reply["outcome"] != "accepted" && reply["error"]["code"] == "resync_required";
        if stale && page != 0 {
            break;
        }
        let history = if stale {
            &snapshot["history"]
        } else {
            accepted(&reply)?
        };
        cancelled(cancel)?;
        for message in array(&history["entries"]).iter().rev() {
            if !matches!(message["role"].as_str(), Some("assistant" | "user")) {
                continue;
            }
            let text = raw_message_text(message);
            messages.push(json!({"role":message["role"],"text":if message["role"]=="user"{strip_voice_request(&text)}else{&text}}));
            if !excerpt(string(&messages[messages.len() - 1]["text"]), 400).is_empty() {
                count += 1;
            }
            if limit.is_some_and(|limit| count >= limit)
                || stop_on_user && message["role"] == "user"
            {
                return Ok(messages);
            }
        }
        let next = history["cursor"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if next.is_none() || next == cursor {
            break;
        }
        cursor = next;
    }
    Ok(messages)
}
pub async fn read_focus_context(
    io: &dyn SessionIo,
    snapshot: &Value,
    cancel: &Cancellation,
) -> Result<VoiceFocusContext, ToolError> {
    let mut context = VoiceFocusContext {
        session: string(&snapshot["session"]).into(),
        title: session_title(string(&snapshot["title"])),
        ask: None,
        answer: None,
    };
    for message in history_messages(io, snapshot, cancel, None, true).await? {
        if message["role"] == "assistant" {
            if context.answer.is_none() {
                let answer = excerpt(string(&message["text"]), 2400);
                context.answer = (!answer.is_empty()).then_some(answer);
            }
            continue;
        }
        let ask = excerpt(string(&message["text"]), 1200);
        context.ask = (!ask.is_empty()).then_some(ask);
        break;
    }
    Ok(context)
}
pub(crate) struct ToolContext<'a> {
    pub io: &'a dyn SessionIo,
    pub attachments: &'a mut Attachments,
    pub cwd: &'a str,
    pub full_framing: &'a mut HashMap<String, f64>,
    pub question_reads: &'a mut HashMap<String, String>,
    pub now: &'a (dyn Fn() -> f64 + Send + Sync),
    pub transcript: &'a [VoiceTranscriptLine],
    pub focus: Option<String>,
    pub focus_changed: Option<&'a (dyn Fn(Option<String>) + Send + Sync)>,
    pub watcher: Option<&'a mut SessionWatcher>,
}
impl ToolContext<'_> {
    fn set_focus(&mut self, focus: Option<String>) {
        self.focus = focus.clone();
        if let Some(changed) = self.focus_changed {
            changed(focus);
        }
    }
    fn request_for(&self, session: &str, text: &str) -> (String, bool) {
        let full = self
            .full_framing
            .get(session)
            .is_none_or(|last| (self.now)() - last >= 30. * 60_000.);
        (voice_request(text, full, self.transcript), full)
    }
    fn run_started(&mut self, snapshot: &Value, id: &str) {
        if let Some(w) = &mut self.watcher {
            w.run_started(snapshot, id);
        }
    }
}
pub(crate) async fn execute_tool(
    c: &mut ToolContext<'_>,
    call: &VoiceToolCall,
    cancel: &Cancellation,
) -> Result<Value, ToolError> {
    let args = arguments_for(call)?;
    cancelled(cancel)?;
    let explicit = string_arg(&args, "session_id", limits::ID_BYTES)?;
    match call.name.as_str() {
        "list_sessions" => {
            let query = string_arg(&args, "query", limits::INSTRUCTIONS_BYTES)?
                .map(|s| crate::text::js_trim(s).to_lowercase());
            let rows = list_recent(
                c.io,
                if query.as_ref().is_some_and(|q| !q.is_empty()) {
                    4
                } else {
                    1
                },
                cancel,
            )
            .await?;
            let values=rows.iter().filter(|r|query.as_ref().is_none_or(|q|["session","title","cwd"].iter().any(|k|string(&r[k]).to_lowercase().contains(q)))).take(20).map(|row|{let live=Attachments::read(c.io,string(&row["session"]));let summary=summarize(row,live.as_deref().filter(|s|s["revision"].as_f64().unwrap_or(0.)>=row["revision"].as_f64().unwrap_or(0.)));json!({"session_id":summary.session,"title":summary.title,"state":summary.state,"detail":summary.detail.unwrap_or_default()})}).collect::<Vec<_>>();
            return Ok(json!(values));
        }
        "focus_session" => {
            c.set_focus(explicit.map(str::to_owned));
            return Ok(json!({"session_id":explicit}));
        }
        "create_session" => {
            let text = string_arg(&args, "text", limits::INSTRUCTIONS_BYTES)?.unwrap_or_default();
            let title = string_arg(&args, "title", 400)?;
            let mut cwd = string_arg(&args, "cwd", limits::PATH_BYTES)?.map(str::to_owned);
            if cwd.is_none() {
                cwd = Some(if let Some(f) = &c.focus {
                    string(&c.attachments.attach(c.io, f).await?["cwd"]).to_owned()
                } else {
                    c.cwd.into()
                });
            }
            let cwd = cwd.unwrap_or_default();
            if felan_protocol::parse_named("AbsolutePathSchema", &json!(cwd)).is_err() {
                return Err(ToolError::new("cwd must be an absolute working directory."));
            }
            cancelled(cancel)?;
            let reply =
                c.io.request("sessions.create", json!({"cwd":cwd}), None)
                    .await?;
            let session = string(&accepted(&reply)?["sessionId"]).to_owned();
            c.set_focus(Some(session.clone()));
            let setup = async {
                cancelled(cancel)?;
                let snapshot = c.attachments.attach(c.io, &session).await?;
                if let Some(title) = title {
                    cancelled(cancel)?;
                    accepted(
                        &*c.io
                            .request("session.rename", json!({"name":title}), Some(&session))
                            .await?,
                    )?;
                }
                cancelled(cancel)?;
                let (text, full) = c.request_for(&session, text);
                let reply =
                    c.io.request("prompt", json!({"text":text}), Some(&session))
                        .await?;
                let run = string(&accepted(&reply)?["runId"]).to_owned();
                if full {
                    c.full_framing.insert(session.clone(), (c.now)());
                }
                c.run_started(&snapshot, &run);
                let live = Attachments::read(c.io, &session);
                let title = title.unwrap_or_else(|| {
                    string(
                        live.as_ref()
                            .map(|s| &s["title"])
                            .unwrap_or(&snapshot["title"]),
                    )
                });
                Ok::<_, ToolError>(json!({"session_id":session,"title":session_title(title)}))
            }
            .await;
            return setup.map_err(|e| {
                ToolError::with_data(
                    format!(
                        "Session created, but its setup or first message did not complete. {}",
                        if e.generic {
                            "Inspect the session before retrying."
                        } else {
                            &e.message
                        }
                    ),
                    json!({"session_id":session}),
                )
            });
        }
        _ => {}
    }
    let session = explicit
        .map(str::to_owned)
        .or_else(|| c.focus.clone())
        .ok_or_else(|| ToolError::new("No session is focused. Specify a session ID."))?;
    let body = string_arg(&args, "text", limits::INSTRUCTIONS_BYTES)?;
    let model = string_arg(&args, "model", limits::INSTRUCTIONS_BYTES)?;
    let snapshot = c.attachments.attach(c.io, &session).await?;
    cancelled(cancel)?;
    Ok(match call.name.as_str() {
        "read_session" => {
            let limit = args["limit"].as_u64().unwrap_or(8) as usize;
            let mut messages = history_messages(c.io, &snapshot, cancel, Some(limit), false)
                .await?
                .into_iter()
                .filter_map(|m| {
                    let text = excerpt(string(&m["text"]), 400);
                    (!text.is_empty()).then(|| json!({"role":m["role"],"text":text}))
                })
                .take(limit)
                .collect::<Vec<_>>();
            messages.reverse();
            json!({"session_id":session,"messages":messages})
        }
        "send_message" => {
            let op = if voice_state(&snapshot["run"]) == VoiceSessionState::Idle {
                "prompt"
            } else if args["delivery"] == "follow_up" {
                "follow_up"
            } else {
                "steer"
            };
            let (text, full) = c.request_for(&session, body.unwrap_or_default());
            let reply =
                c.io.request(op, json!({"text":text}), Some(&session))
                    .await?;
            let result = accepted(&reply)?;
            if full {
                c.full_framing.insert(session.clone(), (c.now)());
            }
            if let Some(id) = result["runId"].as_str() {
                c.run_started(&snapshot, id);
            }
            json!({"session_id":session,"delivery":op})
        }
        "read_question" | "answer_question" => {
            let questions = pending_questions(&snapshot);
            let question = questions
                .first()
                .ok_or_else(|| ToolError::new("No question is waiting in this session."))?;
            if questions.len() > 1 {
                return Err(ToolError::new(
                    "Multiple questions are waiting. Answer them in Felan.",
                ));
            }
            let projected = voice_questions(question)
                .ok_or_else(|| ToolError::new("This question must be answered in Felan."))?;
            if call.name == "read_question" {
                c.question_reads
                    .insert(session.clone(), string(&question["id"]).into());
                json!({"session_id":session,"questions":projected})
            } else {
                if c.question_reads
                    .get(&session)
                    .is_some_and(|id| *id != string(&question["id"]))
                {
                    return Err(ToolError::new(
                        "The waiting question changed. Call read_question again and ask the user to confirm the new choice.",
                    ));
                }
                let answer = answer_for(question, &projected, &args["answers"])?;
                accepted(
                    &*c.io
                        .request(
                            "interaction.answer",
                            json!({"interactionId":question["id"],"answer":answer}),
                            Some(&session),
                        )
                        .await?,
                )?;
                json!({"session_id":session,"answered":true})
            }
        }
        "cancel_run" => {
            if voice_state(&snapshot["run"]) == VoiceSessionState::Idle
                || snapshot["run"]["id"].as_str().is_none_or(str::is_empty)
            {
                return Err(ToolError::new("No active run in that session."));
            }
            accepted(
                &*c.io
                    .request(
                        "cancel",
                        json!({"runId":snapshot["run"]["id"]}),
                        Some(&session),
                    )
                    .await?,
            )?;
            json!({"session_id":session,"cancelled":true})
        }
        "switch_model" => {
            let models = array(&snapshot["catalog"]["models"]);
            let model = choose_model(models, model.unwrap_or_default())?;
            accepted(
                &*c.io
                    .request(
                        "set_model",
                        json!({"provider":model["provider"],"id":model["id"]}),
                        Some(&session),
                    )
                    .await?,
            )?;
            json!({"session_id":session,"model":format!("{}/{}",string(&model["provider"]),string(&model["id"]))})
        }
        _ => return Err(ToolError::new("Unknown voice tool.")),
    })
}
fn choose_model<'a>(models: &'a [Value], query: &str) -> Result<&'a Value, ToolError> {
    let reference = |m: &Value| format!("{}/{}", string(&m["provider"]), string(&m["id"]));
    let exact: Vec<_> = models
        .iter()
        .filter(|m| spoken(&reference(m)) == spoken(query))
        .collect();
    let normalized = words(query);
    let named: Vec<_> = models
        .iter()
        .filter(|m| {
            words(string(&m["id"])) == normalized || words(string(&m["label"])) == normalized
        })
        .collect();
    let matches = if !exact.is_empty() {
        exact
    } else if !named.is_empty() {
        named
    } else if !normalized.is_empty() {
        models
            .iter()
            .filter(|m| {
                words(&reference(m)).contains(&normalized)
                    || words(string(&m["label"])).contains(&normalized)
            })
            .collect()
    } else {
        Vec::new()
    };
    if matches.len() != 1 {
        let candidates = if matches.is_empty() {
            models.iter().collect::<Vec<_>>()
        } else {
            matches.clone()
        };
        return Err(ToolError::with_data(
            if matches.is_empty() {
                "No available model matches."
            } else {
                "Model name is ambiguous."
            },
            json!({"candidates":candidates.into_iter().take(20).map(reference).collect::<Vec<_>>()}),
        ));
    }
    Ok(matches[0])
}

fn normalize_numbers(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(normalize_numbers),
        Value::Object(items) => items.values_mut().for_each(normalize_numbers),
        Value::Number(n) => {
            if let Some(n) = n.as_f64()
                && n.fract() == 0.
                && n.abs() <= 9_007_199_254_740_991.
            {
                *value = json!(n as i64);
            }
        }
        _ => {}
    }
}
