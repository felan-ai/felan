use crate::{
    arguments::Arguments,
    history::{arr, s},
};
use felan_models::{
    AssistantMessage, AssistantMessageEvent as E, AssistantRole, ContentBlock as B, Context,
    EventSender, Message, Model, ModelCost, StopReason as R, Usage,
};
use indexmap::IndexSet;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
struct Block {
    index: usize,
    args: Option<Arguments>,
}
pub(crate) struct Response<'a> {
    pub message: AssistantMessage,
    sender: EventSender,
    model: &'a Model,
    fallback: Option<ModelCost>,
    start_time: Instant,
    tools: IndexSet<String>,
    open: HashMap<i64, Block>,
    transformations: Option<Vec<Value>>,
}
fn cost(u: &mut Usage, r: &ModelCost) {
    let size = u.input + u.cache_read + u.cache_write;
    let (i, o, read, write) = r
        .tiers
        .iter()
        .flatten()
        .filter(|t| size > t.input_tokens_above && t.input_tokens_above > -1.)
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
fn router_cost(u: &mut Usage, raw: &Value) {
    let valid = |v: &Value| v.as_f64().filter(|x| *x >= 0.0);
    let d = &raw["cost_details"];
    let upstream = if raw["is_byok"] == false {
        Some(0.0)
    } else if raw["is_byok"] == true && d.get("upstream_inference_cost") == Some(&Value::Null) {
        valid(&d["upstream_inference_prompt_cost"])
            .zip(valid(&d["upstream_inference_completions_cost"]))
            .map(|(a, b)| a + b)
    } else if raw["is_byok"] == true {
        valid(&d["upstream_inference_cost"])
    } else {
        None
    };
    if let Some((billed, extra)) = valid(&raw["cost"]).zip(upstream) {
        u.cost.total = billed + extra;
        u.cost.total_from_provider = Some(true);
    }
}
impl<'a> Response<'a> {
    pub fn new(model: &'a Model, ctx: &Context, oauth: bool, sender: EventSender) -> Self {
        let mut tools = IndexSet::new();
        if oauth {
            tools.extend(ctx.tools.iter().flatten().map(|t| t.name.clone()));
            for msg in &ctx.messages {
                if let Message::System(m) = msg {
                    for t in m.tools_removed.iter().flatten() {
                        tools.shift_remove(&t.name);
                    }
                    tools.extend(m.tools_added.iter().flatten().map(|t| t.name.clone()));
                }
            }
        }
        Self {
            message: AssistantMessage {
                role: AssistantRole::Assistant,
                api: model.api.clone(),
                provider: model.provider.clone(),
                model: model.id.clone(),
                content: vec![],
                usage: Usage::default(),
                stop_reason: R::Pending,
                timestamp: now(),
                response_id: None,
                response_model: None,
                error_message: None,
                raw_stop_reason: None,
                provider_thinking_level: None,
                thinking_level: None,
                diagnostics: None,
                deferred: None,
                end_turn: None,
                duration_ms: None,
            },
            sender,
            model,
            tools,
            fallback: None,
            start_time: Instant::now(),
            open: HashMap::new(),
            transformations: None,
        }
    }
    pub fn start(&self) {
        self.sender.push(E::Start {
            partial: self.message.clone(),
        });
    }
    fn set_usage(&mut self, raw: &Value, initial: bool) {
        let u = &mut self.message.usage;
        for (field, key) in [
            (&mut u.input, "input_tokens"),
            (&mut u.output, "output_tokens"),
            (&mut u.cache_read, "cache_read_input_tokens"),
            (&mut u.cache_write, "cache_creation_input_tokens"),
        ] {
            if let Some(n) = raw[key].as_f64() {
                *field = n
            } else if initial {
                *field = 0.;
            }
        }
        if let Some(n) = raw["cache_creation"]["ephemeral_1h_input_tokens"].as_f64() {
            u.cache_write1h = Some(n)
        } else if initial {
            u.cache_write1h = Some(0.)
        }
        if !initial && let Some(n) = raw["output_tokens_details"]["thinking_tokens"].as_f64() {
            u.reasoning = Some(n);
        }
        u.total_tokens = u.input + u.output + u.cache_read + u.cache_write;
        cost(u, self.fallback.as_ref().unwrap_or(&self.model.cost));
        if !initial
            && (self.model.provider == "openrouter"
                || self.model.base_url.contains("openrouter.ai"))
        {
            router_cost(u, raw);
        }
    }
    pub fn event(&mut self, e: &Value) -> Result<(), String> {
        match s(&e["type"]) {
            "message_start" => {
                let m = &e["message"];
                if m.is_null() {
                    return Err("Cannot read properties of undefined (reading 'id')".into());
                }
                self.message.response_id = m["id"].as_str().map(str::to_owned);
                self.fallback = None;
                if let Some(model) = m["model"].as_str().filter(|s| *s != self.model.id) {
                    self.message.response_model = Some(model.into());
                    self.fallback = self
                        .model
                        .compat
                        .as_ref()
                        .and_then(|c| c.get("allowedFallbackModels"))
                        .and_then(|v| {
                            arr(v).iter().find(|f| {
                                f["provider"] == self.model.provider && f["model"] == model
                            })
                        })
                        .and_then(|f| serde_json::from_value(f["cost"].clone()).ok());
                }
                if let Some(t) = m["input_transformations"].as_array() {
                    self.transformations = Some(t.clone());
                }
                if m["usage"].is_null() {
                    return Err(
                        "Cannot read properties of undefined (reading 'input_tokens')".into(),
                    );
                }
                self.set_usage(&m["usage"], true);
            }
            "message_delta" => {
                if let Some(t) = e["input_transformations"].as_array() {
                    self.transformations = Some(t.clone());
                }
                let d = &e["delta"];
                if let Some(reason) = d["stop_reason"].as_str().filter(|s| !s.is_empty()) {
                    self.message.raw_stop_reason = Some(reason.into());
                    self.message.stop_reason = match reason {
                        "end_turn" | "pause_turn" | "stop_sequence" => R::Stop,
                        "max_tokens" => R::Length,
                        "tool_use" => R::ToolUse,
                        "refusal" => {
                            self.message.error_message = Some(
                                d["stop_details"]["explanation"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("The model refused to complete the request")
                                    .into(),
                            );
                            R::Error
                        }
                        "sensitive" => {
                            self.message.error_message =
                                Some("Provider stopped with: sensitive".into());
                            R::Error
                        }
                        _ => return Err(format!("Unhandled stop reason: {reason}")),
                    };
                }
                self.set_usage(&e["usage"], false);
            }
            "content_block_start" => self.begin(e)?,
            "content_block_delta" => self.delta(e),
            "content_block_stop" => self.end(e),
            _ => {}
        }
        Ok(())
    }
    fn begin(&mut self, e: &Value) -> Result<(), String> {
        let b = &e["content_block"];
        let mut args = None;
        let block = match s(&b["type"]) {
            "fallback" if !self.message.content.is_empty() => {
                return Err("Anthropic performed an unsupported mid-output model fallback".into());
            }
            "text" => B::Text {
                text: s(&b["text"]).into(),
                text_signature: None,
            },
            "thinking" => B::Thinking {
                thinking: s(&b["thinking"]).into(),
                thinking_signature: Some(s(&b["signature"]).into()),
                redacted: None,
            },
            "redacted_thinking" => B::Thinking {
                thinking: "[Reasoning redacted]".into(),
                thinking_signature: b["data"].as_str().map(str::to_owned),
                redacted: Some(true),
            },
            "tool_use" => {
                let name = s(&b["name"]);
                let name = self
                    .tools
                    .iter()
                    .find(|t| t.eq_ignore_ascii_case(name))
                    .map_or(name, String::as_str);
                args = Some(Arguments::default());
                B::ToolCall {
                    id: s(&b["id"]).into(),
                    name: name.into(),
                    arguments: b["input"].as_object().cloned().unwrap_or_default(),
                    thought_signature: None,
                    namespace: None,
                    arguments_error: None,
                }
            }
            _ => return Ok(()),
        };
        let index = self.message.content.len();
        self.open.insert(
            e["index"].as_i64().unwrap_or_default(),
            Block { index, args },
        );
        self.message.content.push(block);
        let partial = self.message.clone();
        self.sender.push(match &self.message.content[index] {
            B::Text { .. } => E::TextStart {
                content_index: index,
                partial,
            },
            B::Thinking { .. } => E::ThinkingStart {
                content_index: index,
                partial,
            },
            B::ToolCall { .. } => E::ToolcallStart {
                content_index: index,
                partial,
            },
            B::Image { .. } => return Ok(()),
        });
        Ok(())
    }
    fn delta(&mut self, e: &Value) {
        let Some(open) = self.open.get_mut(&e["index"].as_i64().unwrap_or_default()) else {
            return;
        };
        let i = open.index;
        let d = &e["delta"];
        let event = match (&mut self.message.content[i], s(&d["type"])) {
            (B::Text { text, .. }, "text_delta") => {
                let delta = s(&d["text"]);
                text.push_str(delta);
                E::TextDelta {
                    content_index: i,
                    delta: delta.into(),
                    partial: self.message.clone(),
                }
            }
            (B::Thinking { thinking, .. }, "thinking_delta") => {
                let delta = s(&d["thinking"]);
                thinking.push_str(delta);
                E::ThinkingDelta {
                    content_index: i,
                    delta: delta.into(),
                    partial: self.message.clone(),
                }
            }
            (
                B::Thinking {
                    thinking_signature, ..
                },
                "signature_delta",
            ) => {
                thinking_signature
                    .get_or_insert_default()
                    .push_str(s(&d["signature"]));
                return;
            }
            (B::ToolCall { arguments, .. }, "input_json_delta") => {
                let Some(args) = open.args.as_mut() else {
                    return;
                };
                let delta = s(&d["partial_json"]);
                if let Value::Object(v) = args.append(delta) {
                    *arguments = v;
                }
                E::ToolcallDelta {
                    content_index: i,
                    delta: delta.into(),
                    partial: self.message.clone(),
                }
            }
            _ => return,
        };
        self.sender.push(event);
    }
    fn end(&mut self, e: &Value) {
        let Some(open) = self.open.remove(&e["index"].as_i64().unwrap_or_default()) else {
            return;
        };
        let i = open.index;
        let event = match &mut self.message.content[i] {
            B::Text { text, .. } => E::TextEnd {
                content_index: i,
                content: text.clone(),
                partial: self.message.clone(),
            },
            B::Thinking { thinking, .. } => E::ThinkingEnd {
                content_index: i,
                content: thinking.clone(),
                partial: self.message.clone(),
            },
            B::ToolCall {
                arguments,
                arguments_error,
                ..
            } => {
                let Some(args) = open.args else { return };
                let (v, err) = args.finish();
                if let Value::Object(map) = v {
                    *arguments = map;
                }
                *arguments_error = err;
                E::ToolcallEnd {
                    content_index: i,
                    tool_call: self.message.content[i].clone(),
                    partial: self.message.clone(),
                }
            }
            B::Image { .. } => return,
        };
        self.sender.push(event);
    }
    pub fn finish(mut self, result: Result<(), String>, aborted: bool) {
        let m = &mut self.message;
        let err = result.err().or_else(|| {
            if aborted {
                Some("Request was aborted".into())
            } else {
                match m.stop_reason {
                    R::Pending => Some("Anthropic stream ended without a stop reason".into()),
                    R::Aborted | R::Error => Some(
                        m.error_message
                            .clone()
                            .unwrap_or_else(|| "An unknown error occurred".into()),
                    ),
                    _ => None,
                }
            }
        });
        m.duration_ms = Some((self.start_time.elapsed().as_secs_f64() * 1000.).round() as u64);
        if let Some(err) = err {
            m.error_message = Some(err);
            m.stop_reason = if aborted { R::Aborted } else { R::Error };
            self.sender.push(E::Error {
                reason: m.stop_reason,
                error: self.message,
            });
        } else {
            if let Some(ts) = self.transformations.filter(|ts| !ts.is_empty()) {
                let selected = ts
                    .iter()
                    .map(|t| {
                        let mut o = json!({});
                        for k in ["type", "path", "reason"] {
                            if let Some(v) = t.get(k).filter(|v| !v.is_null()) {
                                o[k] = v.clone()
                            }
                        }
                        o
                    })
                    .collect::<Vec<_>>();
                m.diagnostics.get_or_insert_default().push(json!({"type":"anthropic_input_transformations","timestamp":now(),"details":{"transformations":selected}}));
            }
            self.sender.push(E::Done {
                reason: m.stop_reason,
                message: self.message,
            });
        }
    }
}
