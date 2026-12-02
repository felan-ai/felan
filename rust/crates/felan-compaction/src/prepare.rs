use crate::{
    CompactionSettings, FileLists, conversation::FileOps, estimate_projected_context_tokens,
    estimate_tokens, text,
};
use felan_session::{
    ProjectedSessionEntry, SessionEntry, SessionProjection, session_entry_to_context_messages,
};
use serde_json::Value;
use std::{borrow::Cow, collections::HashSet};

#[derive(Debug, PartialEq, Eq)]
pub struct CutPoint {
    pub first_kept_entry_index: usize,
    pub turn_start_index: Option<usize>,
}

trait CutEntry {
    fn source(&self) -> &SessionEntry;
    fn messages(&self) -> Cow<'_, [Value]>;
}
impl CutEntry for ProjectedSessionEntry {
    fn source(&self) -> &SessionEntry {
        &self.source_entry
    }
    fn messages(&self) -> Cow<'_, [Value]> {
        Cow::Borrowed(&self.messages)
    }
}
impl CutEntry for SessionEntry {
    fn source(&self) -> &SessionEntry {
        self
    }
    fn messages(&self) -> Cow<'_, [Value]> {
        if self["type"] == "message" {
            Cow::Borrowed(std::slice::from_ref(&self["message"]))
        } else {
            Cow::Owned(session_entry_to_context_messages(self))
        }
    }
}

fn turn_start(e: &impl CutEntry) -> bool {
    e.source()["type"] != "compaction"
        && e.messages().iter().any(|m| {
            matches!(
                text(m, "role"),
                "user" | "bashExecution" | "custom" | "branchSummary" | "compactionSummary"
            )
        })
}
fn can_cut(e: &impl CutEntry) -> bool {
    e.source()["type"] != "compaction"
        && (turn_start(e) || e.messages().iter().any(|m| m["role"] == "assistant"))
}
fn omitted(e: &impl CutEntry) -> bool {
    e.messages().is_empty()
        && match text(e.source(), "type") {
            "message" | "compaction" | "custom_message" => true,
            "branch_summary" => !text(e.source(), "summary").is_empty(),
            _ => false,
        }
}
fn recovery_suffix(suffix: &[impl CutEntry]) -> bool {
    if !suffix
        .iter()
        .any(|e| omitted(e) && e.source()["message"]["role"] == "assistant")
    {
        return false;
    }
    let omitted_ids: HashSet<_> = suffix
        .iter()
        .filter(|e| omitted(*e))
        .map(|e| text(e.source(), "id"))
        .collect();
    suffix.iter().all(|e| {
        let s = e.source();
        s["type"] != "compaction"
            && e.messages().is_empty()
            && !(s["type"] == "context_edit"
                && !s["replacement"].is_null()
                && !omitted_ids.contains(text(s, "targetId")))
    })
}
fn cut(entries: &[impl CutEntry], keep: u64, recovery: bool) -> CutPoint {
    let mut index;
    if let Some(first) = entries.iter().position(can_cut) {
        index = first;
        let mut next = None;
        let mut tokens = 0;
        for (i, e) in entries.iter().enumerate().rev() {
            if can_cut(e) {
                next = Some(i);
            }
            let n = e.messages().iter().map(estimate_tokens).sum::<u64>();
            if n == 0 {
                continue;
            }
            tokens += n;
            if tokens >= keep {
                index = next.unwrap_or_else(|| entries.iter().rposition(can_cut).unwrap_or(first));
                if recovery && recovery_suffix(&entries[index + 1..]) {
                    index += 1;
                }
                break;
            }
        }
        while index > 0
            && entries[index - 1].source()["type"] != "compaction"
            && entries[index - 1].messages().is_empty()
        {
            index -= 1;
        }
    } else {
        return CutPoint {
            first_kept_entry_index: 0,
            turn_start_index: None,
        };
    }
    let start = (!turn_start(&entries[index]))
        .then(|| entries[..=index].iter().rposition(turn_start))
        .flatten();
    CutPoint {
        first_kept_entry_index: index,
        turn_start_index: start,
    }
}

/// The index is relative to the supplied slice, before context edits and compaction projection.
pub fn find_cut_point(entries: &[SessionEntry], keep_recent_tokens: u64) -> CutPoint {
    cut(entries, keep_recent_tokens, false)
}

#[derive(Debug)]
pub struct Preparation<'a> {
    pub first_kept_entry_id: &'a str,
    pub messages_to_summarize: Vec<&'a Value>,
    pub turn_prefix_messages: Vec<&'a Value>,
    pub is_split_turn: bool,
    pub tokens_before: u64,
    pub previous_summary: Option<&'a str>,
    pub files: FileLists,
}

pub fn prepare_compaction<'a>(
    branch: &[&SessionEntry],
    projection: &'a SessionProjection,
    settings: &CompactionSettings,
) -> Option<Preparation<'a>> {
    if branch.last().is_some_and(|e| e["type"] == "compaction") {
        return None;
    }
    let previous = projection
        .entries
        .iter()
        .position(|e| e.source_entry["type"] == "compaction" && !e.messages.is_empty());
    let entries = &projection.entries[previous.map_or(0, |i| i + 1)..];
    let cut = cut(entries, settings.keep_recent_tokens, true);
    let id = entries.get(cut.first_kept_entry_index)?.source_entry["id"]
        .as_str()
        .filter(|s| !s.is_empty())?;
    let history_end = cut.turn_start_index.unwrap_or(cut.first_kept_entry_index);
    let visible = |range: std::ops::Range<usize>| {
        entries[range]
            .iter()
            .filter(|e| e.source_entry["type"] != "compaction")
            .flat_map(|e| e.messages.iter())
            .filter(|m| m["role"] != "system")
            .collect::<Vec<_>>()
    };
    let history = visible(0..history_end);
    let prefix = visible(history_end..cut.first_kept_entry_index);
    if history.is_empty() && prefix.is_empty() {
        return None;
    }
    let mut files = FileOps::default();
    let previous_summary = previous.and_then(|i| {
        let e = &projection.entries[i].source_entry;
        files.inherit(e);
        e["summary"].as_str()
    });
    for &m in history.iter().chain(&prefix) {
        files.record(m);
    }
    Some(Preparation {
        first_kept_entry_id: id,
        messages_to_summarize: history,
        turn_prefix_messages: prefix,
        is_split_turn: cut.turn_start_index.is_some(),
        tokens_before: estimate_projected_context_tokens(projection, branch).tokens,
        previous_summary,
        files: files.lists(),
    })
}

pub fn begin_compaction<'a>(
    branch: &[&SessionEntry],
    projection: &'a SessionProjection,
    settings: &CompactionSettings,
    reason: crate::Reason,
    emit: &mut crate::EventSink<'_>,
) -> Result<Option<Preparation<'a>>, &'static str> {
    if reason == crate::Reason::Manual {
        emit(reason.start_event());
    }
    let p = prepare_compaction(branch, projection, settings);
    if reason == crate::Reason::Manual && p.is_none() {
        return Err(
            if branch.last().is_some_and(|e| e["type"] == "compaction") {
                "Already compacted"
            } else {
                "Nothing to compact (session too small)"
            },
        );
    }
    if reason != crate::Reason::Manual && p.is_some() {
        emit(reason.start_event());
    }
    Ok(p)
}
