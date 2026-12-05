use crate::*;
use felan_compaction::{
    AutoCheck, AutoDecision, CompactionSettings, Reason, SummaryModel, begin_compaction,
    check_auto_compaction, estimate_tokens,
};
use felan_models::{CancellationToken, ModelReference, StreamOptions};
use felan_session::SummaryOptions;

pub(crate) struct SummaryGuard<'a> {
    session: &'a AgentSession,
    pub(crate) signal: CancellationToken,
    active: bool,
    _activity: run::Activity<'a>,
}
impl SummaryGuard<'_> {
    fn clear(&mut self) {
        if self.active {
            *self.session.summary.lock().unwrap() = None;
            self.active = false;
        }
    }
}
impl Drop for SummaryGuard<'_> {
    fn drop(&mut self) {
        self.clear();
    }
}

fn hook_reason(reason: Reason) -> h::CompactReason {
    match reason {
        Reason::Manual => h::CompactReason::Manual,
        Reason::Threshold => h::CompactReason::Threshold,
        Reason::Overflow => h::CompactReason::Overflow,
    }
}

impl AgentSession {
    pub(crate) fn start_summary(&self) -> Result<SummaryGuard<'_>> {
        let mut summary = self.summary.lock().unwrap();
        if summary.is_some() {
            return Err("Wait for the current compaction or tree navigation to finish.".into());
        }
        let signal = CancellationToken::new();
        let activity = run::Activity::new(&self.activities);
        *summary = Some(signal.clone());
        Ok(SummaryGuard {
            session: self,
            signal,
            active: true,
            _activity: activity,
        })
    }

    fn compaction_settings(&self, model: &Model) -> Result<CompactionSettings> {
        let reference = ModelReference {
            provider: model.provider.clone(),
            id: model.id.clone(),
        };
        CompactionSettings::resolve(
            &self.settings.lock().unwrap()["compaction"],
            Some(&reference),
        )
    }

    pub fn compaction_unavailable(&self) -> Result<Option<String>> {
        let (model, _) = self.agent.selection();
        let settings = self.compaction_settings(&model)?;
        Ok(self.read_transcript(|t| {
            let branch = t.get_branch(None);
            if branch.last().is_some_and(|e| e["type"] == "compaction") {
                return Some("Already compacted. Send another message before compacting again.".into());
            }
            let projection = t.build_session_projection();
            let since = &projection.entries[projection.entries.iter().position(|e| e.source_entry["type"] == "compaction" && !e.messages.is_empty()).map_or(0, |i| i + 1)..];
            let cut = |e: &felan_session::ProjectedSessionEntry| {
                e.source_entry["type"] != "compaction" && e.messages.iter().any(|m| matches!(m["role"].as_str(), Some("user" | "assistant" | "bashExecution" | "custom" | "branchSummary" | "compactionSummary")))
            };
            if let Some(first) = since.iter().position(cut) {
                let later = &since[first + 1..];
                if since[..first].iter().any(|e| e.messages.iter().any(|m| m["role"] != "system"))
                    || since.iter().any(|e| e.source_entry["type"] == "message" && e.source_entry["message"]["role"] == "assistant" && e.messages.is_empty())
                    || (later.iter().any(cut) && later.iter().flat_map(|e| &e.messages).map(estimate_tokens).sum::<u64>() >= settings.keep_recent_tokens)
                {
                    return None;
                }
            }
            let digits = settings.keep_recent_tokens.to_string();
            let tokens = digits.as_bytes().rchunks(3).rev().map(|s| std::str::from_utf8(s).unwrap()).collect::<Vec<_>>().join(",");
            Some(format!("Nothing to compact yet. Compaction keeps the most recent {tokens} tokens of context, and this session has no older messages to summarize."))
        }))
    }

    pub async fn compact(&self, instructions: Option<&str>) -> Result<h::Compaction> {
        self.abort().await;
        self.run_compaction(Reason::Manual, false, instructions)
            .await?
            .ok_or_else(|| "Nothing to compact (session too small)".into())
    }

    pub(crate) async fn summary_model<'a>(
        &'a self,
        model: &'a Model,
        signal: CancellationToken,
    ) -> SummaryModel<'a> {
        let mut options = StreamOptions {
            signal,
            reasoning: Some(self.agent.selection().1),
            ..Default::default()
        };
        if self.summary_stream_needs_auth
            && let Ok(auth) = self.models.get_api_key_and_headers(model, &options).await
        {
            options.api_key = auth.api_key;
            options.headers = auth
                .headers
                .into_iter()
                .map(|(key, value)| (key, Some(value)))
                .collect();
            options.env = auth.env;
        }
        let settings = self.settings.lock().unwrap();
        SummaryModel {
            model,
            stream: &*self.stream,
            options,
            retry: Some(serde_json::from_value(settings["retry"].clone()).unwrap_or_default()),
        }
    }

    async fn run_compaction(
        &self,
        reason: Reason,
        will_retry: bool,
        instructions: Option<&str>,
    ) -> Result<Option<h::Compaction>> {
        let mut guard = self.start_summary()?;
        let signal = guard.signal.clone();
        let manual = reason == Reason::Manual;
        let (model, _) = self.agent.selection();
        let mut from_extension = false;
        let mut cancelled_by_extension = false;
        let mut started = false;
        let result: Result<Option<h::Compaction>> = async {
            if manual {
                started = true;
                self.emit(reason.start_event());
            }
            if !self.selected.load(Ordering::Acquire) {
                return Err("No model selected.".into());
            }
            let settings = self.compaction_settings(&model)?;
            let projection = self.read_transcript(Transcript::build_session_projection);
            let has_hook = self.runner.has_handlers::<h::SessionBeforeCompact>();
            let (prepared, entries) = self.read_transcript(|t| {
                let branch = t.get_branch(None);
                let preparation = begin_compaction(&branch, &projection, &settings, reason, &mut |_| {});
                let entries = if has_hook { branch.into_iter().cloned().collect() } else { Vec::new() };
                (preparation, entries)
            });
            let Some(preparation) = prepared? else {
                return Ok(None);
            };
            if !manual {
                started = true;
                self.emit(reason.start_event());
            }
            let replacement = if has_hook {
                let mut event = h::SessionBeforeCompact {
                    branch_entries: entries,
                    custom_instructions: instructions.map(str::to_owned),
                    reason: hook_reason(reason),
                    will_retry,
                    signal: signal.clone(),
                    preparation: h::CompactionPreparation {
                        first_kept_entry_id: preparation.first_kept_entry_id.into(),
                        messages_to_summarize: preparation.messages_to_summarize.iter().map(|m| (*m).clone()).collect(),
                        turn_prefix_messages: preparation.turn_prefix_messages.iter().map(|m| (*m).clone()).collect(),
                        is_split_turn: preparation.is_split_turn,
                        tokens_before: preparation.tokens_before as f64,
                        previous_summary: preparation.previous_summary.map(str::to_owned),
                        file_ops: h::FileOperations {
                            read: preparation.files.read_files.iter().cloned().collect(),
                            written: preparation.files.modified_files.iter().cloned().collect(),
                            ..Default::default()
                        },
                        settings: h::CompactionSettings {
                            enabled: settings.enabled,
                            reserve_tokens: settings.reserve_tokens as f64,
                            keep_recent_tokens: settings.keep_recent_tokens as f64,
                        },
                    },
                };
                let reply = self.runner.session_before(&mut event, &self.context()).await.unwrap_or_default();
                if reply.cancel == Some(true) {
                    cancelled_by_extension = true;
                    return Err("Compaction cancelled".into());
                }
                reply.compaction
            } else {
                None
            };
            if signal.is_cancelled() {
                return Err("Compaction cancelled".into());
            }
            let mut compaction = if let Some(replacement) = replacement {
                from_extension = true;
                replacement
            } else {
                let summary_model = self.summary_model(&model, signal.clone()).await;
                let result = felan_compaction::compact(preparation, &summary_model, instructions, reason, &mut |e| self.emit(e)).await?;
                h::Compaction {
                    summary: result.summary,
                    first_kept_entry_id: result.first_kept_entry_id,
                    tokens_before: result.tokens_before as f64,
                    estimated_tokens_after: None,
                    details: Some(json!(result.details)),
                    usage: Some(result.usage),
                }
            };
            if signal.is_cancelled() {
                return Err("Compaction cancelled".into());
            }
            let (saved, after) = {
                let mut t = self.transcript.lock().unwrap();
                t.append_compaction(
                    &compaction.summary,
                    Some(&compaction.first_kept_entry_id),
                    compaction.tokens_before as u64,
                    SummaryOptions {
                        details: compaction.details.clone(),
                        usage: compaction.usage.as_ref().map(|u| json!(u)),
                        from_hook: Some(from_extension),
                    },
                ).map_err(err)?;
                let saved = self.runner.has_handlers::<h::SessionCompact>().then(|| {
                    t.entries().find(|e| e["type"] == "compaction" && e["summary"] == compaction.summary).cloned()
                }).flatten();
                let after = t.build_session_projection().messages;
                (saved, after)
            };
            compaction.estimated_tokens_after = Some(after.iter().map(estimate_tokens).sum::<u64>() as f64);
            self.agent.set_messages(after);
            if let Some(compaction_entry) = saved {
                self.runner.notify(&mut h::SessionCompact { compaction_entry, from_extension, reason: hook_reason(reason), will_retry }, &self.context()).await;
            }
            let mut result = json!({"summary":compaction.summary,"firstKeptEntryId":compaction.first_kept_entry_id,"tokensBefore":compaction.tokens_before,"estimatedTokensAfter":compaction.estimated_tokens_after});
            if let Some(usage) = &compaction.usage {
                result["usage"] = json!(usage);
            }
            if let Some(details) = &compaction.details {
                result["details"] = details.clone();
            }
            if manual {
                guard.clear();
            }
            self.emit(json!({"type":"compaction_end","reason":reason,"result":result,"aborted":false,"willRetry":will_retry}));
            Ok(Some(compaction))
        }.await;
        if let Err(message) = &result
            && started
        {
            let aborted = signal.is_cancelled() || cancelled_by_extension;
            let [event, _] = reason.failure_events(message, aborted, from_extension);
            if manual {
                guard.clear();
            }
            self.compaction_failed(event, reason, aborted, from_extension)
                .await;
        }
        result
    }

    async fn compaction_failed(
        &self,
        event: Value,
        reason: Reason,
        aborted: bool,
        from_extension: bool,
    ) {
        let error_message = event["errorMessage"].as_str().map(str::to_owned);
        self.emit(event);
        self.runner
            .notify(
                &mut h::SessionCompactFailed {
                    reason: hook_reason(reason),
                    error_message,
                    aborted,
                    will_retry: false,
                    from_extension,
                },
                &self.context(),
            )
            .await;
    }

    pub(crate) async fn check_compaction(
        &self,
        message: &Value,
        id: &str,
        skip_aborted: bool,
    ) -> Result<bool> {
        let (model, _) = self.agent.selection();
        let settings = self.compaction_settings(&model)?;
        if !settings.enabled || self.aborted.load(Ordering::Acquire) && skip_aborted {
            return Ok(false);
        }
        let assistant: felan_models::AssistantMessage =
            serde_json::from_value(message.clone()).map_err(err)?;
        let same = model.provider == assistant.provider && model.id == assistant.model;
        let messages = self.state().context.messages;
        let decision = self.read_transcript(|t| {
            check_auto_compaction(
                &AutoCheck {
                    assistant: &assistant,
                    entry_id: Some(id),
                    message_max_tokens: same.then_some(model.max_tokens),
                    context_window: model.context_window,
                    skip_aborted,
                    recovery_attempted: self.overflow_recovery_attempted.load(Ordering::Acquire),
                    agent_messages: &messages,
                },
                &settings,
                &t.get_branch(None),
                &t.build_session_projection(),
            )
        });
        match decision {
            AutoDecision::Compact { reason, will_retry } => {
                if will_retry {
                    self.overflow_recovery_attempted
                        .store(true, Ordering::Release);
                    self.omit_attempt(message, id)?;
                }
                Ok(self
                    .run_compaction(reason, will_retry, None)
                    .await
                    .is_ok_and(|r| r.is_some())
                    && will_retry)
            }
            AutoDecision::RecoveryFailed { event } => {
                self.compaction_failed(event, Reason::Overflow, false, false)
                    .await;
                Ok(false)
            }
            AutoDecision::None => Ok(false),
        }
    }
}
