use crate::{VERTEX, http::syntax_error, now_ms, request::fields};
use felan_models::{
    AssistantMessageEvent as Event, AssistantMessageSnapshot as AssistantMessage, ContentBlock,
    EventSender, Model, StopReason, StreamOptions, Usage, pricing::price_usage,
};
use futures::StreamExt;
use reqwest::Response;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) async fn read(
    response: Response,
    model: &Model,
    options: &StreamOptions,
    sender: &EventSender,
    output: &mut AssistantMessage,
) -> Result<(), String> {
    sender.push(Event::Start {
        partial: output.clone(),
    });
    if matches!(response.status().as_u16(), 204 | 205) {
        return Err("Response body is empty".into());
    }
    let headers = options.on_provider_stream_event.as_ref().map(|_| {
        let mut map = Map::new();
        let headers = response.headers();
        let mut names: Vec<_> = headers.keys().collect();
        names.sort_unstable_by_key(|name| name.as_str());
        for name in names {
            let joined = headers
                .get_all(name)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .collect::<Vec<_>>()
                .join(", ");
            map.insert(name.as_str().into(), json!(joined));
        }
        json!({"headers":map})
    });
    let mut input = response.bytes_stream();
    let mut state = Reply {
        sender,
        output,
        current: None,
        chunks: 0,
        prompt_block: None,
        model,
    };
    let mut sse = Sse::default();
    loop {
        let item = tokio::select! {
            biased;
            _ = options.signal.cancelled() => return Err("This operation was aborted".into()),
            value = input.next() => value,
        };
        let Some(item) = item else {
            break;
        };
        let bytes = item.map_err(|error| {
            if error.is_body() || error.is_decode() {
                "terminated: other side closed (UND_ERR_SOCKET)"
            } else {
                "terminated"
            }
        })?;
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
            && let Ok(value) = felan_json::parse(&String::from_utf8_lossy(&bytes))
        {
            stream_error(&value)?;
        }
        sse.bytes.extend_from_slice(&bytes);
        while let Some(event) = sse.event() {
            let event = String::from_utf8_lossy(event);
            let event = event.trim_start_matches('\u{feff}').trim();
            if let Some(data) = event.strip_prefix("data:") {
                let data = data.trim();
                let mut value = felan_json::parse(data).map_err(|err| syntax_error(data, &err))?;
                stream_error(&value)?;
                value = sdk_chunk(value, model.api == VERTEX);
                if let Some(hook) = &options.on_provider_stream_event {
                    value["sdkHttpResponse"] = headers.clone().unwrap_or_default();
                    hook(value.clone(), model.clone()).await?;
                }
                state.push(&value)?;
            }
        }
        sse.compact();
    }
    if !String::from_utf8_lossy(&sse.bytes[sse.start..])
        .trim()
        .is_empty()
    {
        return Err("Incomplete JSON segment at the end".into());
    }
    state.finish(options)
}

#[derive(Default)]
struct Sse {
    bytes: Vec<u8>,
    start: usize,
    scan: usize,
}

impl Sse {
    fn event(&mut self) -> Option<&[u8]> {
        while self.scan + 1 < self.bytes.len() {
            let i = self.scan;
            let rest = &self.bytes[i..];
            let width = if rest.starts_with(b"\n\n") || rest.starts_with(b"\r\r") {
                2
            } else if rest.starts_with(b"\r\n\r\n") {
                4
            } else if rest.len() < 4 && b"\r\n\r\n".starts_with(rest) {
                break;
            } else {
                self.scan += 1;
                continue;
            };
            let start = self.start;
            self.start = i + width;
            self.scan = self.start;
            return Some(&self.bytes[start..i]);
        }
        None
    }

    fn compact(&mut self) {
        if self.start != 0 {
            self.bytes.drain(..self.start);
            self.scan -= self.start;
            self.start = 0;
        }
    }
}

fn stream_error(value: &Value) -> Result<(), String> {
    let error = &value["error"];
    if error["code"]
        .as_f64()
        .is_some_and(|n| (400. ..600.).contains(&n))
    {
        let status = error
            .get("status")
            .map_or_else(|| "undefined".into(), js_string);
        return Err(format!(
            "got status: {status}. {}",
            felan_json::to_string(value)
        ));
    }
    Ok(())
}

fn sdk_chunk(mut value: Value, vertex: bool) -> Value {
    if !vertex && let Some(candidates) = value.get_mut("candidates").and_then(Value::as_array_mut) {
        for candidate in candidates {
            *candidate = fields(
                candidate,
                &[
                    "content",
                    "citationMetadata",
                    "tokenCount",
                    "finishReason",
                    "groundingMetadata",
                    "avgLogprobs",
                    "index",
                    "logprobsResult",
                    "safetyRatings",
                    "urlContextMetadata",
                    "continuationToken",
                ],
            );
        }
    }
    let keys: &[&str] = if vertex {
        &[
            "sdkHttpResponse",
            "candidates",
            "createTime",
            "modelVersion",
            "promptFeedback",
            "responseId",
            "usageMetadata",
        ]
    } else {
        &[
            "sdkHttpResponse",
            "candidates",
            "modelVersion",
            "promptFeedback",
            "responseId",
            "usageMetadata",
            "modelStatus",
        ]
    };
    fields(&mut value, keys)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Thinking,
}

struct Reply<'a> {
    sender: &'a EventSender,
    output: &'a mut AssistantMessage,
    current: Option<Kind>,
    chunks: usize,
    prompt_block: Option<String>,
    model: &'a Model,
}

impl Reply<'_> {
    fn push(&mut self, value: &Value) -> Result<(), String> {
        self.chunks += 1;
        if self.prompt_block.is_none()
            && value["promptFeedback"]["blockReason"]
                .as_str()
                .is_some_and(|v| !v.is_empty())
        {
            self.prompt_block = Some(prompt_block(self.label(), &value["promptFeedback"]));
        }
        if self.output.response_id.as_deref().is_none_or(str::is_empty) {
            self.output.response_id = value["responseId"].as_str().map(str::to_owned);
        }
        let candidate = &value["candidates"][0];
        if let Some(parts) = candidate["content"]["parts"].as_array() {
            for part in parts {
                if let Some(text) = part.get("text") {
                    self.text(part, text);
                }
                if let Some(call) = part.get("functionCall").filter(|v| !v.is_null()) {
                    self.call(part, call)?;
                }
            }
        } else if !candidate["content"]["parts"].is_null() {
            return Err("candidate.content.parts is not iterable".into());
        }
        if let Some(reason) = candidate["finishReason"].as_str().filter(|s| !s.is_empty()) {
            self.output.raw_stop_reason = Some(reason.into());
            self.output.stop_reason = stop_reason(reason)?;
            if self.output.stop_reason == StopReason::Stop
                && self
                    .output
                    .content
                    .iter()
                    .any(|b| matches!(b, ContentBlock::ToolCall { .. }))
            {
                self.output.stop_reason = StopReason::ToolUse;
            }
        }
        let usage = &value["usageMetadata"];
        if !usage.is_null() {
            let number = |name| usage[name].as_f64().unwrap_or(0.);
            let cache = number("cachedContentTokenCount");
            let thought = number("thoughtsTokenCount");
            self.output.usage = Usage {
                input: number("promptTokenCount") - cache,
                output: number("candidatesTokenCount") + thought,
                cache_read: cache,
                reasoning: Some(thought),
                total_tokens: number("totalTokenCount"),
                ..Usage::default()
            };
            price_usage(&mut self.output.usage, &self.model.cost, None);
        }
        Ok(())
    }

    fn label(&self) -> &'static str {
        if self.model.api == VERTEX {
            "Google Vertex"
        } else {
            "Google"
        }
    }

    fn text(&mut self, part: &Value, value: &Value) {
        let kind = if part["thought"] == true {
            Kind::Thinking
        } else {
            Kind::Text
        };
        if self.current != Some(kind) {
            self.end_text();
            self.current = Some(kind);
            self.output.content.push(match kind {
                Kind::Text => ContentBlock::Text {
                    text: Default::default(),
                    text_signature: None,
                },
                Kind::Thinking => ContentBlock::Thinking {
                    thinking: Default::default(),
                    thinking_signature: None,
                    redacted: None,
                },
            });
            let content_index = self.output.content.len() - 1;
            let partial = self.output.clone();
            self.sender.push(match kind {
                Kind::Text => Event::TextStart {
                    content_index,
                    partial,
                },
                Kind::Thinking => Event::ThinkingStart {
                    content_index,
                    partial,
                },
            });
        }
        let delta = js_string(value);
        let signature = part["thoughtSignature"].as_str().filter(|s| !s.is_empty());
        match self.output.content.last_mut() {
            Some(ContentBlock::Text {
                text,
                text_signature,
            }) => {
                text.push_str(&delta);
                if let Some(s) = signature {
                    *text_signature = Some(s.into());
                }
            }
            Some(ContentBlock::Thinking {
                thinking,
                thinking_signature,
                ..
            }) => {
                thinking.push_str(&delta);
                if let Some(s) = signature {
                    *thinking_signature = Some(s.into());
                }
            }
            _ => return,
        }
        let content_index = self.output.content.len() - 1;
        let partial = self.output.clone();
        self.sender.push(match kind {
            Kind::Text => Event::TextDelta {
                content_index,
                delta,
                partial,
            },
            Kind::Thinking => Event::ThinkingDelta {
                content_index,
                delta,
                partial,
            },
        });
    }

    fn end_text(&mut self) {
        if self.current.take().is_none() {
            return;
        }
        let content_index = self.output.content.len() - 1;
        match &self.output.content[content_index] {
            ContentBlock::Text { text, .. } => self.sender.push(Event::TextEnd {
                content_index,
                content: text.to_string(),
                partial: self.output.clone(),
            }),
            ContentBlock::Thinking { thinking, .. } => self.sender.push(Event::ThinkingEnd {
                content_index,
                content: thinking.to_string(),
                partial: self.output.clone(),
            }),
            _ => {}
        }
    }

    fn call(&mut self, part: &Value, call: &Value) -> Result<(), String> {
        static GEMINI_ID: AtomicU64 = AtomicU64::new(0);
        static VERTEX_ID: AtomicU64 = AtomicU64::new(0);
        self.end_text();
        let name = call["name"].as_str().unwrap_or_default();
        let provided = call["id"].as_str().filter(|s| !s.is_empty());
        let id =
            provided
                .filter(|id| {
                    !self.output.content.iter().any(
                        |b| matches!(b, ContentBlock::ToolCall { id: other, .. } if other == *id),
                    )
                })
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let counter = if self.model.api == VERTEX {
                        &VERTEX_ID
                    } else {
                        &GEMINI_ID
                    };
                    let name = call
                        .get("name")
                        .map_or_else(|| "undefined".to_owned(), js_string);
                    format!(
                        "{name}_{}_{}",
                        now_ms(),
                        counter.fetch_add(1, Ordering::Relaxed) + 1
                    )
                });
        let arguments = match &call["args"] {
            Value::Null => Map::new(),
            Value::Object(args) => args.clone(),
            _ => return Err("Google function call arguments must be an object".into()),
        };
        let delta = call
            .get("args")
            .filter(|v| !v.is_null())
            .map_or_else(|| "{}".into(), felan_json::to_string);
        let tool_call = ContentBlock::ToolCall {
            id,
            name: name.into(),
            arguments,
            thought_signature: part["thoughtSignature"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            namespace: None,
            arguments_error: None,
        };
        let content_index = self.output.content.len();
        self.output.content.push(tool_call.clone());
        self.sender.push(Event::ToolcallStart {
            content_index,
            partial: self.output.clone(),
        });
        self.sender.push(Event::ToolcallDelta {
            content_index,
            delta,
            partial: self.output.clone(),
        });
        self.sender.push(Event::ToolcallEnd {
            content_index,
            tool_call: tool_call.convert_text(),
            partial: self.output.clone(),
        });
        Ok(())
    }

    fn finish(mut self, options: &StreamOptions) -> Result<(), String> {
        self.end_text();
        if options.signal.is_cancelled() {
            return Err("Request was aborted".into());
        }
        match self.output.stop_reason {
            StopReason::Pending => {
                let label = self.label();
                let count = self.chunks;
                let unit = if count == 1 { "chunk" } else { "chunks" };
                Err(self.prompt_block.unwrap_or_else(|| format!("{label} stream ended without a finish reason after receiving {count} {unit}")))
            }
            StopReason::Error | StopReason::Aborted => {
                Err(self.output.raw_stop_reason.as_ref().map_or_else(
                    || "An unknown error occurred".into(),
                    |reason| format!("Provider stopped with: {reason}"),
                ))
            }
            _ => Ok(()),
        }
    }
}

fn stop_reason(reason: &str) -> Result<StopReason, String> {
    Ok(match reason {
        "STOP" => StopReason::Stop,
        "MAX_TOKENS" | "CONTINUATION" => StopReason::Length,
        "BLOCKLIST"
        | "PROHIBITED_CONTENT"
        | "SPII"
        | "SAFETY"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "IMAGE_RECITATION"
        | "IMAGE_OTHER"
        | "RECITATION"
        | "FINISH_REASON_UNSPECIFIED"
        | "OTHER"
        | "LANGUAGE"
        | "MALFORMED_FUNCTION_CALL"
        | "UNEXPECTED_TOOL_CALL"
        | "TOO_MANY_TOOL_CALLS"
        | "NO_IMAGE"
        | "MISSING_THOUGHT_SIGNATURE"
        | "MALFORMED_RESPONSE"
        | "ESCALATION"
        | "PUP_LIMITED_DISABLED"
        | "MODEL_ARMOR" => StopReason::Error,
        _ => return Err(format!("Unhandled stop reason: {reason}")),
    })
}

fn prompt_block(label: &str, feedback: &Value) -> String {
    let reason = feedback["blockReason"].as_str().unwrap_or("unknown reason");
    let mut message = format!("{label} prompt blocked: {reason}");
    if let Some(detail) = feedback["blockReasonMessage"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        message.push_str(". ");
        message.push_str(detail);
    }
    let ratings: Vec<_> = feedback["safetyRatings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let category = v["category"].as_str().filter(|s| !s.is_empty())?;
            Some(
                v["probability"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| category.to_owned(), |p| format!("{category} ({p})")),
            )
        })
        .collect();
    if !ratings.is_empty() {
        let label = if ratings.len() == 1 {
            "rating"
        } else {
            "ratings"
        };
        message.push_str(&format!(". Safety {label}: {}", ratings.join(", ")));
    }
    message
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Object(_) => "[object Object]".into(),
        Value::Array(values) => values
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        _ => felan_json::to_string(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_recorded_frames_one_byte_at_a_time() {
        let source = include_str!("../tests/matrix.jsonl");
        let case = source
            .lines()
            .map(|line| felan_json::parse(line).unwrap())
            .find(|c| c["name"] == "google:compound-stream")
            .unwrap();
        let mut sse = Sse::default();
        let mut actual = vec![];
        for byte in case["responses"][0]["body"].as_str().unwrap().bytes() {
            sse.bytes.push(byte);
            while let Some(event) = sse.event() {
                let event = std::str::from_utf8(event).unwrap();
                let data = event.strip_prefix("data:").unwrap().trim();
                actual.push(sdk_chunk(felan_json::parse(data).unwrap(), false));
            }
            sse.compact();
        }
        assert!(sse.bytes.is_empty());
        let mut expected = case["expected"]["chunks"].as_array().unwrap().clone();
        for chunk in &mut expected {
            chunk
                .as_object_mut()
                .unwrap()
                .shift_remove("sdkHttpResponse");
        }
        assert_eq!(actual, expected);
    }
}
