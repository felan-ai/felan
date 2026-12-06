use crate::{
    AssistantMessageEvent as E, AssistantMessageSnapshot as Msg, AssistantRole, ContentBlock as B,
    EventSender, Model, StopReason as R, Usage, UsageCost,
    arguments::Arguments,
    compat::{StreamedDetail, arr, parse_streamed_detail, s},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) struct Response<'a> {
    pub output: Msg,
    sender: &'a EventSender,
    started: Instant,
    model: &'a Model,
    text: Option<usize>,
    thinking: Option<usize>,
    index: HashMap<i64, usize>,
    ids: HashMap<String, usize>,
    calls: HashMap<usize, Call>,
    details: Vec<Value>,
    undefined_detail_fields: u8,
    opaque: Option<String>,
    field: Option<String>,
    finish_seen: bool,
    native: Option<String>,
    router: bool,
}
enum Call {
    Json(Arguments),
    Custom {
        key: String,
        input: String,
        started: bool,
    },
}

const DETAIL_FIELDS: [&str; 3] = ["id", "format", "index"];

fn has_visible_text(s: &str) -> bool {
    s.chars()
        .any(|c| c != '\u{feff}' && (c == '\u{85}' || !c.is_whitespace()))
}

fn usage(raw: &Value, m: &Model, router: bool) -> Usage {
    let read = raw["prompt_tokens_details"]["cached_tokens"]
        .as_f64()
        .or_else(|| raw["prompt_cache_hit_tokens"].as_f64())
        .or_else(|| raw["cached_tokens"].as_f64())
        .unwrap_or(0.);
    let write = raw["prompt_tokens_details"]["cache_write_tokens"]
        .as_f64()
        .unwrap_or(0.);
    let input = (raw["prompt_tokens"].as_f64().unwrap_or(0.) - read - write).max(0.);
    let output = raw["completion_tokens"].as_f64().unwrap_or(0.);
    let mut u = Usage {
        input,
        output,
        cache_read: read,
        cache_write: write,
        reasoning: Some(
            raw["completion_tokens_details"]["reasoning_tokens"]
                .as_f64()
                .filter(|n| *n != 0.)
                .or_else(|| raw["reasoning_tokens"].as_f64())
                .unwrap_or(0.),
        ),
        total_tokens: input + output + read + write,
        cost: UsageCost::default(),
        ..Default::default()
    };
    crate::pricing::price_usage(&mut u, &m.cost, None);
    if router {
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
    u
}
impl<'a> Response<'a> {
    pub fn new(model: &'a Model, sender: &'a EventSender) -> Self {
        Self {
            output: Msg {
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
                provider_thinking_level: None,
                thinking_level: None,
                diagnostics: None,
                deferred: None,
                end_turn: None,
                duration_ms: None,
            },
            started: Instant::now(),
            sender,
            model,
            text: None,
            thinking: None,
            index: HashMap::new(),
            ids: HashMap::new(),
            calls: HashMap::new(),
            details: vec![],
            undefined_detail_fields: 0,
            opaque: None,
            field: None,
            finish_seen: false,
            native: None,
            router: model.provider == "openrouter" || model.base_url.contains("openrouter.ai"),
        }
    }
    pub fn start(&self) {
        self.sender.push(E::Start {
            partial: self.output.clone(),
        })
    }
    fn thinking(&mut self, signature: &str) -> usize {
        if let Some(i) = self.thinking {
            return i;
        }
        let i = self.output.content.len();
        self.output.content.push(B::Thinking {
            thinking: Default::default(),
            thinking_signature: Some(signature.into()),
            redacted: None,
        });
        self.thinking = Some(i);
        self.sender.push(E::ThinkingStart {
            content_index: i,
            partial: self.output.clone(),
        });
        i
    }
    fn detail(&mut self, detail: StreamedDetail<'_>) {
        let d = detail.raw;
        self.thinking("");
        if let Some(last) = self.details.last_mut().filter(|l| {
            l["type"] == d["type"]
                && l["index"]
                    .as_f64()
                    .zip(d["index"].as_f64())
                    .is_none_or(|(a, b)| a == b)
        }) && let Some(key) = match s(&d["type"]) {
            "reasoning.text" => Some("text"),
            "reasoning.summary" => Some("summary"),
            _ => None,
        } && let Value::String(last_text) = &mut last[key]
        {
            last_text.push_str(s(&d[key]));
            if key == "text"
                && (last["signature"].is_null() || last["signature"] == "")
                && let Some(signature) = d["signature"].as_str().filter(|s| !s.is_empty())
            {
                last["signature"] = signature.into();
            }
            for (i, k) in DETAIL_FIELDS.into_iter().enumerate() {
                if last[k].is_null() || k == "format" && last[k] == "" {
                    if let Some(v) = d.get(k) {
                        last[k] = v.clone();
                        self.undefined_detail_fields &= !(1 << i);
                    } else {
                        last[k] = Value::Null;
                        self.undefined_detail_fields |= 1 << i;
                    }
                }
            }
            return;
        }
        self.finish_last_detail();
        let mut entry = d.clone();
        if detail.signature_only {
            entry["text"] = "".into();
        }
        self.details.push(entry);
    }

    fn finish_last_detail(&mut self) {
        // Assigning undefined reserves a key's position in JavaScript but omits it from JSON.
        if self.undefined_detail_fields != 0
            && let Some(last) = self.details.last_mut().and_then(Value::as_object_mut)
        {
            for (i, k) in DETAIL_FIELDS.into_iter().enumerate() {
                if self.undefined_detail_fields & (1 << i) != 0 {
                    last.shift_remove(k);
                }
            }
            self.undefined_detail_fields = 0;
        }
    }

    fn apply_signature(&mut self) {
        let Some(i) = self.thinking else { return };
        self.finish_last_detail();
        let B::Thinking {
            thinking_signature, ..
        } = &mut self.output.content[i]
        else {
            return;
        };
        if !self.details.is_empty() {
            *thinking_signature = Some(felan_json::to_string(&json!(self.details)));
        } else if let Some(o) = &self.opaque {
            let mut val = json!({});
            if let Some(f) = &self.field {
                val["field"] = json!(f);
            }
            val["reasoning_opaque"] = json!(o);
            *thinking_signature = Some(felan_json::to_string(&val));
        }
    }
    pub fn chunk(&mut self, chunk: &Value, grammar: &HashMap<String, String>) {
        if self.output.response_id.as_deref().is_none_or(str::is_empty) {
            self.output.response_id = chunk["id"].as_str().map(str::to_owned);
        }
        if let Some(model) = chunk["model"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != self.model.id)
        {
            self.output
                .response_model
                .get_or_insert_with(|| model.into());
        }
        let ch = &chunk["choices"][0];
        if let Some(u) = chunk
            .get("usage")
            .filter(|v| !v.is_null())
            .or_else(|| ch.get("usage").filter(|v| !v.is_null()))
        {
            self.output.usage = usage(u, self.model, self.router);
        }
        if self.router
            && let Some(n) = ch["native_finish_reason"]
                .as_str()
                .filter(|s| !s.is_empty())
        {
            self.native = Some(n.into());
        }
        if let Some(r) = ch["finish_reason"].as_str().filter(|s| !s.is_empty()) {
            self.finish_seen = true;
            self.output.stop_reason = match r {
                "stop" | "end" => R::Stop,
                "length" => R::Length,
                "tool_calls" | "function_call" => R::ToolUse,
                _ => {
                    self.output.error_message = Some(format!("Provider finish_reason: {r}"));
                    R::Error
                }
            };
            self.output.raw_stop_reason = Some(
                if let Some(n) = self.native.as_deref().filter(|n| *n != r) {
                    if self.output.stop_reason == R::Error
                        && let Some(e) = &mut self.output.error_message
                    {
                        e.push_str(&format!(" (native_finish_reason: {n})"));
                    }
                    format!("{r}.{n}")
                } else {
                    r.into()
                },
            );
        }
        let d = &ch["delta"];
        for f in ["reasoning_content", "reasoning", "reasoning_text"] {
            if let Some(t) = d[f].as_str().filter(|s| !s.is_empty()) {
                let sig = if f == "reasoning" && self.model.provider == "opencode-go" {
                    "reasoning_content"
                } else {
                    f
                };
                self.field = Some(sig.into());
                let i = self.thinking(sig);
                if let B::Thinking { thinking, .. } = &mut self.output.content[i] {
                    thinking.push_str(t);
                }
                self.sender.push(E::ThinkingDelta {
                    content_index: i,
                    delta: t.into(),
                    partial: self.output.clone(),
                });
                break;
            }
        }
        if let Some(o) = d["reasoning_opaque"].as_str().filter(|s| !s.is_empty()) {
            self.thinking("");
            self.opaque = Some(o.into());
        }
        for detail in arr(&d["reasoning_details"])
            .iter()
            .filter_map(parse_streamed_detail)
        {
            self.detail(detail);
        }
        if let Some(t) = d["content"].as_str().filter(|s| !s.is_empty()) {
            let i = if let Some(i) = self.text {
                i
            } else {
                let i = self.output.content.len();
                self.output.content.push(B::Text {
                    text: Default::default(),
                    text_signature: None,
                });
                self.text = Some(i);
                self.sender.push(E::TextStart {
                    content_index: i,
                    partial: self.output.clone(),
                });
                i
            };
            if let B::Text { text, .. } = &mut self.output.content[i] {
                text.push_str(t);
            }
            self.sender.push(E::TextDelta {
                content_index: i,
                delta: t.into(),
                partial: self.output.clone(),
            });
        }
        for tc in arr(&d["tool_calls"]) {
            self.tool(tc, grammar)
        }
    }
    fn tool(&mut self, tc: &Value, grammar: &HashMap<String, String>) {
        let idx = tc["index"].as_i64();
        let id = s(&tc["id"]);
        let name = tc["function"]["name"]
            .as_str()
            .unwrap_or(s(&tc["custom"]["name"]));
        let custom = tc["custom"].is_object() && tc["function"].is_null();
        let key = grammar.get(name).map_or("input", String::as_str);
        let i = idx
            .and_then(|n| self.index.get(&n))
            .or_else(|| self.ids.get(id))
            .copied()
            .unwrap_or_else(|| {
                let i = self.output.content.len();
                let mut args = crate::JsonObject::new();
                let state = if custom {
                    args.insert(key.into(), json!(""));
                    Call::Custom {
                        key: key.into(),
                        input: String::new(),
                        started: false,
                    }
                } else {
                    Call::Json(Default::default())
                };
                self.calls.insert(i, state);
                self.output.content.push(B::ToolCall {
                    id: id.into(),
                    name: name.into(),
                    arguments: args,
                    thought_signature: None,
                    namespace: None,
                    arguments_error: None,
                });
                self.sender.push(E::ToolcallStart {
                    content_index: i,
                    partial: self.output.clone(),
                });
                i
            });
        if let Some(n) = idx {
            self.index.entry(n).or_insert(i);
        }
        if !id.is_empty() {
            self.ids.insert(id.into(), i);
        }
        let B::ToolCall {
            id: bid,
            name: bn,
            arguments,
            ..
        } = &mut self.output.content[i]
        else {
            return;
        };
        if bid.is_empty() {
            *bid = id.into();
        }
        if bn.is_empty() {
            *bn = name.into();
        }
        let Some(state) = self.calls.get_mut(&i) else {
            return;
        };
        if custom && matches!(state, Call::Json(_)) {
            let key = grammar.get(bn).map_or("input", String::as_str);
            arguments.clear();
            arguments.insert(key.into(), json!(""));
            *state = Call::Custom {
                key: key.into(),
                input: String::new(),
                started: false,
            };
        }
        let mut delta = String::new();
        match state {
            Call::Json(parser) => {
                if let Some(piece) = tc["function"]["arguments"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                {
                    delta.push_str(piece);
                    if let Value::Object(args) = parser.append(piece) {
                        *arguments = args;
                    }
                }
            }
            Call::Custom {
                key,
                input,
                started,
            } => {
                let piece = s(&tc["custom"]["input"]);
                if !piece.is_empty() {
                    input.push_str(piece);
                    arguments.insert(key.clone(), json!(input));
                    if !*started {
                        delta = format!("{{{}:\"", felan_json::to_string(&json!(key)));
                        *started = true;
                    }
                    let piece = felan_json::to_string(&json!(piece));
                    delta.push_str(&piece[1..piece.len() - 1]);
                }
            }
        }
        self.sender.push(E::ToolcallDelta {
            content_index: i,
            delta,
            partial: self.output.clone(),
        });
    }
    pub fn finish_blocks(&mut self) {
        for i in 0..self.output.content.len() {
            let e = match &self.output.content[i] {
                B::Text { text, .. } => E::TextEnd {
                    content_index: i,
                    content: text.to_string(),
                    partial: self.output.clone(),
                },
                B::Thinking { thinking, .. } => {
                    let content = thinking.to_string();
                    self.apply_signature();
                    E::ThinkingEnd {
                        content_index: i,
                        content,
                        partial: self.output.clone(),
                    }
                }
                B::ToolCall { .. } => {
                    match self.calls.remove(&i) {
                        Some(Call::Json(args)) => {
                            let (v, e) = args.finish();
                            if let B::ToolCall {
                                arguments,
                                arguments_error,
                                ..
                            } = &mut self.output.content[i]
                            {
                                if let Value::Object(o) = v {
                                    *arguments = o;
                                }
                                *arguments_error = e;
                            }
                        }
                        Some(Call::Custom { key, started, .. }) => {
                            let delta = if started {
                                "\"}".into()
                            } else {
                                format!("{{{}:\"\"}}", felan_json::to_string(&json!(key)))
                            };
                            self.sender.push(E::ToolcallDelta {
                                content_index: i,
                                delta,
                                partial: self.output.clone(),
                            });
                        }
                        None => {}
                    }
                    E::ToolcallEnd {
                        content_index: i,
                        tool_call: self.output.content[i].clone().convert_text(),
                        partial: self.output.clone(),
                    }
                }
                B::Image { .. } => continue,
            };
            self.sender.push(e);
        }
    }
    pub fn done(&mut self, requires_finish: bool) -> Result<(), String> {
        if !self.finish_seen && !requires_finish {
            self.output.stop_reason = if self
                .output
                .content
                .iter()
                .any(|b| matches!(b, B::ToolCall { .. }))
            {
                R::ToolUse
            } else {
                R::Stop
            };
        }
        if self.output.stop_reason == R::Stop
            && let Some(n) = &self.native
            && n.eq_ignore_ascii_case("malformed_response")
            && !self.output.content.iter().any(|b| {
                matches!(b, B::ToolCall { .. })
                    || matches!(b, B::Text { text, .. } if text.with_str(has_visible_text))
            })
        {
            return Err(format!(
                "OpenRouter returned an empty response (native_finish_reason: {n})"
            ));
        }
        if self.output.stop_reason == R::Error {
            return Err(self
                .output
                .error_message
                .clone()
                .unwrap_or_else(|| "Provider returned an error stop reason".into()));
        }
        if !self.finish_seen && requires_finish || self.output.stop_reason == R::Pending {
            return Err("Stream ended without finish_reason".into());
        }
        self.time();
        self.sender.push(E::Done {
            reason: self.output.stop_reason,
            message: self.output.clone().convert_text(),
        });
        Ok(())
    }
    fn time(&mut self) {
        self.output.duration_ms =
            Some((self.started.elapsed().as_secs_f64() * 1000.).round() as u64)
    }
    pub fn error(&mut self, e: String, aborted: bool) {
        self.apply_signature();
        self.time();
        self.output.stop_reason = if aborted { R::Aborted } else { R::Error };
        self.output.error_message = Some(e);
        self.sender.push(E::Error {
            reason: self.output.stop_reason,
            error: self.output.clone().convert_text(),
        })
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn a_retained_delta_only_serializes_its_own_text_and_usage() {
        let mut live = felan_json::parse(r#"{"role":"assistant","content":[{"type":"text","text":"a😀"}],"api":"openai-completions","provider":"openai","model":"test","usage":{"input":1,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":3,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"stopReason":"pending","timestamp":1}"#)
            .and_then(serde_json::from_value::<Msg>).unwrap();
        let event = E::TextDelta {
            content_index: 0,
            delta: "a😀".into(),
            partial: live.clone(),
        };
        let before = json!(&event);
        let B::Text { text, .. } = &mut live.content[0] else {
            panic!("expected text block")
        };
        text.push_str(" later");
        live.usage.output += 8.;
        let E::TextDelta { partial, .. } = &event else {
            unreachable!()
        };
        assert_eq!(json!(&event), before);
        assert_eq!(before["partial"]["content"][0]["text"], "a😀");
        assert_eq!(before["partial"]["usage"]["output"], 2.);
        let final_message: crate::AssistantMessage = live.convert_text();
        assert_eq!(json!(&final_message)["content"][0]["text"], "a😀 later");
        assert_eq!(json!(partial)["content"][0]["text"], "a😀");
    }
}
