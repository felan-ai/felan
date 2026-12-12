use felan_models::{
    AssistantMessage as Message, AssistantMessageEvent as Event, ContentBlock as Block,
    EventSender, Model, StopReason, Tool,
};
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn empty(model: &Model) -> Message {
    Message {
        role: Default::default(),
        content: vec![],
        api: model.api.clone(),
        provider: model.provider.clone(),
        model: model.id.clone(),
        usage: Default::default(),
        stop_reason: StopReason::Stop,
        timestamp: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64,
        response_id: None,
        response_model: None,
        raw_stop_reason: None,
        provider_thinking_level: None,
        thinking_level: None,
        diagnostics: None,
        deferred: None,
        error_message: None,
        end_turn: None,
        duration_ms: None,
    }
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn describe(v: &Value) -> String {
    v.as_str()
        .or(v["message"].as_str())
        .or(v["error"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| felan_json::to_string(v))
}
pub fn failure(v: &Value, inherited: bool) -> Option<String> {
    let err = if v["subtype"] == "success" {
        if v["is_error"] != true {
            return None;
        }
        v["result"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("Claude Code reported an error")
            .into()
    } else if let Some(errors) = v["errors"].as_array().filter(|a| !a.is_empty()) {
        errors.iter().map(describe).collect::<Vec<_>>().join("\n")
    } else if let Some(error) = v.get("error") {
        describe(error)
    } else if let Some(error) = v["result"].as_str().filter(|s| !s.is_empty()) {
        error.into()
    } else {
        format!(
            "Claude Code failed: {}",
            v["subtype"].as_str().unwrap_or("unknown result")
        )
    };
    Some(describe_failure(err, inherited))
}
pub fn describe_failure(err: String, inherited: bool) -> String {
    let lc = err.to_lowercase();
    if [
        "invalid api key",
        "please run /login",
        "not logged in",
        "authentication_error",
        "oauth token has expired",
        "invalid bearer token",
        "invalid credentials",
        "authentication failed",
    ]
    .iter()
    .any(|term| lc.contains(term))
    {
        format!(
            "Claude Code is not signed in on this machine; run `claude` and then `/login`, then retry.{}\n{err}",
            if inherited {
                " ANTHROPIC_* variables were inherited; disable the inheritAnthropicEnvironment setting to use the Claude plan login."
            } else {
                ""
            }
        )
    } else {
        err
    }
}
fn args(name: &str, raw: &Map<String, Value>) -> Map<String, Value> {
    let name = name.to_ascii_lowercase();
    let mut out = Map::new();
    for (k, v) in raw {
        let k = match (name.as_str(), k.as_str()) {
            ("read" | "write" | "edit", "file_path") => "path",
            ("edit", "old_string" | "old_text") => "oldText",
            ("edit", "new_string" | "new_text") => "newText",
            _ => k,
        };
        out.entry(k).or_insert_with(|| v.clone());
    }
    if name == "bash" && out.get("timeout").is_none_or(Value::is_null) {
        out.insert("timeout".into(), json!(120));
    }
    out
}
#[derive(Default)]
struct Active {
    index: usize,
    json: String,
}
pub struct Turn {
    pub msg: Message,
    model: Model,
    began: std::time::Instant,
    started: bool,
    streamed: bool,
    open: bool,
    base: usize,
    last_id: Option<String>,
    blocks: HashMap<u64, Active>,
    tools: HashMap<String, String>,
    pub inherited: bool,
    rejection: Option<(String, Option<String>)>,
}
impl Turn {
    pub fn new(model: Model, tools: &[Tool]) -> Self {
        Self {
            msg: empty(&model),
            model,
            began: std::time::Instant::now(),
            started: false,
            streamed: false,
            open: false,
            base: 0,
            last_id: None,
            blocks: HashMap::new(),
            tools: tools
                .iter()
                .map(|t| {
                    (
                        format!("mcp__custom-tools__{}", t.name.to_lowercase()),
                        t.name.clone(),
                    )
                })
                .collect(),
            inherited: false,
            rejection: None,
        }
    }
    fn usage(&mut self, v: &Value) {
        if !v.is_object() {
            return;
        }
        let u = &mut self.msg.usage;
        for (k, dst) in [
            ("input_tokens", &mut u.input),
            ("output_tokens", &mut u.output),
            ("cache_read_input_tokens", &mut u.cache_read),
            ("cache_creation_input_tokens", &mut u.cache_write),
        ] {
            if let Some(n) = v[k].as_f64() {
                *dst = n;
            }
        }
        u.cache_write1h = v["cache_creation"]["ephemeral_1h_input_tokens"]
            .as_f64()
            .or(u.cache_write1h);
        u.reasoning = v["output_tokens_details"]["thinking_tokens"]
            .as_f64()
            .or(u.reasoning);
        u.total_tokens = u.input + u.output + u.cache_read + u.cache_write;
        let c = &self.model.cost;
        let rates = c
            .tiers
            .iter()
            .flatten()
            .filter(|t| u.input + u.cache_read + u.cache_write > t.input_tokens_above)
            .max_by(|a, b| a.input_tokens_above.total_cmp(&b.input_tokens_above))
            .map(|t| (t.input, t.output, t.cache_read, t.cache_write))
            .unwrap_or((c.input, c.output, c.cache_read, c.cache_write));
        let l = u.cache_write1h.unwrap_or(0.);
        let cost = &mut u.cost;
        cost.input = (rates.0 / 1e6) * u.input;
        cost.output = rates.1 * u.output / 1e6;
        cost.cache_read = (rates.2 / 1e6) * u.cache_read;
        cost.cache_write = (rates.3 * (u.cache_write - l) + rates.0 * 2. * l) / 1e6;
        cost.total = cost.input + cost.output + cost.cache_read + cost.cache_write;
        cost.total_from_provider = Some(false);
    }
    pub(crate) fn start(&mut self, out: &EventSender) {
        if !self.started {
            out.push(Event::Start {
                partial: self.msg.clone().convert_text(),
            });
            self.started = true;
        }
    }
    fn block(&self, b: &Value, full: bool) -> Option<Block> {
        Some(match s(&b["type"]) {
            "text" => Block::Text {
                text: if full {
                    s(&b["text"]).into()
                } else {
                    String::new()
                },
                text_signature: None,
            },
            "thinking" => Block::Thinking {
                thinking: if full {
                    s(&b["thinking"]).into()
                } else {
                    String::new()
                },
                thinking_signature: Some(if full {
                    s(&b["signature"]).into()
                } else {
                    String::new()
                }),
                redacted: None,
            },
            "tool_use" => {
                let name = self.tools.get(&s(&b["name"]).to_lowercase())?.clone();
                let raw = b["input"].as_object().cloned().unwrap_or_default();
                let arguments = if full { args(&name, &raw) } else { raw };
                Block::ToolCall {
                    id: s(&b["id"]).into(),
                    name,
                    arguments,
                    thought_signature: None,
                    namespace: None,
                    arguments_error: None,
                }
            }
            _ => return None,
        })
    }
    fn begin(&mut self, b: Block, out: &EventSender) {
        self.start(out);
        let i = self.msg.content.len();
        self.msg.content.push(b);
        let p = self.msg.clone().convert_text();
        out.push(match self.msg.content[i] {
            Block::Text { .. } => Event::TextStart {
                content_index: i,
                partial: p,
            },
            Block::Thinking { .. } => Event::ThinkingStart {
                content_index: i,
                partial: p,
            },
            _ => Event::ToolcallStart {
                content_index: i,
                partial: p,
            },
        });
    }
    fn end(&self, i: usize, out: &EventSender) {
        let p = self.msg.clone().convert_text();
        out.push(match &self.msg.content[i] {
            Block::Text { text, .. } => Event::TextEnd {
                content_index: i,
                content: text.clone(),
                partial: p,
            },
            Block::Thinking { thinking, .. } => Event::ThinkingEnd {
                content_index: i,
                content: thinking.clone(),
                partial: p,
            },
            b => Event::ToolcallEnd {
                content_index: i,
                tool_call: b.clone(),
                partial: p,
            },
        });
    }
    fn full_block(&mut self, b: Block, out: &EventSender) {
        self.start(out);
        let i = self.msg.content.len();
        self.msg.content.push(b);
        self.emit_full(i, out);
    }
    fn emit_full(&self, i: usize, out: &EventSender) {
        let p = self.msg.clone().convert_text();
        out.push(match self.msg.content[i] {
            Block::Text { .. } => Event::TextStart {
                content_index: i,
                partial: p,
            },
            Block::Thinking { .. } => Event::ThinkingStart {
                content_index: i,
                partial: p,
            },
            _ => Event::ToolcallStart {
                content_index: i,
                partial: p,
            },
        });
        match &self.msg.content[i] {
            Block::Text { text, .. } => out.push(Event::TextDelta {
                content_index: i,
                delta: text.clone(),
                partial: self.msg.clone().convert_text(),
            }),
            Block::Thinking { thinking, .. } if !thinking.is_empty() => {
                out.push(Event::ThinkingDelta {
                    content_index: i,
                    delta: thinking.clone(),
                    partial: self.msg.clone().convert_text(),
                })
            }
            _ => {}
        }
        self.end(i, out);
    }
    pub fn tool_ids(&self) -> Vec<String> {
        self.msg
            .content
            .iter()
            .filter_map(|b| {
                if let Block::ToolCall { id, .. } = b {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn stamp(&mut self) {
        self.msg.duration_ms = Some((self.began.elapsed().as_secs_f64() * 1000.).round() as u64);
    }
    pub fn fail(&mut self, error: String, aborted: bool, out: &EventSender) {
        self.msg.error_message = Some(error);
        self.msg.stop_reason = if aborted {
            StopReason::Aborted
        } else {
            StopReason::Error
        };
        self.stamp();
        out.push(Event::Error {
            reason: self.msg.stop_reason,
            error: self.msg.clone(),
        });
    }
    pub fn finish(&mut self, out: &EventSender) {
        self.start(out);
        self.finish_without_start(out);
    }
    pub fn finish_without_start(&mut self, out: &EventSender) {
        self.stamp();
        out.push(Event::Done {
            reason: if self.msg.stop_reason == StopReason::Length {
                StopReason::Length
            } else {
                StopReason::Stop
            },
            message: self.msg.clone(),
        });
    }
    fn at_tool_boundary(&self) -> bool {
        self.msg
            .content
            .iter()
            .any(|b| matches!(b, Block::ToolCall { .. }))
    }
    fn tool_boundary(&mut self, out: &EventSender) -> bool {
        if self.at_tool_boundary() {
            self.msg.stop_reason = StopReason::ToolUse;
            self.stamp();
            out.push(Event::Done {
                reason: StopReason::ToolUse,
                message: self.msg.clone(),
            });
            true
        } else {
            false
        }
    }
    pub fn accept(
        &mut self,
        v: &Value,
        out: &EventSender,
        finish_result: bool,
        reset_time: Option<&str>,
    ) -> bool {
        match s(&v["type"]) {
            "result" => {
                if let Some(mut error) = failure(v, self.inherited) {
                    if let Some((kind, reset)) = self.rejection.take() {
                        let resets = reset.map(|s| format!(" — resets {s}")).unwrap_or_default();
                        error =
                            format!("Claude quota exceeded — rate limit{kind}{resets}: {error}");
                    }
                    self.start(out);
                    self.fail(error, false, out);
                } else {
                    if !self.streamed && v["subtype"] == "success" {
                        self.full_block(
                            Block::Text {
                                text: s(&v["result"]).into(),
                                text_signature: None,
                            },
                            out,
                        );
                    }
                    if !finish_result {
                        return false;
                    }
                    self.finish(out);
                }
                return true;
            }
            "rate_limit_event" => {
                let info = &v["rate_limit_info"];
                if info["status"] == "rejected" {
                    let kind = info["rateLimitType"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default();
                    self.rejection = Some((kind, reset_time.map(str::to_owned)));
                }
            }
            "assistant" => {
                let m = &v["message"];
                if m["model"] == "<synthetic>" {
                    if self.open {
                        self.msg.content.truncate(self.base);
                        self.open = false;
                        self.blocks.clear();
                    }
                    for b in m["content"].as_array().into_iter().flatten() {
                        if b["type"] == "text" && !s(&b["text"]).is_empty() {
                            self.msg.content.push(Block::Text {
                                text: s(&b["text"]).into(),
                                text_signature: None,
                            });
                        }
                    }
                    self.usage(&m["usage"]);
                    return false;
                }
                if self.streamed
                    && (m["id"].as_str().is_none() || self.last_id.as_deref() == m["id"].as_str())
                {
                    return false;
                }
                if self.open {
                    self.msg.content.truncate(self.base);
                    self.open = false;
                    self.blocks.clear();
                }
                // The TypeScript bridge pushes every event for a whole assistant message in one
                // synchronous call and all of them point at one message object, so a consumer
                // sees the final state on each. Apply the message before emitting anything.
                let first = self.msg.content.len();
                for b in m["content"].as_array().into_iter().flatten() {
                    if b["type"] == "text" && s(&b["text"]).is_empty() {
                        continue;
                    }
                    if let Some(block) = self.block(b, true) {
                        self.msg.content.push(block);
                    }
                }
                self.usage(&m["usage"]);
                let boundary = self.at_tool_boundary();
                if boundary {
                    self.msg.stop_reason = StopReason::ToolUse;
                    self.stamp();
                }
                if self.msg.content.len() > first {
                    self.start(out);
                }
                for i in first..self.msg.content.len() {
                    self.emit_full(i, out);
                }
                if boundary {
                    out.push(Event::Done {
                        reason: StopReason::ToolUse,
                        message: self.msg.clone(),
                    });
                }
                return boundary;
            }
            "stream_event" => {
                self.streamed = true;
                let e = &v["event"];
                let ix = e["index"].as_u64().unwrap_or_default();
                match s(&e["type"]) {
                    "message_start" => {
                        if self.open {
                            self.msg.content.truncate(self.base);
                        }
                        self.open = true;
                        self.base = self.msg.content.len();
                        self.blocks.clear();
                        self.last_id = e["message"]["id"].as_str().map(str::to_owned);
                        self.usage(&e["message"]["usage"]);
                    }
                    "content_block_start" => {
                        self.start(out);
                        if let Some(block) = self.block(&e["content_block"], false) {
                            self.blocks.insert(
                                ix,
                                Active {
                                    index: self.msg.content.len(),
                                    json: String::new(),
                                },
                            );
                            self.begin(block, out);
                        }
                    }
                    "content_block_delta" => {
                        let Some(active) = self.blocks.get_mut(&ix) else {
                            return false;
                        };
                        let i = active.index;
                        let d = &e["delta"];
                        let block = &mut self.msg.content[i];
                        match (block, s(&d["type"])) {
                            (Block::Text { text, .. }, "text_delta") => {
                                let delta = s(&d["text"]);
                                text.push_str(delta);
                                out.push(Event::TextDelta {
                                    content_index: i,
                                    delta: delta.into(),
                                    partial: self.msg.clone().convert_text(),
                                });
                            }
                            (Block::Thinking { thinking, .. }, "thinking_delta") => {
                                let delta = s(&d["thinking"]);
                                thinking.push_str(delta);
                                out.push(Event::ThinkingDelta {
                                    content_index: i,
                                    delta: delta.into(),
                                    partial: self.msg.clone().convert_text(),
                                });
                            }
                            (
                                Block::Thinking {
                                    thinking_signature, ..
                                },
                                "signature_delta",
                            ) => thinking_signature
                                .get_or_insert_default()
                                .push_str(s(&d["signature"])),
                            (Block::ToolCall { arguments, .. }, "input_json_delta") => {
                                let delta = s(&d["partial_json"]);
                                active.json.push_str(delta);
                                if let Ok(Value::Object(map)) = felan_json::parse(&active.json) {
                                    *arguments = map;
                                }
                                out.push(Event::ToolcallDelta {
                                    content_index: i,
                                    delta: delta.into(),
                                    partial: self.msg.clone().convert_text(),
                                });
                            }
                            _ => {}
                        }
                    }
                    "content_block_stop" => {
                        if let Some(active) = self.blocks.remove(&ix) {
                            if let Block::ToolCall {
                                name, arguments, ..
                            } = &mut self.msg.content[active.index]
                            {
                                *arguments = args(name, arguments);
                            }
                            self.end(active.index, out);
                        }
                    }
                    "message_delta" => {
                        self.msg.stop_reason = match s(&e["delta"]["stop_reason"]) {
                            "tool_use" => StopReason::ToolUse,
                            "max_tokens" => StopReason::Length,
                            _ => StopReason::Stop,
                        };
                        self.usage(&e["usage"]);
                    }
                    "message_stop" => {
                        let mut drop: Vec<_> = self.blocks.drain().map(|(_, b)| b.index).collect();
                        drop.sort_unstable();
                        for i in drop.into_iter().rev() {
                            self.msg.content.remove(i);
                        }
                        self.open = false;
                        return self.tool_boundary(out);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        false
    }
}
