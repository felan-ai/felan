use crate::{
    CompactionSettings, Reason, estimate_context_tokens, estimate_projected_context_tokens,
    patterns::*,
};
use felan_models::{AssistantMessage, StopReason};
use felan_session::{SessionEntry, SessionProjection};
use serde_json::{Value, json};

pub fn should_compact(
    context_tokens: u64,
    context_window: f64,
    settings: &CompactionSettings,
) -> bool {
    settings.enabled && context_tokens as f64 > context_window - settings.reserve_tokens as f64
}

pub fn is_context_overflow(message: &AssistantMessage, context_window: f64) -> bool {
    let input = message.usage.input + message.usage.cache_read;
    match message.stop_reason {
        StopReason::Error => message.error_message.as_ref().is_some_and(|s| {
            let s = s.to_ascii_lowercase();
            !NON_OVERFLOW.is_match(&s)
                && (OVERFLOW.is_match(&s)
                    || message.provider == "cerebras" && CEREBRAS.is_match(&s))
        }),
        StopReason::Stop => context_window != 0. && input > context_window,
        StopReason::Length => {
            context_window != 0. && message.usage.output == 0. && input >= context_window * 0.99
        }
        _ => false,
    }
}

pub struct AutoCheck<'a> {
    pub assistant: &'a AssistantMessage,
    pub entry_id: Option<&'a str>,
    /// None when the selected model does not match the model that produced the message.
    pub message_max_tokens: Option<f64>,
    /// Use the producing model's context window when it matches, otherwise the selected model's.
    pub context_window: f64,
    pub skip_aborted: bool,
    pub recovery_attempted: bool,
    pub agent_messages: &'a [Value],
}
#[derive(Debug, PartialEq, Eq)]
pub enum AutoDecision {
    None,
    Compact { reason: Reason, will_retry: bool },
    RecoveryFailed { event: Value },
}

pub fn check_auto_compaction(
    check: &AutoCheck<'_>,
    settings: &CompactionSettings,
    branch: &[&SessionEntry],
    projection: &SessionProjection,
) -> AutoDecision {
    let m = check.assistant;
    if !settings.enabled || check.skip_aborted && m.stop_reason == StopReason::Aborted {
        return AutoDecision::None;
    }
    let window = check.context_window;
    let compact_time = projection
        .entries
        .iter()
        .find(|e| e.source_entry["type"] == "compaction")
        .and_then(|e| e.messages.iter().find(|m| m["role"] == "compactionSummary"))
        .and_then(|m| m["timestamp"].as_i64());
    if compact_time.is_some_and(|t| m.timestamp <= t) {
        return AutoDecision::None;
    }
    if let Some(max_tokens) = check.message_max_tokens {
        let id = check.entry_id;
        let projected = id.is_none_or(|id| {
            projection.entries.iter().any(|e| {
                e.source_entry["id"] == id && e.messages.iter().any(|m| m["role"] == "assistant")
            })
        });
        let tail = id
            .and_then(|id| branch.iter().position(|e| e["id"] == id))
            .map_or(&[][..], |i| &branch[i + 1..]);
        let retained = id.is_none_or(|id| {
            !tail.iter().any(|e| e["type"] == "compaction")
                && !tail
                    .iter()
                    .rfind(|e| e["type"] == "context_edit" && e["targetId"] == id)
                    .is_some_and(|e| e["replacement"].is_null())
        });
        let overflow =
            (m.stop_reason == StopReason::Error && retained && is_context_overflow(m, 0.))
                || (projected
                    && !tail.iter().any(|e| e["type"] == "context_edit")
                    && is_context_overflow(m, window));
        let length = projected
            && m.stop_reason == StopReason::Length
            && max_tokens > 0.
            && m.usage.output < max_tokens;
        if overflow || length {
            let will_retry = m.stop_reason != StopReason::Stop;
            if will_retry && check.recovery_attempted {
                let error = if overflow {
                    "Context overflow recovery failed after one compact-and-retry attempt. Try reducing context or switching to a larger-context model."
                } else {
                    "Truncated response recovery failed after one compact-and-retry attempt."
                };
                return AutoDecision::RecoveryFailed {
                    event: json!({"type":"compaction_end","reason":"overflow","aborted":false,"willRetry":false,"errorMessage":error}),
                };
            }
            return AutoDecision::Compact {
                reason: Reason::Overflow,
                will_retry,
            };
        }
    }
    let usage = &m.usage;
    let direct = if usage.total_tokens != 0. {
        usage.total_tokens
    } else {
        usage.input + usage.output + usage.cache_read + usage.cache_write
    };
    let tokens = if projection
        .entries
        .iter()
        .any(|e| e.source_entry["type"] == "context_edit")
    {
        estimate_projected_context_tokens(projection, branch).tokens
    } else if m.stop_reason == StopReason::Error || direct == 0. {
        let estimate = estimate_context_tokens(check.agent_messages);
        if let Some(t) = compact_time
            && estimate
                .last_usage_index
                .and_then(|i| check.agent_messages[i]["timestamp"].as_i64())
                .is_some_and(|stamp| stamp <= t)
        {
            return AutoDecision::None;
        }
        estimate.tokens
    } else {
        direct as u64
    };
    if should_compact(tokens, window, settings) {
        AutoDecision::Compact {
            reason: Reason::Threshold,
            will_retry: false,
        }
    } else {
        AutoDecision::None
    }
}
