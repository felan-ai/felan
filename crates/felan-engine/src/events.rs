use crate::bridge::tool_id;
use crate::*;
use felan_agent::AgentEvent as E;
impl AgentSession {
    pub(crate) fn completed_turn(
        &self,
        n: usize,
    ) -> Option<(Value, String, Vec<Value>, Vec<String>)> {
        let messages = self.finalized.lock().unwrap();
        let split = messages.len().checked_sub(n)?;
        let (m, id) = messages.get(split.checked_sub(1)?)?;
        let (results, ids) = messages[split..].iter().cloned().unzip();
        Some((m.clone(), id.clone(), results, ids))
    }
    fn replace_last_message(&self, message: &Value) {
        let history = self.agent.read_messages(|history| {
            let mut history = history.to_vec();
            if let Some(last) = history.last_mut() {
                *last = message.clone();
            }
            history
        });
        self.agent.set_messages(history);
        self.edited.store(true, Ordering::Release);
    }

    pub(crate) async fn event(&self, event: E) -> Result<()> {
        self.event_from(event, None).await
    }
    pub(crate) async fn event_from(&self, mut event: E, parent: Option<&str>) -> Result<()> {
        if let E::MessageStart { message } | E::MessageEnd { message } = &mut event
            && message["api"] == "pi-messages"
            && message["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| {
                    diagnostics
                        .iter()
                        .any(|entry| entry["type"] == "pi_messages_response_failure")
                })
            && let Some(fields) = message.as_object_mut()
            && let Some(index) = fields.keys().position(|key| key == "timestamp")
            && let Some(error) = fields.shift_remove("errorMessage")
        {
            fields.shift_insert(index, "errorMessage".into(), error);
        }
        if let E::MessageStart { message } | E::MessageEnd { message } = &mut event
            && matches!(
                message["api"].as_str(),
                Some("openai-completions" | "anthropic-messages")
            )
            && message["stopReason"] == "aborted"
            && message["errorMessage"] == "This operation was aborted"
        {
            if self.closing.load(Ordering::Acquire) {
                message["errorMessage"] = json!("Request aborted");
            } else if let Some(fields) = message.as_object_mut()
                && let Some(timestamp) = fields.shift_remove("timestamp")
                && let Some(index) = fields.keys().position(|key| key == "errorMessage")
            {
                fields.shift_insert(index + 1, "timestamp".into(), timestamp);
            }
        }
        if let E::MessageStart { message } | E::MessageEnd { message } = &mut event
            && message["api"] == "anthropic-messages"
            && let Some(fields) = message.as_object_mut()
            && let Some(level) = fields.shift_remove("providerThinkingLevel")
        {
            // Pi adds provider effort when it builds the message and session effort after streaming.
            let index = fields
                .keys()
                .position(|key| key == "timestamp")
                .map_or(fields.len(), |i| i + 1);
            fields.shift_insert(index, "providerThinkingLevel".into(), level);
            if let Some(level) = fields.shift_remove("thinkingLevel") {
                fields.insert("thinkingLevel".into(), level);
            }
        }
        if let E::MessageUpdate {
            message,
            assistant_message_event,
        } = event
        {
            self.runner
                .notify_lazy(|| {
                    (
                        h::MessageUpdate {
                            message: json!(&message),
                            assistant_message_event: (*assistant_message_event).clone(),
                        },
                        self.context(),
                    )
                })
                .await;
            self.emit_update(&message, &assistant_message_event, parent);
            return Ok(());
        }
        let tool = |id: &str, name: &str| h::ToolId {
            parent_tool_call_id: parent.map(str::to_owned),
            ..tool_id(id, name)
        };
        let ctx = self.context();
        match &mut event {
            E::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                args,
                partial_result,
            } => {
                let mut hook = h::ToolExecutionUpdate {
                    tool: tool(tool_call_id, tool_name),
                    args: std::mem::take(args),
                    partial_result: std::mem::take(partial_result),
                };
                self.runner.notify(&mut hook, &ctx).await;
                *args = hook.args;
                *partial_result = hook.partial_result;
            }
            E::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
                duration_ms,
            } => {
                let mut hook = h::ToolExecutionEnd {
                    tool: tool(tool_call_id, tool_name),
                    result: std::mem::take(result),
                    is_error: *is_error,
                    duration_ms: duration_ms.map(|n| n as f64),
                };
                self.runner.notify(&mut hook, &ctx).await;
                // Pi hands hooks the result by reference and the error flag by value.
                *result = hook.result;
            }
            _ => {}
        }
        if let E::MessageStart { message } = &mut event
            && message["role"] == "user"
        {
            self.overflow_recovery_attempted
                .store(false, Ordering::Release);
            let text = message["content"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    message["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|c| c["text"].as_str())
                        .collect()
                });
            let changed = {
                let mut p = self.pending.lock().unwrap();
                if let Some(n) = p.steering.iter().position(|v| *v == text) {
                    p.steering.remove(n);
                    true
                } else if let Some(n) = p.follow_up.iter().position(|v| *v == text) {
                    p.follow_up.remove(n);
                    true
                } else {
                    false
                }
            };
            if changed {
                self.queue_update();
            }
            if run::take_queued_image_flag(message) {
                let images = message["content"]
                    .as_array_mut()
                    .ok_or("Queued image message has no content")?;
                let blocks = images
                    .drain(1..)
                    .map(serde_json::from_value)
                    .collect::<std::result::Result<Vec<felan_models::ContentBlock>, _>>()
                    .map_err(|error| error.to_string())?;
                let (text, images) = self.normalize_images(text, Some(blocks)).await?;
                message["content"] = self.user_content(&text, images.as_deref());
                *self.delivered_image_content.lock().unwrap() = Some(message["content"].clone());
            }
        }
        if let E::MessageEnd { message } = &mut event
            && run::take_queued_image_flag(message)
        {
            message["content"] = self
                .delivered_image_content
                .lock()
                .unwrap()
                .take()
                .ok_or("Queued image message ended before delivery")?;
            // The agent loop holds its own copy until prepare_request reloads the transcript.
            self.replace_last_message(message);
        }
        let mut wire = json!(&event);
        if let Some(id) = parent {
            wire["parentToolCallId"] = id.into();
        }
        match event {
            E::AgentStart => {
                if self.aborted.load(Ordering::Acquire) {
                    self.agent.abort();
                }
                self.finalized.lock().unwrap().clear();
                self.turn.store(0, Ordering::Release);
                self.runner.notify(&mut h::AgentStart {}, &ctx).await;
                self.emit(wire);
                let reply = self.reply_barrier.lock().unwrap().take();
                if let Some(reply) = reply {
                    let _ = reply.started.send(());
                    let _ = reply.accepted.await;
                }
                return Ok(());
            }
            E::TurnStart => {
                self.runner
                    .notify(
                        &mut h::TurnStart {
                            turn_index: self.turn.load(Ordering::Acquire),
                            timestamp: self.clock.timestamp(),
                        },
                        &ctx,
                    )
                    .await
            }
            E::MessageStart { message } => {
                self.runner
                    .notify(&mut h::MessageStart { message }, &ctx)
                    .await;
            }
            E::MessageUpdate { .. } => unreachable!(),
            E::MessageEnd { mut message } => {
                if let Some(mut m) = self
                    .runner
                    .message_end(
                        h::MessageEnd {
                            message: message.clone(),
                        },
                        &ctx,
                    )
                    .await
                {
                    if m["content"].is_null() && m["role"] != "system" {
                        m["content"] = json!([]);
                    }
                    self.replace_last_message(&m);
                    wire["message"] = m.clone();
                    message = m;
                }
                self.emit(wire);
                if matches!(
                    message["role"].as_str(),
                    Some("system" | "user" | "assistant" | "toolResult" | "custom")
                ) {
                    let id = self.persist(&message)?;
                    self.finalized
                        .lock()
                        .unwrap()
                        .push((message.clone(), id.clone()));
                    if message["role"] == "assistant" {
                        if !matches!(message["stopReason"].as_str(), Some("error" | "length")) {
                            self.overflow_recovery_attempted
                                .store(false, Ordering::Release);
                        }
                        if message["stopReason"] != "error" {
                            self.end_retry(None);
                        }
                        *self.last_assistant.lock().unwrap() = Some((message, id));
                    }
                }
                return Ok(());
            }
            E::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } => {
                self.runner
                    .notify(
                        &mut h::ToolExecutionStart {
                            tool: tool(&tool_call_id, &tool_name),
                            args,
                        },
                        &ctx,
                    )
                    .await
            }
            E::ToolExecutionUpdate { .. } | E::ToolExecutionEnd { .. } => {}
            E::TurnEnd { tool_results, .. } => {
                if let Some((m, _, results, _)) = self.completed_turn(tool_results.len()) {
                    if let Some(dynamic) = &self.dynamic_thinking {
                        dynamic.observe(self, &m, &results);
                    }
                    wire["message"] = m;
                    wire["toolResults"] = json!(results);
                }
                self.turn.fetch_add(1, Ordering::AcqRel);
                self.emit(wire);
                self.flush_custom()?;
                return Ok(());
            }
            E::AgentEnd { .. } => {
                self.flush_bash()?;
                self.nested.clear();
                let messages: Vec<_> = self
                    .finalized
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(m, _)| m.clone())
                    .collect();
                wire["messages"] = json!(messages);
                self.runner
                    .notify(&mut h::AgentEnd { messages }, &ctx)
                    .await;
                wire["willRetry"] = json!(
                    wire["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .rev()
                        .find(|m| m["role"] == "assistant")
                        .is_some_and(|m| self.will_retry(m))
                );
            }
        }
        self.emit(wire);
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use felan_runtime::{HostAgentRuntime, HostAgentRuntimeOptions};

    #[tokio::test]
    async fn publishes_tool_output_after_mutating_hooks() {
        let fixture = tempfile::tempdir().unwrap();
        let cwd = fixture.path();
        let runtime = HostAgentRuntime::new(
            cwd,
            HostAgentRuntimeOptions::new(cwd.join("test-session"), cwd.join("test-agent")),
        )
        .unwrap();
        let mut opts = SessionOptions::new(
            Arc::new(runtime),
            Transcript::in_memory(cwd).unwrap(),
            Arc::new(felan_models::ModelRegistry::load(cwd.join("test-agent"))),
        );
        let group = opts.runner.add_group("test").unwrap();
        group
            .on::<h::ToolExecutionUpdate>(|event, _| {
                event.partial_result.get_mut("content").unwrap()[0]["text"] =
                    json!("Visible update");
                async { Ok(None) }.boxed()
            })
            .unwrap();
        group
            .on::<h::ToolExecutionEnd>(|event, _| {
                event.result.get_mut("content").unwrap()[0]["text"] = json!("Visible result");
                async { Ok(None) }.boxed()
            })
            .unwrap();
        let session = AgentSession::create(opts).await.unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let captured = events.clone();
        session.subscribe(Arc::new(move |event| {
            captured.lock().unwrap().push(event.clone())
        }));
        let result = || {
            [("content".into(), json!([{"type":"text","text":"raw"}]))]
                .into_iter()
                .collect()
        };
        session
            .event_from(
                E::ToolExecutionUpdate {
                    tool_call_id: "call".into(),
                    tool_name: "bash".into(),
                    args: json!({}),
                    partial_result: result(),
                },
                Some("parent"),
            )
            .await
            .unwrap();
        session
            .event_from(
                E::ToolExecutionEnd {
                    tool_call_id: "call".into(),
                    tool_name: "bash".into(),
                    result: result(),
                    is_error: false,
                    duration_ms: Some(5),
                },
                Some("parent"),
            )
            .await
            .unwrap();
        let events = events.lock().unwrap();
        assert_eq!(
            events[0]["partialResult"]["content"][0]["text"],
            "Visible update"
        );
        assert_eq!(events[1]["result"]["content"][0]["text"], "Visible result");
        assert_eq!(events[0]["parentToolCallId"], "parent");
        assert_eq!(events[1]["durationMs"], 5);
    }
}
