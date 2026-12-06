use super::*;
use felan_compaction::{collect_branch_entries, generate_branch_summary, resolve_branch_target};

impl AgentSession {
    pub async fn navigate_tree(&self, target: &str, summarize: bool) -> Result<bool> {
        if *self.busy.borrow() {
            return Err(
                "Wait for the current response to finish before navigating the session tree."
                    .into(),
            );
        }
        let guard = self.start_summary().map_err(|_| "Wait for the current compaction or tree navigation to finish before navigating the session tree.")?;
        let prepared = self.read_transcript(|t| {
            let target_entry = t
                .entry(target)
                .ok_or_else(|| format!("Entry {target} not found"))?;
            let old = t.leaf_id();
            let (leaf, _) = resolve_branch_target(target_entry);
            if old == Some(target) && leaf == Some(target) {
                return Ok(None);
            }
            if summarize && !self.selected.load(Ordering::Acquire) {
                return Err("No model available for summarization".into());
            }
            let path = collect_branch_entries(t, old, leaf);
            Ok::<_, String>(Some((
                leaf.map(str::to_owned),
                h::TreePreparation {
                    target_id: target.into(),
                    old_leaf_id: old.map(str::to_owned),
                    common_ancestor_id: path.common_ancestor_id.map(str::to_owned),
                    entries_to_summarize: path.entries.into_iter().cloned().collect(),
                    user_wants_summary: summarize,
                    custom_instructions: None,
                    replace_instructions: None,
                    label: None,
                },
            )))
        })?;
        let Some((leaf, prep)) = prepared else {
            return Ok(true);
        };
        let old = prep.old_leaf_id.clone();
        let signal = guard.signal.clone();
        let mut event = h::SessionBeforeTree {
            preparation: prep,
            signal: signal.clone(),
        };
        let reply = self
            .runner
            .session_before(&mut event, &self.context())
            .await
            .unwrap_or_default();
        if reply.cancel == Some(true) || signal.is_cancelled() {
            return Ok(false);
        }
        let mut summary = None;
        if summarize {
            if let Some(ext) = reply.summary {
                summary = Some((
                    ext.summary,
                    felan_session::SummaryOptions {
                        details: ext.details,
                        usage: ext.usage.map(|u| json!(u)),
                        from_hook: Some(true),
                    },
                ));
            } else if !event.preparation.entries_to_summarize.is_empty() {
                let m = self
                    .context()
                    .model
                    .ok_or("No model available for summarization")?;
                let settings = self.settings();
                let sm = self.summary_model(&m, signal.clone()).await;
                let entries = event
                    .preparation
                    .entries_to_summarize
                    .iter()
                    .collect::<Vec<_>>();
                let Some(result) = generate_branch_summary(
                    &entries,
                    &sm,
                    settings["branchSummary"]["reserveTokens"]
                        .as_u64()
                        .unwrap_or(16384),
                    reply.custom_instructions.as_deref(),
                    reply.replace_instructions == Some(true),
                    &mut |e| self.emit(e),
                )
                .await?
                else {
                    return Ok(false);
                };
                summary = Some((
                    result.summary,
                    felan_session::SummaryOptions {
                        details: Some(json!(result.files.unwrap_or_default())),
                        from_hook: Some(false),
                        usage: result.usage.map(|u| json!(u)),
                    },
                ));
            }
        }
        if signal.is_cancelled() {
            return Ok(false);
        }
        let (mut event, messages, tools) = {
            let mut t = self.transcript.lock().unwrap();
            let mut item = None;
            let mut from_extension = None;
            if let Some((s, o)) = summary.filter(|(s, _)| !s.is_empty()) {
                from_extension = o.from_hook;
                let id = t.branch_with_summary(leaf.as_deref(), &s, o).map_err(err)?;
                item = t.entry(&id).cloned();
            } else if let Some(id) = &leaf {
                t.branch(id).map_err(err)?;
            } else {
                t.reset_leaf();
            }
            if let Some(label) = reply.label.as_deref().filter(|s| !s.is_empty()) {
                let id = item
                    .as_ref()
                    .and_then(|e| e["id"].as_str())
                    .unwrap_or(target);
                t.append_label_change(id, Some(label)).map_err(err)?;
            }
            let tools = transcript_tools(&t, || defaults(&self.registry.lock().unwrap()));
            (
                h::SessionTree {
                    new_leaf_id: t.leaf_id().map(String::from),
                    old_leaf_id: old,
                    summary_entry: item,
                    from_extension,
                },
                t.build_session_context().messages,
                tools,
            )
        };
        self.agent.set_messages(messages);
        if let Some(tools) = tools {
            self.apply_tools(&tools);
        }
        self.runner.notify(&mut event, &self.context()).await;
        Ok(true)
    }
}
