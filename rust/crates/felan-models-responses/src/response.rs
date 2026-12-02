use crate::{
    arguments::Arguments,
    endpoint::{AZURE, CODEX},
    history::{arr, s},
};
use felan_models::{
    AssistantMessage as Msg, AssistantMessageEvent as E, AssistantRole, ContentBlock as B,
    EventSender, Model, StopReason as R, Usage,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
enum Input {
    Json(Box<Arguments>),
    Custom {
        key: String,
        input: String,
        unsent: String,
        started: bool,
        closed: bool,
    },
}
struct Slot {
    index: usize,
    input: Option<Input>,
}
pub(crate) struct Response<'a> {
    pub message: Msg,
    sender: &'a EventSender,
    model: &'a Model,
    started: Instant,
    terminal: bool,
    slots: HashMap<Option<i64>, Slot>,
    unfinished: BTreeSet<usize>,
    reasoning: HashMap<String, usize>,
    pub grammar: HashMap<String, String>,
    tier: Option<&'a str>,
}
fn timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
pub(crate) fn cost(u: &mut Usage, m: &Model) {
    let size = u.input + u.cache_read + u.cache_write;
    let r = &m.cost;
    let (i, o, read, write) = r
        .tiers
        .iter()
        .flatten()
        .filter(|t| size > t.input_tokens_above)
        .reduce(|best, t| {
            if t.input_tokens_above > best.input_tokens_above {
                t
            } else {
                best
            }
        })
        .map(|t| (t.input, t.output, t.cache_read, t.cache_write))
        .unwrap_or((r.input, r.output, r.cache_read, r.cache_write));
    let c = &mut u.cost;
    c.input = i / 1e6 * u.input;
    let images = if r.image_output.is_some() {
        u.output.min(u.image_output.unwrap_or(u.output))
    } else {
        0.
    };
    c.output = (o * (u.output - images) + r.image_output.unwrap_or(0.) * images) / 1e6;
    c.cache_read = read / 1e6 * u.cache_read;
    let long = u.cache_write1h.unwrap_or(0.);
    c.cache_write = (write * (u.cache_write - long) + i * 2. * long) / 1e6;
    c.total = c.input + c.output + c.cache_read + c.cache_write;
    c.total_from_provider = Some(false);
}
impl<'a> Response<'a> {
    pub fn new(
        model: &'a Model,
        sender: &'a EventSender,
        level: Option<String>,
        tier: Option<&'a str>,
    ) -> Self {
        Self {
            message: Msg {
                role: AssistantRole::Assistant,
                api: model.api.clone(),
                provider: model.provider.clone(),
                model: model.id.clone(),
                content: vec![],
                usage: Usage::default(),
                stop_reason: R::Pending,
                timestamp: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64,
                response_id: None,
                response_model: None,
                error_message: None,
                raw_stop_reason: None,
                provider_thinking_level: level,
                thinking_level: None,
                diagnostics: None,
                deferred: None,
                end_turn: None,
                duration_ms: None,
            },
            started: Instant::now(),
            sender,
            model,
            terminal: false,
            slots: HashMap::new(),
            unfinished: BTreeSet::new(),
            reasoning: HashMap::new(),
            grammar: HashMap::new(),
            tier,
        }
    }
    pub fn start(&self) {
        self.sender.push(E::Start {
            partial: self.message.clone(),
        });
    }
    fn add(&mut self, key: Option<i64>, item: &Value) -> Result<(), String> {
        let kind = s(&item["type"]);
        let index = self.message.content.len();
        let mut input = None;
        let block = match kind {
            "reasoning" => B::Thinking {
                thinking: String::new(),
                thinking_signature: None,
                redacted: None,
            },
            "message" => {
                if item["phase"] == "final_answer" {
                    self.message.stop_reason = R::Stop;
                }
                B::Text {
                    text: String::new(),
                    text_signature: None,
                }
            }
            "function_call" | "custom_tool_call" => {
                let name = s(&item["name"]);
                let args = if kind == "function_call" {
                    let mut buf = Arguments::default();
                    let v = buf.append(s(&item["arguments"]));
                    input = Some(Input::Json(Box::new(buf)));
                    v
                } else {
                    let prop = self
                        .grammar
                        .get(name)
                        .map(String::as_str)
                        .unwrap_or("input");
                    let initial = s(&item["input"]);
                    let unsent = if initial.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "{{{}:\"{}",
                            felan_json::to_string(&json!(prop)),
                            escaped(initial)
                        )
                    };
                    input = Some(Input::Custom {
                        key: prop.into(),
                        input: initial.into(),
                        unsent,
                        started: !initial.is_empty(),
                        closed: false,
                    });
                    json!({prop:initial})
                };
                self.unfinished.insert(index);
                B::ToolCall {
                    id: format!(
                        "{}|{}",
                        item["call_id"].as_str().unwrap_or("undefined"),
                        item["id"].as_str().unwrap_or("undefined")
                    ),
                    name: name.into(),
                    arguments: args.as_object().cloned().unwrap_or_default(),
                    namespace: item["namespace"].as_str().map(str::to_owned),
                    thought_signature: None,
                    arguments_error: None,
                }
            }
            _ => return Ok(()),
        };
        self.message.content.push(block);
        self.slots.insert(key, Slot { index, input });
        let partial = self.message.clone();
        self.sender.push(match kind {
            "reasoning" => E::ThinkingStart {
                content_index: index,
                partial,
            },
            "message" => E::TextStart {
                content_index: index,
                partial,
            },
            _ => E::ToolcallStart {
                content_index: index,
                partial,
            },
        });
        Ok(())
    }
    fn complete_response(&mut self, r: &Value) -> Result<(), String> {
        self.terminal = true;
        for item in arr(&r["output"]) {
            if item["type"] == "reasoning"
                && let Some(enc) = item["encrypted_content"].as_str().filter(|s| !s.is_empty())
                && let Some(i) = self.reasoning.get(s(&item["id"]))
                && let B::Thinking {
                    thinking_signature: Some(sig),
                    ..
                } = &mut self.message.content[*i]
            {
                let mut parsed = felan_json::parse(sig).map_err(|e| e.to_string())?;
                if parsed["encrypted_content"]
                    .as_str()
                    .is_none_or(str::is_empty)
                {
                    parsed["encrypted_content"] = enc.into();
                    *sig = felan_json::to_string(&parsed);
                }
            }
        }
        let removed: Vec<_> = arr(&r["input_transformations"])
            .iter()
            .filter(|v| {
                v["type"] == "reasoning"
                    && v["action"] == "removed"
                    && v["reason"] != "turn_boundary"
            })
            .map(|v| {
                let mut x = json!({});
                for k in ["type", "id", "action", "reason"] {
                    if let Some(v) = v.get(k) {
                        x[k] = v.clone();
                    }
                }
                x
            })
            .collect();
        if !removed.is_empty() {
            self.message.diagnostics.get_or_insert_default().push(json!({"type":"openai_input_transformations","timestamp":timestamp(),"details":{"transformations":removed}}));
        }
        if let Some(id) = r["id"].as_str().filter(|s| !s.is_empty()) {
            self.message.response_id = Some(id.into());
        }
        if let Some(u) = r.get("usage").filter(|u| !u.is_null()) {
            let num = |v: &Value| v.as_f64().unwrap_or_default();
            let d = &u["input_tokens_details"];
            let read = num(&d["cached_tokens"]);
            let write = num(&d["cache_write_tokens"]);
            self.message.usage = Usage {
                input: (num(&u["input_tokens"]) - read - write).max(0.),
                output: num(&u["output_tokens"]),
                cache_read: read,
                cache_write: write,
                reasoning: Some(num(&u["output_tokens_details"]["reasoning_tokens"])),
                total_tokens: num(&u["total_tokens"]),
                ..Default::default()
            };
        }
        cost(&mut self.message.usage, self.model);
        let codex = self.model.api == CODEX;
        let tier = r["service_tier"].as_str().or(self.tier);
        let tier =
            if codex && tier == Some("default") && matches!(self.tier, Some("priority" | "flex")) {
                self.tier
            } else {
                tier
            };
        let mult = match tier {
            _ if self.model.api == AZURE => 1.,
            Some("flex") => 0.5,
            Some("priority") | Some("fast") if tier == Some("priority") || !codex => {
                if self.model.id == "gpt-5.5" { 2.5 } else { 2. }
            }
            _ => 1.,
        };
        if mult != 1. {
            let c = &mut self.message.usage.cost;
            c.input *= mult;
            c.output *= mult;
            c.cache_read *= mult;
            c.cache_write *= mult;
            c.total = c.input + c.output + c.cache_read + c.cache_write;
        }
        let status = r["status"].as_str().filter(|s| {
            !codex
                || matches!(
                    *s,
                    "completed" | "incomplete" | "failed" | "cancelled" | "queued" | "in_progress"
                )
        });
        let reason = r["incomplete_details"]["reason"]
            .as_str()
            .filter(|s| !s.is_empty());
        self.message.raw_stop_reason = if let Some(reason) = reason {
            Some(format!("{}.{reason}", status.unwrap_or("undefined")))
        } else {
            status.map(str::to_owned)
        };
        self.message.error_message = None;
        self.message.stop_reason = match status {
            None | Some("" | "completed" | "queued" | "in_progress") => {
                if self
                    .message
                    .content
                    .iter()
                    .any(|b| matches!(b, B::ToolCall { .. }))
                {
                    R::ToolUse
                } else {
                    R::Stop
                }
            }
            Some("incomplete") if reason == Some("max_output_tokens") => R::Length,
            Some("incomplete") => {
                self.message.error_message = Some(
                    reason
                        .map(|s| format!("Response incomplete: {s}"))
                        .unwrap_or("Response incomplete without a provider reason".into()),
                );
                R::Error
            }
            Some("failed" | "cancelled") => R::Error,
            Some(x) => return Err(format!("Unhandled stop reason: {x}")),
        };
        Ok(())
    }
    pub fn chunk(&mut self, e: &Value) -> Result<(), String> {
        let key = e["output_index"].as_i64();
        let item = &e["item"];
        let kind = s(&e["type"]);
        let codex = self.model.api == CODEX;
        match kind {
            "error" => {
                if codex {
                    let info = |k: &str| {
                        e[k].as_str()
                            .or(e["error"][k].as_str())
                            .filter(|s| !s.is_empty())
                    };
                    return Err(format!(
                        "Codex error: {}",
                        info("message")
                            .or_else(|| info("code"))
                            .map(str::to_owned)
                            .unwrap_or_else(|| felan_json::to_string(e))
                    ));
                }
                return Err(format!(
                    "Error Code {}: {}",
                    e["code"].as_str().unwrap_or("undefined"),
                    e["message"].as_str().unwrap_or("undefined")
                ));
            }
            "response.failed" => {
                let r = &e["response"];
                let err = &r["error"];
                if codex {
                    return Err(err["message"]
                        .as_str()
                        .unwrap_or("Codex response failed")
                        .into());
                }
                self.message.raw_stop_reason = r["status"].as_str().map(str::to_owned);
                return Err(if !err.is_null() {
                    format!(
                        "{}: {}",
                        err["code"].as_str().unwrap_or("unknown"),
                        err["message"].as_str().unwrap_or("no message")
                    )
                } else if let Some(s) = r["incomplete_details"]["reason"].as_str() {
                    format!("incomplete: {s}")
                } else {
                    "Unknown error (no error details in response)".into()
                });
            }
            "response.created" => {
                self.message.response_id = e["response"]["id"].as_str().map(str::to_owned);
                return Ok(());
            }
            "response.done" if !codex => return Ok(()),
            "response.done" | "response.completed" | "response.incomplete" => {
                if codex && let Some(v) = e["response"]["end_turn"].as_bool() {
                    self.message.end_turn = Some(v);
                }
                return self.complete_response(&e["response"]);
            }
            "response.output_item.added" => return self.add(key, item),
            "response.output_item.done" => {
                if item["type"] == "message" && item["phase"] == "final_answer" {
                    self.message.stop_reason = R::Stop;
                }
                if !self.slots.contains_key(&key) {
                    self.add(key, item)?;
                }
            }
            _ => {}
        }
        let Some(slot) = self.slots.get_mut(&key) else {
            return Ok(());
        };
        let i = slot.index;
        let block = &mut self.message.content[i];
        let delta = s(&e["delta"]);
        let event = match (kind, block) {
            ("response.output_text.delta" | "response.refusal.delta", B::Text { text, .. }) => {
                text.push_str(delta);
                E::TextDelta {
                    content_index: i,
                    delta: delta.into(),
                    partial: self.message.clone(),
                }
            }
            (
                "response.reasoning_text.delta"
                | "response.reasoning_summary_text.delta"
                | "response.reasoning_summary_part.done",
                B::Thinking { thinking, .. },
            ) => {
                let d = if kind.ends_with(".done") {
                    "\n\n"
                } else {
                    delta
                };
                thinking.push_str(d);
                E::ThinkingDelta {
                    content_index: i,
                    delta: d.into(),
                    partial: self.message.clone(),
                }
            }
            (
                "response.output_item.done",
                B::Text {
                    text,
                    text_signature,
                },
            ) if item["type"] == "message" => {
                *text = arr(&item["content"])
                    .iter()
                    .map(|b| {
                        s(if b["type"] == "output_text" {
                            &b["text"]
                        } else {
                            &b["refusal"]
                        })
                    })
                    .collect();
                let mut sig = json!({"v":1});
                if let Some(v) = item.get("id") {
                    sig["id"] = v.clone();
                }
                if let Some(v) = item["phase"].as_str().filter(|s| !s.is_empty()) {
                    sig["phase"] = v.into();
                }
                *text_signature = Some(felan_json::to_string(&sig));
                E::TextEnd {
                    content_index: i,
                    content: text.clone(),
                    partial: self.message.clone(),
                }
            }
            (
                "response.output_item.done",
                B::Thinking {
                    thinking,
                    thinking_signature,
                    ..
                },
            ) if item["type"] == "reasoning" => {
                for k in ["summary", "content"] {
                    let t = arr(&item[k])
                        .iter()
                        .map(|b| s(&b["text"]))
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    if !t.is_empty() {
                        *thinking = t;
                        break;
                    }
                }
                *thinking_signature = Some(felan_json::to_string(item));
                self.reasoning.insert(s(&item["id"]).into(), i);
                E::ThinkingEnd {
                    content_index: i,
                    content: thinking.clone(),
                    partial: self.message.clone(),
                }
            }
            (
                _,
                B::ToolCall {
                    arguments,
                    arguments_error,
                    ..
                },
            ) => {
                let mut finished = false;
                let mut send = None;
                match slot.input.as_mut() {
                    Some(Input::Json(buf)) => {
                        let a = match kind {
                            "response.function_call_arguments.delta" => {
                                send = Some(delta.into());
                                buf.append(delta)
                            }
                            "response.function_call_arguments.done" => {
                                let (v, d) = buf.replace(s(&e["arguments"]));
                                send = d;
                                v
                            }
                            "response.output_item.done" if item["type"] == "function_call" => {
                                if let Some(t) =
                                    item["arguments"].as_str().filter(|s| !s.is_empty())
                                {
                                    buf.replace(t);
                                }
                                finished = true;
                                let (v, err) = buf.finish();
                                *arguments_error = err;
                                v
                            }
                            _ => return Ok(()),
                        };
                        *arguments = a.as_object().cloned().unwrap_or_default();
                    }
                    Some(Input::Custom {
                        key,
                        input,
                        unsent,
                        started,
                        closed,
                    }) => {
                        let final_input = match kind {
                            "response.custom_tool_call_input.delta" => None,
                            "response.custom_tool_call_input.done" => Some(e.get("input")),
                            "response.output_item.done" if item["type"] == "custom_tool_call" => {
                                finished = true;
                                Some(item.get("input"))
                            }
                            _ => return Ok(()),
                        };
                        let final_text = final_input.flatten().and_then(Value::as_str);
                        if *closed
                            && (final_input.is_none() || final_text.is_some_and(|s| s != input))
                        {
                            return Err(format!(
                                "grammar tool input for property \"{key}\" changed after it was closed"
                            ));
                        }
                        if !*closed && (final_input.is_some() || !delta.is_empty()) {
                            let suffix=match final_input{None=>delta,Some(_)=>final_text.unwrap_or(input).strip_prefix(input.as_str()).ok_or_else(||format!("grammar tool input for property \"{key}\" changed non-monotonically"))?}.to_owned();
                            let mut d = std::mem::take(unsent);
                            if !*started {
                                d.push_str(&format!("{{{}:\"", felan_json::to_string(&json!(key))));
                                *started = true;
                            }
                            input.push_str(&suffix);
                            d.push_str(&escaped(&suffix));
                            if final_input.is_some() {
                                d.push_str("\"}");
                                *closed = true;
                            }
                            send = Some(d);
                        } else if !unsent.is_empty() {
                            send = Some(std::mem::take(unsent));
                        }
                        arguments.insert(key.clone(), json!(input));
                    }
                    None => return Ok(()),
                }
                if let Some(d) = send {
                    self.sender.push(E::ToolcallDelta {
                        content_index: i,
                        delta: d,
                        partial: self.message.clone(),
                    });
                }
                if !finished {
                    return Ok(());
                }
                if let Some(ns) = item["namespace"].as_str()
                    && let B::ToolCall { namespace, .. } = &mut self.message.content[i]
                {
                    *namespace = Some(ns.into());
                }
                self.unfinished.remove(&i);
                E::ToolcallEnd {
                    content_index: i,
                    tool_call: self.message.content[i].clone(),
                    partial: self.message.clone(),
                }
            }
            _ => return Ok(()),
        };
        self.sender.push(event);
        if kind == "response.output_item.done" {
            self.slots.remove(&key);
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), String> {
        if !self.terminal {
            return Err("OpenAI Responses stream ended before a terminal response event".into());
        }
        if self.message.stop_reason == R::ToolUse
            && let Some(i) = self.unfinished.first()
            && let B::ToolCall { name, id, .. } = &self.message.content[*i]
        {
            return Err(format!(
                "OpenAI Responses stream completed with an unfinished tool call: {name} ({id})"
            ));
        }
        Ok(())
    }
    pub fn done(&mut self) -> Result<(), String> {
        if matches!(self.message.stop_reason, R::Error | R::Aborted) {
            return Err(self
                .message
                .error_message
                .clone()
                .unwrap_or_else(|| "An unknown error occurred".into()));
        }
        self.message.duration_ms = Some(self.started.elapsed().as_millis() as u64);
        self.sender.push(E::Done {
            reason: self.message.stop_reason,
            message: self.message.clone(),
        });
        Ok(())
    }
    pub fn error(&mut self, mut err: String, aborted: bool) {
        if self.model.api == crate::endpoint::OPENAI {
            if err.contains("subscription_sharing_usage_limit_exceeded") {
                err.push_str("\nCheck your ChatGPT usage: https://chatgpt.com/settings/usage");
            } else if err.contains("subscription_sharing_workplace_individual_usage_limit_exceeded")
            {
                err.push_str("\nYou've reached your ChatGPT workspace's usage limit. Ask your workspace admin to increase it at admin.openai.com → Workspace → Usage limits.");
            }
        }
        self.message.error_message = Some(err);
        self.message.stop_reason = if aborted { R::Aborted } else { R::Error };
        self.message.duration_ms = Some(self.started.elapsed().as_millis() as u64);
        self.sender.push(E::Error {
            reason: self.message.stop_reason,
            error: self.message.clone(),
        });
    }
}
fn escaped(s: &str) -> String {
    let quoted = felan_json::to_string(&json!(s));
    quoted[1..quoted.len() - 1].into()
}
