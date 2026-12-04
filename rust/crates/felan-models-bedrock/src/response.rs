use crate::{
    API, eventstream,
    history::{arr, decode_base64, s},
    http::{self, Failure, syntax_error},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use felan_models::{
    AssistantMessageEvent as E, AssistantMessageSnapshot, ContentBlock as B, EventSender, Model,
    StopReason as R, StreamOptions, Usage, arguments::Arguments,
};
use reqwest::Response;
use serde_json::Value;
use std::collections::HashMap;

const REDACTED: &str = "[Reasoning redacted]";

struct Block {
    index: usize,
    arguments: Option<Arguments>,
    redacted_bytes: Vec<u8>,
}
impl Block {
    fn new(index: usize) -> Self {
        Self {
            index,
            arguments: None,
            redacted_bytes: vec![],
        }
    }
}

pub(crate) struct Output {
    pub(crate) message: AssistantMessageSnapshot,
    open: HashMap<Option<i64>, Block>,
    sender: EventSender,
}

impl Output {
    pub(crate) fn new(model: &Model, timestamp: i64, sender: EventSender) -> Self {
        Self {
            message: AssistantMessageSnapshot {
                role: Default::default(),
                content: vec![],
                api: API.into(),
                provider: model.provider.clone(),
                model: model.id.clone(),
                usage: Usage::default(),
                stop_reason: R::Pending,
                timestamp,
                response_id: None,
                response_model: None,
                end_turn: None,
                raw_stop_reason: None,
                provider_thinking_level: None,
                thinking_level: None,
                diagnostics: None,
                deferred: None,
                error_message: None,
                duration_ms: None,
            },
            open: HashMap::new(),
            sender,
        }
    }

    pub(crate) fn add_diagnostic(&mut self, diagnostic: Value) {
        self.message
            .diagnostics
            .get_or_insert_with(Vec::new)
            .push(diagnostic);
    }

    fn start_block(&mut self, key: Option<i64>, block: B<felan_models::SnapshotText>) -> usize {
        let index = self.message.content.len();
        let mut open = Block::new(index);
        if matches!(block, B::ToolCall { .. }) {
            open.arguments = Some(Arguments::default());
        }
        self.open.insert(key, open);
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
            B::Image { .. } => unreachable!(),
        });
        index
    }

    fn text_delta(&mut self, key: Option<i64>, delta: &str) {
        let index = self.open.get(&key).map(|b| b.index).unwrap_or_else(|| {
            self.start_block(
                key,
                B::Text {
                    text: "".into(),
                    text_signature: None,
                },
            )
        });
        if let B::Text { text, .. } = &mut self.message.content[index] {
            text.push_str(delta);
            self.sender.push(E::TextDelta {
                content_index: index,
                delta: delta.into(),
                partial: self.message.clone(),
            });
        }
    }

    fn tool_delta(&mut self, key: Option<i64>, delta: &str) {
        if let Some(block) = self.open.get_mut(&key)
            && let B::ToolCall { arguments, .. } = &mut self.message.content[block.index]
            && let Some(reader) = &mut block.arguments
        {
            if let Value::Object(value) = reader.append(delta) {
                *arguments = value;
            }
            self.sender.push(E::ToolcallDelta {
                content_index: block.index,
                delta: delta.into(),
                partial: self.message.clone(),
            });
        }
    }

    fn thinking_delta(&mut self, key: Option<i64>, delta: &Value) -> Result<(), Failure> {
        let index = self.open.get(&key).map(|b| b.index).unwrap_or_else(|| {
            self.start_block(
                key,
                B::Thinking {
                    thinking: "".into(),
                    thinking_signature: Some(String::new()),
                    redacted: None,
                },
            )
        });
        let block = &mut self.message.content[index];
        if let B::Thinking { thinking, .. } = block
            && let Some(text) = delta["text"].as_str().filter(|s| !s.is_empty())
        {
            thinking.push_str(text);
            self.sender.push(E::ThinkingDelta {
                content_index: index,
                delta: text.into(),
                partial: self.message.clone(),
            });
        }
        let block = &mut self.message.content[index];
        if let B::Thinking {
            thinking,
            thinking_signature,
            redacted,
        } = block
        {
            if *redacted != Some(true)
                && let Some(signature) = delta["signature"].as_str()
            {
                thinking_signature
                    .get_or_insert_with(String::new)
                    .push_str(signature);
            }
            if let Some(encoded) = delta["redactedContent"].as_str().filter(|s| !s.is_empty()) {
                let bytes = decode_base64(encoded)?;
                if bytes.is_empty() {
                    return Ok(());
                }
                if *redacted != Some(true) {
                    *redacted = Some(true);
                    *thinking_signature = Some(String::new());
                    thinking.push_str(REDACTED);
                    self.sender.push(E::ThinkingDelta {
                        content_index: index,
                        delta: REDACTED.into(),
                        partial: self.message.clone(),
                    });
                }
                if let Some(block) = self.open.get_mut(&key) {
                    block.redacted_bytes.extend(bytes);
                }
            }
        }
        Ok(())
    }

    fn flush_redacted(message: &mut AssistantMessageSnapshot, block: &Block) {
        if !block.redacted_bytes.is_empty()
            && let B::Thinking {
                thinking_signature, ..
            } = &mut message.content[block.index]
        {
            *thinking_signature = Some(STANDARD.encode(&block.redacted_bytes));
        }
    }

    fn stop_block(&mut self, key: Option<i64>) {
        let Some(block) = self.open.remove(&key) else {
            return;
        };
        let index = block.index;
        Self::flush_redacted(&mut self.message, &block);
        let block_value = &mut self.message.content[index];
        let event = match block_value {
            B::Text { text, .. } => E::TextEnd {
                content_index: index,
                content: text.to_string(),
                partial: self.message.clone(),
            },
            B::Thinking { thinking, .. } => E::ThinkingEnd {
                content_index: index,
                content: thinking.to_string(),
                partial: self.message.clone(),
            },
            B::ToolCall {
                arguments,
                arguments_error,
                ..
            } => {
                if let Some(reader) = block.arguments {
                    let (value, error) = reader.finish_with(syntax_error);
                    if let Value::Object(value) = value {
                        *arguments = value;
                    }
                    *arguments_error = error;
                }
                E::ToolcallEnd {
                    content_index: index,
                    tool_call: block_value.clone().convert_text(),
                    partial: self.message.clone(),
                }
            }
            B::Image { .. } => return,
        };
        self.sender.push(event);
    }

    fn metadata(&mut self, model: &Model, metadata: &Value) {
        if let Some(usage) = metadata.get("usage") {
            let get = |key| usage[key].as_f64().unwrap_or(0.);
            let u = &mut self.message.usage;
            u.input = get("inputTokens");
            u.output = get("outputTokens");
            u.cache_read = get("cacheReadInputTokens");
            u.cache_write = get("cacheWriteInputTokens");
            u.total_tokens = usage["totalTokens"]
                .as_f64()
                .filter(|f| *f != 0.)
                .unwrap_or(u.input + u.output);
            u.cache_write1h = usage.get("cacheDetails").map(|details| {
                arr(details)
                    .iter()
                    .filter(|d| d["ttl"] == "1h")
                    .filter_map(|d| d["inputTokens"].as_f64())
                    .sum()
            });
            felan_models::pricing::price_usage(u, &model.cost, Some(-1.));
        }
    }

    fn event(&mut self, model: &Model, event: Value) -> Result<(), Failure> {
        let Value::Object(item) = event else {
            return Ok(());
        };
        let Some((kind, value)) = item.into_iter().next() else {
            return Ok(());
        };
        let block = value["contentBlockIndex"].as_i64();
        match kind.as_str() {
            "messageStart" => {
                if value["role"] != "assistant" {
                    return Err(
                        "Unexpected assistant message start but got user message start instead"
                            .into(),
                    );
                }
                self.sender.push(E::Start {
                    partial: self.message.clone(),
                });
            }
            "contentBlockStart" => {
                if let Some(tool) = value["start"].get("toolUse") {
                    self.start_block(
                        block,
                        B::ToolCall {
                            id: s(&tool["toolUseId"]).into(),
                            name: s(&tool["name"]).into(),
                            arguments: Default::default(),
                            thought_signature: None,
                            namespace: None,
                            arguments_error: None,
                        },
                    );
                }
            }
            "contentBlockDelta" => {
                let delta = &value["delta"];
                if let Some(text) = delta["text"].as_str() {
                    self.text_delta(block, text);
                } else if let Some(tool) = delta.get("toolUse") {
                    self.tool_delta(block, s(&tool["input"]));
                } else if let Some(thinking) = delta.get("reasoningContent") {
                    self.thinking_delta(block, thinking)?;
                }
            }
            "contentBlockStop" => self.stop_block(block),
            "messageStop" => {
                let reason = value["stopReason"].as_str();
                self.message.raw_stop_reason = reason.map(str::to_owned);
                self.message.stop_reason = match reason {
                    Some("end_turn" | "stop_sequence") => R::Stop,
                    Some("max_tokens" | "model_context_window_exceeded") => R::Length,
                    Some("tool_use") => R::ToolUse,
                    reason => {
                        if let Some(reason) = reason.filter(|s| !s.is_empty()) {
                            self.message.error_message =
                                Some(format!("Provider stopped with: {reason}"));
                        }
                        R::Error
                    }
                };
            }
            "metadata" => self.metadata(model, &value),
            "internalServerException"
            | "modelStreamErrorException"
            | "validationException"
            | "throttlingException"
            | "serviceUnavailableException" => {
                return Err(felan_json::to_string(&value).into());
            }
            _ => {}
        }
        Ok(())
    }

    async fn frame(
        &mut self,
        model: &Model,
        options: &StreamOptions,
        data: &[u8],
    ) -> Result<(), Failure> {
        if let Some(event) = eventstream::decode(data)? {
            if let Some(hook) = &options.on_provider_stream_event {
                hook(event.clone(), model.clone()).await?;
            }
            self.event(model, event)?;
        }
        Ok(())
    }

    pub(crate) async fn read(
        &mut self,
        model: &Model,
        options: &StreamOptions,
        mut response: Response,
    ) -> Result<(), Failure> {
        let id = http::request_id(&response);
        let result = async {
            let mut partial = Vec::<u8>::new();
            loop {
                let chunk = tokio::select! {
                    biased;
                    _ = options.signal.cancelled() => return Err("aborted".into()),
                    result = response.chunk() => result.map_err(|_| Failure::from("aborted"))?,
                };
                let Some(chunk) = chunk else {
                    break;
                };
                let mut input = chunk.as_ref();
                while !input.is_empty() {
                    if options.signal.is_cancelled() {
                        return Err("aborted".into());
                    }
                    if partial.is_empty()
                        && let Some(length) = eventstream::frame_length(input)?
                        && let Some((frame, rest)) = input.split_at_checked(length)
                    {
                        self.frame(model, options, frame).await?;
                        input = rest;
                        continue;
                    }
                    while partial.len() < 4 && !input.is_empty() {
                        let (prefix, rest) = input.split_at((4 - partial.len()).min(input.len()));
                        partial.extend_from_slice(prefix);
                        input = rest;
                    }
                    let Some(length) = eventstream::frame_length(&partial)? else {
                        continue;
                    };
                    let (more, rest) = input.split_at((length - partial.len()).min(input.len()));
                    partial.extend_from_slice(more);
                    input = rest;
                    if partial.len() == length {
                        self.frame(model, options, &partial).await?;
                        partial.clear();
                    }
                }
            }
            if partial.len() >= 4 {
                return Err("Truncated event message received.".into());
            }
            match self.message.stop_reason {
                R::Pending => Err("Bedrock stream ended without a stop reason".into()),
                R::Error | R::Aborted => Err(self
                    .message
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "An unknown error occurred".into())
                    .into()),
                _ => Ok(()),
            }
        }
        .await;
        result.map_err(|error: Failure| Failure {
            request_id: error.request_id.or(id),
            ..error
        })
    }

    pub(crate) fn finish(
        mut self,
        result: Result<(), Failure>,
        aborted: bool,
        timestamp: i64,
        duration_ms: u64,
    ) {
        for block in self.open.into_values() {
            Self::flush_redacted(&mut self.message, &block);
        }
        self.message.duration_ms = Some(duration_ms);
        if let Err(failure) = result {
            self.message.stop_reason = if aborted { R::Aborted } else { R::Error };
            self.message.error_message = Some(failure.formatted());
            if !aborted && let Some(diagnostic) = failure.diagnostic(timestamp) {
                self.message
                    .diagnostics
                    .get_or_insert_with(Vec::new)
                    .push(diagnostic);
            }
            self.sender.push(E::Error {
                reason: self.message.stop_reason,
                error: self.message.convert_text(),
            });
        } else {
            self.sender.push(E::Done {
                reason: self.message.stop_reason,
                message: self.message.convert_text(),
            });
        }
    }
}
