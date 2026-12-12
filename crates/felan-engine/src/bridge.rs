use crate::*;
use async_trait::async_trait;
use felan_agent::{
    AgentContext, AgentHooks, AgentToolResult, AgentTurnContext, BeforeToolCallResult,
    CancellationToken, RequestUpdate, ToolCallContext, TurnDecision, TurnUpdate,
};
use felan_models::{Message, StreamOptions};
use futures::FutureExt;
use std::borrow::Cow;

pub(crate) fn install_provider_hooks(o: &mut StreamOptions, h: &SessionHandle) {
    let handle = h.clone();
    o.on_payload = Some(Arc::new(move |payload, _| {
        let h = handle.clone();
        async move {
            let s = h.session()?;
            Ok(if s.runner.has_handlers::<h::BeforeProviderRequest>() {
                Some(
                    s.runner
                        .before_provider_request(payload, &s.context())
                        .await,
                )
            } else {
                None
            })
        }
        .boxed()
    }));
    let handle = h.clone();
    o.on_headers = Some(Arc::new(move |headers, _| {
        let h = handle.clone();
        async move {
            let s = h.session()?;
            let mut event = h::BeforeProviderHeaders { headers };
            s.runner.notify(&mut event, &s.context()).await;
            Ok(event.headers)
        }
        .boxed()
    }));
    let handle = h.clone();
    o.on_response = Some(Arc::new(move |status, headers, _| {
        let h = handle.clone();
        async move {
            let s = h.session()?;
            if s.runner.has_handlers::<h::AfterProviderResponse>() {
                s.runner
                    .notify(
                        &mut h::AfterProviderResponse { status, headers },
                        &s.context(),
                    )
                    .await;
            }
            Ok(())
        }
        .boxed()
    }));
    let handle = h.clone();
    o.on_provider_stream_event = Some(Arc::new(move |data, m| {
        let h = handle.clone();
        async move {
            let s = h.session()?;
            if s.runner.has_handlers::<h::ProviderStreamEvent>() {
                s.runner
                    .notify(
                        &mut h::ProviderStreamEvent {
                            data,
                            provider: m.provider,
                            api: m.api,
                            model: m.id,
                        },
                        &s.context(),
                    )
                    .await;
            }
            Ok(())
        }
        .boxed()
    }));
}
pub(crate) fn tool_id(id: &str, name: &str) -> h::ToolId {
    h::ToolId {
        tool_call_id: id.into(),
        tool_name: name.into(),
        parent_tool_call_id: None,
    }
}
#[async_trait]
impl AgentHooks for SessionHandle {
    fn wait_at_tool_step(
        &self,
        signal: CancellationToken,
    ) -> Option<futures::future::BoxFuture<'static, bool>> {
        let session = self.session().ok()?;
        if !session.step_hold.requested()
            || signal.is_cancelled()
            || !session.run_hold_refusals().is_empty()
        {
            return None;
        }
        Some(async move { session.step_hold.park(signal).await }.boxed())
    }
    fn annotate_tool_message(&self, message: &mut Value) {
        if let Ok(s) = self.session() {
            s.nested.annotate(message);
        }
    }
    async fn transform_context(
        &self,
        mut messages: Vec<Value>,
        _: &CancellationToken,
    ) -> Result<Vec<Value>> {
        let s = self.session()?;
        if let Some(project) = &s.project {
            let mut visible = messages.iter().filter(|m| m["role"] != "system");
            let is_project = |m: &Value| {
                m["role"] == "custom" && m["customType"] == prompt::PROJECT_INSTRUCTIONS
            };
            if !visible.next().is_some_and(is_project) || visible.any(is_project) {
                let head = prompt::current_system(&messages);
                messages.retain(|m| m["role"] != "system" && !is_project(m));
                messages.insert(0, project.clone());
                if let Some(head) = head {
                    messages.insert(0, head);
                }
            }
        }
        let mut messages = s.runner.context(messages, &s.context()).await;
        let opts = s.effective_prompt_options();
        if !opts.hidden_tools.is_empty() {
            for m in messages.iter_mut().filter(|m| m["role"] == "system") {
                for k in ["toolsAdded", "toolsRemoved"] {
                    if let Some(v) = m[k].as_array_mut() {
                        v.retain(|t| !opts.hidden_tools.iter().any(|name| t["name"] == *name));
                        if v.is_empty() {
                            m.as_object_mut().unwrap().shift_remove(k);
                        }
                    }
                }
            }
        }
        if let Some(forced) = opts.force_system_prompt {
            let current = prompt::current_system(&messages).unwrap_or_default();
            let mut head = json!({"role":"system","content":forced});
            if let Some(tools) = current.get("toolsAdded") {
                head["toolsAdded"] = tools.clone();
            }
            head["timestamp"] = current
                .get("timestamp")
                .cloned()
                .unwrap_or_else(|| json!(s.clock.timestamp()));
            messages.retain(|m| m["role"] != "system");
            messages.insert(0, head);
        }
        Ok(messages)
    }
    async fn convert_to_llm(&self, messages: Vec<Value>) -> Result<Vec<Message>> {
        prompt::convert(
            messages.into_iter().map(Cow::Owned),
            self.session()?.settings.lock().unwrap()["images"]["blockImages"] == true,
        )
    }
    async fn model_messages(
        &self,
        messages: &[Value],
        signal: &CancellationToken,
    ) -> Result<Vec<Message>> {
        let session = self.session()?;
        let options = session.effective_prompt_options();
        if !session.runner.has_context_handlers()
            && session.project.is_none()
            && options.hidden_tools.is_empty()
            && options.force_system_prompt.is_none()
        {
            let block_images = session.settings.lock().unwrap()["images"]["blockImages"] == true;
            return prompt::convert(messages.iter().map(Cow::Borrowed), block_images);
        }
        let messages = self.transform_context(messages.to_vec(), signal).await?;
        self.convert_to_llm(messages).await
    }
    async fn prepare_request(
        &self,
        ctx: &AgentContext,
        _: &Model,
        _: &str,
        _: &CancellationToken,
    ) -> Result<RequestUpdate> {
        let s = self.session()?;
        if s.edited.swap(false, Ordering::AcqRel) {
            Ok(RequestUpdate {
                context: Some(AgentContext {
                    messages: s.read_transcript(|t| t.build_session_context().messages),
                    tools: ctx.tools.clone(),
                }),
                ..Default::default()
            })
        } else {
            Ok(Default::default())
        }
    }
    async fn prepare_next_turn(
        &self,
        _: &AgentTurnContext<'_>,
        _: &CancellationToken,
    ) -> Result<TurnUpdate> {
        let s = self.session()?;
        let mut opts = s.effective_prompt_options();
        opts.selected_tools = s.active_tools();
        s.apply_tools(&opts.selected_tools);
        opts.hidden_tools = s.base.lock().unwrap().hidden_tools.clone();
        let (model, thinking_level, tools) = s.agent.request_config();
        opts.model = Some((&model).into());
        let messages = s.read_transcript(|t| t.build_session_context().messages);
        let patch = prompt::patch(&opts, &messages, s.clock.timestamp())?;
        *s.run_options.lock().unwrap() = Some(opts);
        Ok(TurnUpdate {
            request: RequestUpdate {
                context: Some(AgentContext { messages, tools }),
                model: Some(model),
                thinking_level: Some(thinking_level),
            },
            messages: patch.into_iter().collect(),
        })
    }
    async fn finish_turn(
        &self,
        turn: &AgentTurnContext<'_>,
        _: &CancellationToken,
    ) -> Result<TurnDecision> {
        let s = self.session()?;
        let outcome = match turn.message["stopReason"].as_str() {
            Some("aborted") => h::Outcome::Aborted,
            Some("error") => h::Outcome::Error,
            _ => h::Outcome::Completed,
        };
        *s.outcome.lock().unwrap() = outcome;
        if !s.runner.has_handlers::<h::TurnEnd>() {
            return Ok(TurnDecision::Normal);
        }
        let (message, id, results, result_ids) = s
            .completed_turn(turn.tool_results.len())
            .ok_or("turn_end could not resolve the persisted assistant entry ID")?;
        let mut event = h::TurnEnd {
            state: Default::default(),
            outcome,
            turn_index: s.turn.load(Ordering::Acquire),
            message_entry_id: id,
            tool_result_entry_ids: result_ids,
            message,
            tool_results: results,
        };
        Ok(if s.boundary(&mut event, true).await? {
            TurnDecision::Continue
        } else {
            TurnDecision::Normal
        })
    }
    async fn before_tool_call(
        &self,
        call: &ToolCallContext<'_>,
        signal: &CancellationToken,
    ) -> Result<BeforeToolCallResult> {
        let s = self.session()?;
        if let Some(approval) = &s.tool_approval
            && !approval.approve(call, signal, &s.registry).await?
        {
            return Err("Tool execution was not approved.".into());
        }
        if !s.runner.has_handlers::<h::ToolCall>() {
            return Ok(Default::default());
        }
        let mut event = h::ToolCall {
            tool: h::ToolId {
                parent_tool_call_id: call.parent_tool_call_id.map(str::to_owned),
                ..tool_id(&call.tool_call.id, &call.tool_call.name)
            },
            input: call.args.as_object().cloned().unwrap_or_default(),
        };
        let r = s
            .runner
            .tool_call(&mut event, &s.context())
            .await?
            .unwrap_or_default();
        Ok(BeforeToolCallResult {
            arguments: Some(Value::Object(event.input)),
            block: r.block.unwrap_or(false),
            reason: r.reason,
            terminate: r.terminate.unwrap_or(false),
        })
    }
    async fn after_tool_call(
        &self,
        call: &ToolCallContext<'_>,
        result: &AgentToolResult,
        is_error: bool,
        _: &CancellationToken,
    ) -> Result<Option<AgentToolResult>> {
        let s = self.session()?;
        if !s.runner.has_handlers::<h::ToolResult>() {
            return Ok(None);
        }
        let event = h::ToolResult {
            tool: h::ToolId {
                parent_tool_call_id: call.parent_tool_call_id.map(str::to_owned),
                ..tool_id(&call.tool_call.id, &call.tool_call.name)
            },
            input: call.args.as_object().cloned().unwrap_or_default(),
            content: serde_json::from_value(result.get("content").cloned().unwrap_or(json!([])))
                .map_err(err)?,
            details: result.get("details").cloned(),
            structured_content: result.get("structuredContent").cloned(),
            is_error,
            usage: result
                .get("usage")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(err)?,
        };
        Ok(s.runner
            .tool_result(event, &s.context())
            .await
            .and_then(|r| json!(r).as_object().cloned()))
    }
}
fn apply(t: &mut Transcript, entries: &[h::BoundaryDraft]) -> Result<Vec<Value>> {
    let mut out = vec![];
    for d in entries {
        let id = match d {
            h::BoundaryDraft::Custom { custom_type, data } => {
                t.append_custom_entry(custom_type, data.clone())
            }
            h::BoundaryDraft::CustomMessage { message: m } => t.append_custom_message_entry(
                &m.custom_type,
                json!(m.content),
                m.display,
                m.details.clone(),
            ),
            h::BoundaryDraft::ContextEdit {
                target_id,
                replacement,
            } => t.append_context_edit(target_id, replacement.clone()),
            h::BoundaryDraft::Compaction {
                summary,
                first_kept_entry_id,
                details,
                usage,
            } => {
                let tokens = felan_compaction::estimate_projected_context_tokens(
                    &t.build_session_projection(),
                    &t.get_branch(None),
                )
                .tokens;
                t.append_compaction(
                    summary,
                    first_kept_entry_id.as_deref(),
                    tokens,
                    felan_session::SummaryOptions {
                        details: details.clone(),
                        from_hook: Some(true),
                        usage: usage.as_ref().map(|u| json!(u)),
                    },
                )
            }
        }
        .map_err(err)?;
        if let Some(e) = t.entry(&id) {
            out.push(e.clone());
        }
    }
    Ok(out)
}
impl AgentSession {
    fn preview(&self, entries: &[h::BoundaryDraft], turn: bool) -> Result<h::BoundaryPreview> {
        let projection = {
            let t = self.transcript.lock().unwrap();
            if entries.is_empty() {
                t.build_session_projection()
            } else {
                let branch = t
                    .header()
                    .into_iter()
                    .chain(t.get_branch(None))
                    .cloned()
                    .collect();
                let mut preview = Transcript::in_memory_with(
                    t.cwd(),
                    Default::default(),
                    branch,
                    (self.preview_sources)(),
                )
                .map_err(err)?;
                apply(&mut preview, entries)?;
                preview.build_session_projection()
            }
        };
        let msgs = prompt::convert(projection.messages.iter().map(Cow::Borrowed), false)?;
        let mut pending = self.agent.peek_queued_messages();
        for message in &mut pending {
            run::take_queued_image_flag(message);
        }
        let custom = &self.pending.lock().unwrap().custom;
        pending.extend(custom.clone());
        let final_assistant = matches!(msgs.last(), Some(Message::Assistant(_)));
        let can_continue = msgs.iter().any(|m| !matches!(m, Message::System(_)))
            && !final_assistant
            || !custom.is_empty()
            || (turn || final_assistant) && self.agent.has_queued_messages();
        Ok(h::BoundaryPreview {
            context_entries: projection.entries,
            context_messages: projection.messages,
            llm_messages: msgs,
            pending_messages: pending,
            can_continue,
        })
    }
    async fn boundary<E: h::Boundary<Ctx = ExtensionContext>>(
        &self,
        event: &mut E,
        turn: bool,
    ) -> Result<bool> {
        let result = self
            .runner
            .boundary(event, &self.context(), |draft| {
                futures::future::ready(self.preview(draft, turn)).boxed()
            })
            .await?;
        let appended = apply(&mut self.transcript.lock().unwrap(), &result.state.entries)?;
        let messages = if result.valid && result.state.entries.is_empty() {
            result.state.context.context_messages
        } else {
            self.read_transcript(|t| t.build_session_context().messages)
        };
        self.agent.set_messages(messages);
        for entry in appended {
            self.emit(json!({"type":"entry_appended","entry":entry}));
        }
        if !turn {
            self.flush_custom()?;
        }
        Ok(
            (result.state.should_continue || !turn && self.agent.has_queued_messages())
                && self.preview(&[], turn)?.can_continue,
        )
    }
    pub(crate) async fn before_settle(&self) -> Result<bool> {
        if !self.runner.has_handlers::<h::AgentBeforeSettle>() {
            return Ok(false);
        }
        let outcome = *self.outcome.lock().unwrap();
        self.boundary(
            &mut h::AgentBeforeSettle {
                outcome,
                state: Default::default(),
            },
            false,
        )
        .await
    }
}
