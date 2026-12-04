use crate::{PROMPTS, Phase, State, prompt};
use felan_extension::hooks::{ContextMessage, ContextMessages};
use serde_json::{Value, json};
use std::collections::HashSet;

pub(crate) struct Anchor {
    phase: Phase,
    key: Option<Value>,
    index: usize,
    time: u64,
}
fn key(m: &Value) -> Option<Value> {
    let role = m["role"].as_str()?;
    let t = m.get("timestamp")?;
    (t.is_number() || t.is_string()).then(|| {
        json!([
            role,
            t,
            m["toolCallId"].as_str().unwrap_or(""),
            m["customType"].as_str().unwrap_or("")
        ])
    })
}
/// A kept message is returned as a new message, never as the handle it came in with. The extension
/// runner compares handles, and a changed list makes it replay the system prompt sections and tool
/// declarations into one leading system message. The TypeScript hook returns deep copies on every
/// request, so every request with Prewalk loaded gets that leading message.
fn copy(message: &Value) -> ContextMessage {
    ContextMessage::from(message.clone())
}
pub(crate) fn build(messages: &ContextMessages, s: &mut State) -> ContextMessages {
    let mut success = HashSet::new();
    let (mut entry, mut completion) = (None, None);
    for (i, m) in messages.iter().enumerate() {
        m.edit(|v| {
            if v["role"] == "toolResult"
                && v["toolName"] == "enter_prewalk"
                && v["isError"] != true
                && let Some(id) = v["toolCallId"].as_str()
            {
                success.insert(id.to_owned());
            }
            if v["role"] == "custom" {
                if v["customType"] == prompt("ENTRY_MESSAGE_TYPE")
                    && s.phase == Phase::Idle
                    && s.entry_active
                {
                    entry = Some(i)
                }
                if v["customType"] == prompt("COMPLETION_MESSAGE_TYPE")
                    && s.phase == Phase::Implementing
                    && s.completion_pending
                {
                    completion = Some(i)
                }
            }
        });
    }
    let is_call = |v: &Value| {
        v["type"] == "toolCall"
            && v["name"] == "enter_prewalk"
            && v["id"].as_str().is_some_and(|i| success.contains(i))
    };
    let mut out = Vec::with_capacity(messages.len() + 1);
    for (i, m) in messages.iter().enumerate() {
        let kept = m.edit(|v| {
            if v["role"] == "custom"
                && let Some(t) = v["customType"].as_str()
            {
                if t == prompt("COMPLETION_MESSAGE_TYPE") {
                    return (completion == Some(i)).then(|| copy(v));
                }
                if t.starts_with(prompt("CONTROL_MESSAGE_PREFIX")) {
                    return (entry == Some(i)
                        || (s.phase == Phase::Planning
                            && t == prompt("CONTINUATION_MESSAGE_TYPE")
                            && v["content"] == prompt("CONTINUATION_INSTRUCTION")))
                    .then(|| copy(v));
                }
            }
            if v["role"] == "toolResult"
                && v["toolName"] == "enter_prewalk"
                && v["toolCallId"]
                    .as_str()
                    .is_some_and(|i| success.contains(i))
            {
                return None;
            }
            if v["role"] == "assistant"
                && let Some(c) = v["content"].as_array()
                && c.iter().any(is_call)
            {
                if !c.iter().any(|p| p["type"] == "toolCall" && !is_call(p)) {
                    return None;
                }
                let mut stripped = v.clone();
                stripped["content"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|p| !is_call(p));
                return Some(ContextMessage::from(stripped));
            }
            Some(copy(v))
        });
        out.extend(kept)
    }
    let (kind, text, depth) = match s.phase {
        Phase::Planning if s.run.review_approved => (
            "PLAN_APPROVED_MESSAGE_TYPE",
            "PLAN_APPROVED_INSTRUCTION",
            false,
        ),
        Phase::Planning if s.run.review_required => (
            "PLAN_REVIEW_MESSAGE_TYPE",
            "PLAN_REVIEW_PLANNING_INSTRUCTION",
            true,
        ),
        Phase::Planning => ("PLANNING_MESSAGE_TYPE", "PLANNING_INSTRUCTION", true),
        Phase::Implementing => (
            "IMPLEMENTATION_MESSAGE_TYPE",
            if s.classified {
                "GATED_VERIFICATION_INSTRUCTION"
            } else {
                "VERIFICATION_INSTRUCTION"
            },
            false,
        ),
        _ => {
            s.anchor = None;
            return out;
        }
    };
    let i = s
        .anchor
        .as_ref()
        .filter(|a| a.phase == s.phase)
        .and_then(|a| match &a.key {
            Some(k) => out
                .iter()
                .position(|m| m.edit(|v| key(v).as_ref() == Some(k)))
                .map(|i| i + 1),
            None => (a.index <= out.len()).then_some(a.index),
        })
        .unwrap_or_else(|| {
            let i = out.len();
            s.anchor = Some(Anchor {
                phase: s.phase,
                key: out.last().and_then(|m| m.edit(|v| key(v))),
                index: i,
                time: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            });
            i
        });
    let mut content = prompt(text).to_owned();
    if depth
        && let Some(d) = s
            .depth
            .as_ref()
            .and_then(|d| PROMPTS["EXPLORATION_DEPTH_GUIDANCE"][d].as_str())
    {
        content.push_str("\n\n");
        content.push_str(d);
    }
    out.insert(i,json!({"role":"custom","customType":prompt(kind),"content":content,"display":false,"timestamp":s.anchor.as_ref().unwrap().time}).into());
    out
}
