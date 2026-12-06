use crate::{
    EventSink, FileLists, SummaryModel, add_focus,
    conversation::{FileOps, serialize_conversation},
    estimate_tokens,
    prompts::*,
    summary_text, text,
};
use felan_models::{StopReason, Usage};
use felan_session::{SessionEntry, SummaryOptions, Transcript, project_context_entry};
use serde::Serialize;
use serde_json::{Value, json};
use std::{borrow::Cow, collections::HashMap, io};

pub struct BranchPath<'a> {
    pub entries: Vec<&'a SessionEntry>,
    pub common_ancestor_id: Option<&'a str>,
}

pub fn collect_branch_entries<'a, 'leaf>(
    session: &'a Transcript,
    old_leaf_id: Option<&str>,
    new_leaf_id: impl Into<Option<&'leaf str>>,
) -> BranchPath<'a> {
    let Some(old) = old_leaf_id.filter(|s| !s.is_empty()) else {
        return BranchPath {
            entries: vec![],
            common_ancestor_id: None,
        };
    };
    let old = session.get_branch(Some(old));
    let shared = new_leaf_id.into().map_or(0, |leaf| {
        old.iter()
            .zip(session.get_branch(Some(leaf)))
            .take_while(|(a, b)| a["id"] == b["id"])
            .count()
    });
    BranchPath {
        common_ancestor_id: shared.checked_sub(1).map(|i| text(old[i], "id")),
        entries: old.into_iter().skip(shared).collect(),
    }
}

pub struct PreparedBranch<'a> {
    pub messages: Vec<Cow<'a, Value>>,
    pub files: FileLists,
    pub total_tokens: u64,
}

pub fn prepare_branch_entries<'a>(entries: &[&'a SessionEntry], budget: f64) -> PreparedBranch<'a> {
    let mut files = FileOps::default();
    let mut edits = HashMap::new();
    for &e in entries {
        match text(e, "type") {
            "branch_summary" => files.inherit(e),
            "context_edit" => {
                edits.insert(text(e, "targetId"), e);
            }
            _ => {}
        }
    }
    let mut messages = Vec::new();
    let mut total = 0;
    let mut over_budget = None;
    for &e in entries.iter().rev() {
        let kind = text(e, "type");
        let edit = edits.get(text(e, "id")).copied();
        let message = match kind {
            "message" if e["message"]["role"] == "toolResult" => continue,
            "message" if edit.is_none() => Cow::Borrowed(&e["message"]),
            "custom_message" | "message" => {
                let Some(m) = project_context_entry(e, edit).into_iter().next() else {
                    continue;
                };
                Cow::Owned(m)
            }
            "compaction" | "branch_summary" => {
                let m = project_context_entry(e, None).pop().unwrap_or_else(
                    || json!({"role":"branchSummary","summary":"","fromId":e["fromId"]}),
                );
                Cow::Owned(m)
            }
            _ => continue,
        };
        let tokens = estimate_tokens(&message);
        if budget > 0. && (total + tokens) as f64 > budget {
            if matches!(kind, "branch_summary" | "compaction") && (total as f64) < budget * 0.9 {
                total += tokens;
                messages.push(message);
            } else {
                over_budget = Some(message);
            }
            break;
        }
        total += tokens;
        messages.push(message);
    }
    for m in messages.iter().chain(over_budget.iter()) {
        files.record(m);
    }
    let files = files.lists();
    messages.reverse();
    PreparedBranch {
        messages,
        files,
        total_tokens: total,
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchSummary {
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(flatten)]
    pub files: Option<FileLists>,
}

impl BranchSummary {
    pub fn append_to(
        &self,
        transcript: &mut Transcript,
        new_leaf_id: Option<&str>,
    ) -> io::Result<String> {
        let options = SummaryOptions {
            details: Some(json!(self.files.as_ref().unwrap_or(&FileLists::default()))),
            from_hook: Some(false),
            usage: self.usage.as_ref().map(|u| json!(u)),
        };
        transcript.branch_with_summary(new_leaf_id, &self.summary, options)
    }
}

/// Returns `Ok(None)` when Pi reports an aborted branch summary.
pub async fn generate_branch_summary(
    entries: &[&SessionEntry],
    model: &SummaryModel<'_>,
    reserve_tokens: u64,
    custom: Option<&str>,
    replace: bool,
    emit: &mut EventSink<'_>,
) -> Result<Option<BranchSummary>, String> {
    let window = if model.model.context_window == 0. {
        128000.
    } else {
        model.model.context_window
    };
    let prepared = prepare_branch_entries(entries, window - reserve_tokens as f64);
    if prepared.messages.is_empty() {
        return Ok(Some(BranchSummary {
            summary: "No content to summarize".into(),
            usage: None,
            files: None,
        }));
    }
    let mut prompt = format!(
        "<conversation>\n{}\n</conversation>\n\n",
        serialize_conversation(prepared.messages.iter().map(|m| m.as_ref()))
    );
    if let Some(instructions) = custom.filter(|s| replace && !s.is_empty()) {
        prompt.push_str(instructions);
    } else {
        prompt.push_str(BRANCH_SUMMARY_PROMPT);
        add_focus(&mut prompt, custom);
    }
    let response = model.request(prompt, None, emit).await?;
    if response.stop_reason == StopReason::Aborted {
        return Ok(None);
    }
    let mut summary = String::from(BRANCH_SUMMARY_PREAMBLE);
    summary.push_str(&summary_text(&response, "Branch summarization")?);
    prepared.files.append_to(&mut summary);
    Ok(Some(BranchSummary {
        summary,
        usage: Some(response.usage),
        files: Some(prepared.files),
    }))
}

pub fn resolve_branch_target(target: &SessionEntry) -> (Option<&str>, Option<&Value>) {
    if target["type"] == "message" && target["message"]["role"] == "user" {
        (
            target["parentId"].as_str(),
            Some(&target["message"]["content"]),
        )
    } else if target["type"] == "custom_message" {
        (target["parentId"].as_str(), Some(&target["content"]))
    } else {
        (target["id"].as_str(), None)
    }
}

/// Installs the selected leaf. Dispatch the returned session_tree hook after refreshing the agent.
pub fn finish_branch_navigation(
    session: &mut Transcript,
    target_id: &str,
    summary: Option<&BranchSummary>,
    label: Option<&str>,
) -> io::Result<(Value, Value)> {
    let old = session.leaf_id().map(str::to_owned);
    let target = session
        .entry(target_id)
        .ok_or_else(|| io::Error::other(format!("Entry {target_id} not found")))?;
    let (new_leaf, editor) = resolve_branch_target(target);
    let new_leaf = new_leaf.map(str::to_owned);
    let mut result = json!({});
    if let Some(c) = editor {
        result["editorText"] = json!(crate::conversation::content_text(c, ""));
    }
    result["cancelled"] = json!(false);
    let summary_id = if let Some(summary) = summary {
        Some(summary.append_to(session, new_leaf.as_deref())?)
    } else {
        if let Some(id) = &new_leaf {
            session.branch(id)?;
        } else {
            session.reset_leaf();
        }
        None
    };
    if let Some(label) = label.filter(|s| !s.is_empty()) {
        session.append_label_change(summary_id.as_deref().unwrap_or(target_id), Some(label))?;
    }
    let mut event = json!({"type":"session_tree","newLeafId":session.leaf_id(),"oldLeafId":old});
    if let Some(saved) = summary_id.as_deref().and_then(|id| session.entry(id)) {
        result["summaryEntry"] = saved.clone();
        event["summaryEntry"] = saved.clone();
        event["fromExtension"] = json!(false);
    }
    Ok((result, event))
}
