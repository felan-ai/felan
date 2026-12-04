use crate::{history::derive_id, sse::syntax_error, truthy};
use felan_models::{
    AssistantMessageEvent as Event, AssistantMessageSnapshot as Message, ContentBlock as Block,
    EventSender, Model, SnapshotText, StopReason, Usage, arguments::Arguments,
    pricing::price_usage,
};
use indexmap::IndexMap;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Thinking,
}

#[derive(PartialEq, Eq, Hash)]
enum ToolKey {
    Index(u64),
    Id(String),
}

pub(crate) struct Reply<'a> {
    output: &'a mut Message,
    model: &'a Model,
    sender: &'a EventSender,
    current: Option<(usize, Kind)>,
    calls: IndexMap<ToolKey, (usize, Arguments)>,
}

impl<'a> Reply<'a> {
    pub(crate) fn new(output: &'a mut Message, model: &'a Model, sender: &'a EventSender) -> Self {
        sender.push(Event::Start {
            partial: output.clone(),
        });
        Self {
            output,
            model,
            sender,
            current: None,
            calls: IndexMap::new(),
        }
    }

    pub(crate) fn chunk(&mut self, chunk: &Value) -> Result<(), String> {
        if self.output.response_id.as_deref().is_none_or(str::is_empty) {
            self.output.response_id = chunk["id"].as_str().map(str::to_owned);
        }
        if truthy(&chunk["usage"]) {
            self.output.usage = usage(&chunk["usage"], self.model);
        }
        let choice = &chunk["choices"][0];
        if !truthy(choice) {
            return Ok(());
        }
        let reason = &choice["finish_reason"];
        if truthy(reason) {
            let reason = reason
                .as_str()
                .map_or_else(|| felan_json::to_string(reason), str::to_owned);
            self.output.stop_reason = match reason.as_str() {
                "stop" => StopReason::Stop,
                "length" | "model_length" => StopReason::Length,
                "tool_calls" => StopReason::ToolUse,
                _ => {
                    self.output.error_message = Some(format!("Provider stopped with: {reason}"));
                    StopReason::Error
                }
            };
            self.output.raw_stop_reason = Some(reason);
        }
        let delta = property(choice, "delta", "content")?;
        let content = &delta["content"];
        match content {
            Value::Null => {}
            Value::String(text) => self.append(Kind::Text, text),
            Value::Array(parts) => {
                for part in parts {
                    if let Some(text) = part.as_str() {
                        self.append(Kind::Text, text);
                    } else if part.is_null() {
                        return Err("Cannot read properties of null (reading 'type')".into());
                    } else if part["type"] == "thinking" {
                        let thinking = &part["thinking"];
                        if !thinking.is_null() && !thinking.is_array() {
                            return Err("(item.thinking ?? []).map is not a function".into());
                        }
                        let mut text = String::new();
                        for piece in thinking.as_array().into_iter().flatten() {
                            if piece.is_null() {
                                return Err(
                                    "Cannot read properties of null (reading 'text')".into()
                                );
                            }
                            if let Some(piece) = piece["text"].as_str() {
                                text.push_str(piece);
                            }
                        }
                        self.append(Kind::Thinking, &text);
                    } else if part["type"] == "text" {
                        self.append(Kind::Text, part["text"].as_str().unwrap_or_default());
                    }
                }
            }
            _ => return Err("contentItems is not iterable".into()),
        }
        let tool_calls = &delta["tool_calls"];
        if truthy(tool_calls) {
            let calls = tool_calls.as_array().ok_or("toolCalls is not iterable")?;
            for call in calls {
                self.tool_call(call)?;
            }
        }
        Ok(())
    }

    fn append(&mut self, kind: Kind, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let index = if let Some((index, previous)) = self.current
            && kind == previous
        {
            index
        } else {
            self.finish_current();
            let index = self.output.content.len();
            self.current = Some((index, kind));
            self.output.content.push(match kind {
                Kind::Text => Block::Text {
                    text: SnapshotText::default(),
                    text_signature: None,
                },
                Kind::Thinking => Block::Thinking {
                    thinking: SnapshotText::default(),
                    thinking_signature: None,
                    redacted: None,
                },
            });
            let partial = self.output.clone();
            self.sender.push(match kind {
                Kind::Text => Event::TextStart {
                    content_index: index,
                    partial,
                },
                Kind::Thinking => Event::ThinkingStart {
                    content_index: index,
                    partial,
                },
            });
            index
        };
        match &mut self.output.content[index] {
            Block::Text { text, .. } | Block::Thinking { thinking: text, .. } => {
                text.push_str(delta)
            }
            _ => return,
        }
        let partial = self.output.clone();
        self.sender.push(match kind {
            Kind::Text => Event::TextDelta {
                content_index: index,
                delta: delta.into(),
                partial,
            },
            Kind::Thinking => Event::ThinkingDelta {
                content_index: index,
                delta: delta.into(),
                partial,
            },
        });
    }

    fn finish_current(&mut self) {
        if let Some((content_index, _)) = self.current.take() {
            let event = match &self.output.content[content_index] {
                Block::Text { text, .. } => Event::TextEnd {
                    content_index,
                    content: text.to_string(),
                    partial: self.output.clone(),
                },
                Block::Thinking { thinking, .. } => Event::ThinkingEnd {
                    content_index,
                    content: thinking.to_string(),
                    partial: self.output.clone(),
                },
                _ => return,
            };
            self.sender.push(event);
        }
    }

    fn tool_call(&mut self, call: &Value) -> Result<(), String> {
        self.finish_current();
        if call.is_null() {
            return Err("Cannot read properties of null (reading 'id')".into());
        }
        let index = &call["index"];
        let id = call["id"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "null")
            .map_or_else(
                || {
                    derive_id(
                        &format!(
                            "toolcall:{}",
                            index.as_str().map_or_else(
                                || {
                                    if index.is_null() {
                                        "0".into()
                                    } else {
                                        felan_json::to_string(index)
                                    }
                                },
                                str::to_owned
                            )
                        ),
                        0,
                    )
                },
                str::to_owned,
            );
        let key = if let Some(index) = index.as_f64() {
            ToolKey::Index(if index == 0. { 0 } else { index.to_bits() })
        } else {
            ToolKey::Id(index.as_str().unwrap_or(&id).into())
        };
        let new = !self.calls.contains_key(&key);
        let function = property(call, "function", if new { "name" } else { "arguments" })?;
        let (content_index, arguments) = self.calls.entry(key).or_insert_with(|| {
            let content_index = self.output.content.len();
            self.output.content.push(Block::ToolCall {
                id,
                name: function["name"].as_str().unwrap_or_default().into(),
                arguments: Default::default(),
                thought_signature: None,
                namespace: None,
                arguments_error: None,
            });
            self.sender.push(Event::ToolcallStart {
                content_index,
                partial: self.output.clone(),
            });
            (content_index, Arguments::default())
        });
        let arg = &function["arguments"];
        let delta = arg.as_str().map_or_else(
            || {
                if truthy(arg) {
                    felan_json::to_string(arg)
                } else {
                    "{}".into()
                }
            },
            str::to_owned,
        );
        if let Block::ToolCall {
            arguments: partial, ..
        } = &mut self.output.content[*content_index]
        {
            *partial = match arguments.append(&delta) {
                Value::Object(object) => object,
                _ => Default::default(),
            };
        }
        self.sender.push(Event::ToolcallDelta {
            content_index: *content_index,
            delta,
            partial: self.output.clone(),
        });
        Ok(())
    }

    pub(crate) fn finish(mut self) {
        self.finish_current();
        for (content_index, args) in self.calls.into_values() {
            let (final_args, error) = args.finish_with(syntax_error);
            let block = &mut self.output.content[content_index];
            if let Block::ToolCall {
                arguments,
                arguments_error,
                ..
            } = block
            {
                if let Value::Object(final_args) = final_args {
                    *arguments = final_args;
                }
                *arguments_error = error;
            }
            self.sender.push(Event::ToolcallEnd {
                content_index,
                tool_call: block.clone().convert_text(),
                partial: self.output.clone(),
            });
        }
    }
}

fn property<'a>(value: &'a Value, key: &str, read: &str) -> Result<&'a Value, String> {
    match value.get(key) {
        None => Err(format!(
            "Cannot read properties of undefined (reading '{read}')"
        )),
        Some(Value::Null) => Err(format!("Cannot read properties of null (reading '{read}')")),
        Some(value) => Ok(value),
    }
}

fn usage(raw: &Value, model: &Model) -> Usage {
    let prompt = raw["prompt_tokens"].as_f64().unwrap_or_default();
    let cache_read = [
        &raw["promptTokensDetails"]["cachedTokens"],
        &raw["prompt_tokens_details"]["cached_tokens"],
        &raw["promptTokenDetails"]["cachedTokens"],
        &raw["prompt_token_details"]["cached_tokens"],
        &raw["numCachedTokens"],
        &raw["num_cached_tokens"],
    ]
    .into_iter()
    .find(|v| !v.is_null())
    .and_then(Value::as_f64)
    .unwrap_or_default()
    .max(0.)
    .min(prompt);
    let input = (prompt - cache_read).max(0.);
    let output = raw["completion_tokens"].as_f64().unwrap_or_default();
    let total_tokens = raw["total_tokens"]
        .as_f64()
        .filter(|n| *n != 0.)
        .unwrap_or(input + output + cache_read + 0.);
    let mut usage = Usage {
        input,
        output,
        cache_read,
        total_tokens,
        ..Default::default()
    };
    price_usage(&mut usage, &model.cost, Some(-1.));
    usage
}
