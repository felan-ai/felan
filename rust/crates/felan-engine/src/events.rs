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
    pub(crate) async fn event(&self, event: E) -> Result<()> {
        self.event_from(event, None).await
    }
    pub(crate) async fn event_from(&self, mut event: E, parent: Option<&str>) -> Result<()> {
        if let E::MessageStart { message } | E::MessageEnd { message } = &mut event
            && message["api"] == "openai-completions"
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
        let mut wire = json!(&event);
        if let Some(id) = parent {
            wire["parentToolCallId"] = id.into();
        }
        let tool = |id: &str, name: &str| h::ToolId {
            parent_tool_call_id: parent.map(str::to_owned),
            ..tool_id(id, name)
        };
        let ctx = self.context();
        match event {
            E::AgentStart => {
                if self.aborted.load(Ordering::Acquire) {
                    self.agent.abort();
                }
                self.finalized.lock().unwrap().clear();
                self.turn.store(0, Ordering::Release);
                self.runner.notify(&mut h::AgentStart {}, &ctx).await;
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
                if message["role"] == "user" {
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
                }
                self.runner
                    .notify(&mut h::MessageStart { message }, &ctx)
                    .await;
            }
            E::MessageUpdate {
                message,
                assistant_message_event,
            } => {
                self.runner
                    .notify(
                        &mut h::MessageUpdate {
                            message,
                            assistant_message_event: *assistant_message_event,
                        },
                        &ctx,
                    )
                    .await
            }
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
                    let mut history = self.agent.state().context.messages;
                    if let Some(last) = history.last_mut() {
                        *last = m.clone();
                    }
                    self.agent.set_messages(history);
                    self.edited.store(true, Ordering::Release);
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
            E::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                args,
                partial_result,
            } => {
                self.runner
                    .notify(
                        &mut h::ToolExecutionUpdate {
                            tool: tool(&tool_call_id, &tool_name),
                            args,
                            partial_result,
                        },
                        &ctx,
                    )
                    .await
            }
            E::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
                duration_ms,
            } => {
                self.runner
                    .notify(
                        &mut h::ToolExecutionEnd {
                            tool: tool(&tool_call_id, &tool_name),
                            result,
                            is_error,
                            duration_ms: duration_ms.map(|n| n as f64),
                        },
                        &ctx,
                    )
                    .await
            }
            E::TurnEnd { tool_results, .. } => {
                if let Some((m, _, results, _)) = self.completed_turn(tool_results.len()) {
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
