use crate::{
    FileLists, Preparation, Reason, conversation::serialize_conversation, patterns::*, prompts::*,
};
use felan_models::{
    AssistantMessage, AssistantMessageEvent, ContentBlock, Context, InputContent, Message, Model,
    StopReason, StreamFn, StreamOptions, SystemMessage, Usage, UsageCost, UserMessage,
};
use felan_session::{SummaryOptions, Transcript};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RetrySettings {
    pub enabled: bool,
    pub max_retries: u32,
    pub base_delay_ms: u64,
    pub max_agent_delay_ms: Option<u64>,
}

impl Default for RetrySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_retries: 3,
            base_delay_ms: 2000,
            max_agent_delay_ms: Some(60_000),
        }
    }
}

pub type EventSink<'a> = dyn FnMut(Value) + Send + 'a;

pub struct SummaryModel<'a> {
    pub model: &'a Model,
    pub stream: &'a dyn StreamFn,
    pub options: StreamOptions,
    pub retry: Option<RetrySettings>,
}

impl SummaryModel<'_> {
    pub(crate) async fn request(
        &self,
        prompt: String,
        reason: Option<Reason>,
        emit: &mut EventSink<'_>,
    ) -> Result<AssistantMessage, String> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis() as i64;
        let context = Context {
            messages: vec![
                Message::System(SystemMessage {
                    role: Default::default(),
                    content: InputContent::Text(SUMMARIZATION_SYSTEM_PROMPT.into()),
                    sections: None,
                    tools_added: None,
                    tools_removed: None,
                    timestamp: 0,
                }),
                Message::User(UserMessage {
                    role: Default::default(),
                    content: InputContent::Blocks(vec![ContentBlock::Text {
                        text: prompt,
                        text_signature: None,
                    }]),
                    timestamp,
                }),
            ],
            ..Default::default()
        };
        let mut options = self.options.clone();
        options.cache_retention = Some("none".into());
        if reason.is_none() || options.session_id.is_none() {
            options.session_id = Some(Uuid::now_v7().to_string());
        }
        if !self.model.reasoning || options.reasoning.as_deref() == Some("off") {
            options.reasoning = None;
        }
        let mut attempt = 0;
        loop {
            let mut stream = self.stream.stream(self.model, &context, options.clone())?;
            let mut response = loop {
                match stream.next().await {
                    Some(
                        AssistantMessageEvent::Done { message, .. }
                        | AssistantMessageEvent::Error { error: message, .. },
                    ) => break message,
                    Some(_) => {}
                    None => return Err("Model stream closed without a final message".into()),
                }
            };
            let error = response.error_message.as_deref().unwrap_or_default();
            let retry = self.retry.filter(|p| {
                p.enabled
                    && attempt < p.max_retries
                    && response.stop_reason == StopReason::Error
                    && {
                        let error = error.to_ascii_lowercase();
                        !PERMANENT.is_match(&error) && TRANSIENT.is_match(&error)
                    }
            });
            let Some(retry) = retry else {
                if attempt > 0 {
                    emit(json!({"type":"summarization_retry_finished"}));
                }
                return Ok(response);
            };
            let delay = retry
                .base_delay_ms
                .saturating_mul(2u64.saturating_pow(attempt))
                .min((1 << 53) - 1)
                .min(retry.max_agent_delay_ms.unwrap_or(60_000));
            attempt += 1;
            emit(
                json!({"type":"summarization_retry_scheduled","attempt":attempt,"maxAttempts":retry.max_retries,"delayMs":delay,"errorMessage":error}),
            );
            tokio::select! {biased;
                ()=options.signal.cancelled()=>{emit(json!({"type":"summarization_retry_finished"}));response.stop_reason=StopReason::Aborted;response.error_message=None;return Ok(response)},
                ()=tokio::time::sleep(Duration::from_millis(delay))=>{}
            }
            emit(match reason {
                Some(reason) => {
                    json!({"type":"summarization_retry_attempt_start","source":"compaction","reason":reason})
                }
                None => {
                    json!({"type":"summarization_retry_attempt_start","source":"branchSummary"})
                }
            });
        }
    }
}

pub(crate) fn summary_text(response: &AssistantMessage, label: &str) -> Result<String, String> {
    match response.stop_reason {
        StopReason::Error => {
            return Err(format!(
                "{label} failed: {}",
                response
                    .error_message
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Unknown error")
            ));
        }
        StopReason::Length => {
            return Err(format!(
                "{label} failed: generation hit the token cap and the summary is incomplete"
            ));
        }
        _ => {}
    }
    let mut parts = Vec::new();
    for block in &response.content {
        match block {
            ContentBlock::Text { text, .. } => parts.push(text.as_str()),
            ContentBlock::ToolCall { .. } => {
                return Err(format!("{label} attempted to call a tool"));
            }
            _ => {}
        }
    }
    Ok(parts.join("\n"))
}
pub(crate) fn add_focus(prompt: &mut String, custom: Option<&str>) {
    if let Some(s) = custom.filter(|s| !s.is_empty()) {
        prompt.push_str("\n\nAdditional focus: ");
        prompt.push_str(s);
    }
}

fn history_prompt(p: &Preparation<'_>, custom: Option<&str>) -> String {
    let mut prompt = format!(
        "<conversation>\n{}\n</conversation>\n\n",
        serialize_conversation(p.messages_to_summarize.iter().copied())
    );
    if let Some(previous) = p.previous_summary.filter(|s| !s.is_empty()) {
        prompt.push_str(&format!(
            "<previous-summary>\n{previous}\n</previous-summary>\n\n{UPDATE_SUMMARIZATION_PROMPT}"
        ));
    } else {
        prompt.push_str(SUMMARIZATION_PROMPT);
    }
    add_focus(&mut prompt, custom);
    prompt
}

fn add_usage(a: Usage, b: Usage) -> Usage {
    let sum = |a: Option<f64>, b: Option<f64>| {
        (a.is_some() || b.is_some()).then_some(a.unwrap_or(0.) + b.unwrap_or(0.))
    };
    Usage {
        input: a.input + b.input,
        output: a.output + b.output,
        cache_read: a.cache_read + b.cache_read,
        cache_write: a.cache_write + b.cache_write,
        cache_write1h: sum(a.cache_write1h, b.cache_write1h),
        reasoning: sum(a.reasoning, b.reasoning),
        image_output: sum(a.image_output, b.image_output),
        total_tokens: a.total_tokens + b.total_tokens,
        cost: UsageCost {
            input: a.cost.input + b.cost.input,
            output: a.cost.output + b.cost.output,
            cache_read: a.cost.cache_read + b.cost.cache_read,
            cache_write: a.cost.cache_write + b.cost.cache_write,
            total: a.cost.total + b.cost.total,
            total_from_provider: Some(
                a.cost.total_from_provider == Some(true)
                    && b.cost.total_from_provider == Some(true),
            ),
        },
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Compaction {
    pub summary: String,
    pub first_kept_entry_id: String,
    pub tokens_before: u64,
    pub usage: Usage,
    pub details: FileLists,
}
impl Compaction {
    pub fn append_to(&self, transcript: &mut Transcript) -> io::Result<String> {
        transcript.append_compaction(
            &self.summary,
            Some(&self.first_kept_entry_id),
            self.tokens_before,
            SummaryOptions {
                details: Some(json!(self.details)),
                from_hook: Some(false),
                usage: Some(json!(self.usage)),
            },
        )
    }
}

pub async fn compact(
    p: Preparation<'_>,
    model: &SummaryModel<'_>,
    custom: Option<&str>,
    reason: Reason,
    emit: &mut EventSink<'_>,
) -> Result<Compaction, String> {
    let split = p.is_split_turn && !p.turn_prefix_messages.is_empty();
    let (mut summary, history_usage) = if split && p.messages_to_summarize.is_empty() {
        (
            p.previous_summary.unwrap_or("No prior history.").to_owned(),
            None,
        )
    } else {
        let response = model
            .request(history_prompt(&p, custom), Some(reason), emit)
            .await?;
        (
            summary_text(&response, "Summarization")?,
            Some(response.usage),
        )
    };
    let usage = if split {
        let mut prompt = format!(
            "# Conversation\n{}\n\n# Instructions\n{TURN_PREFIX_SUMMARIZATION_PROMPT}",
            serialize_conversation(p.turn_prefix_messages)
        );
        add_focus(&mut prompt, custom);
        let response = model.request(prompt, Some(reason), emit).await?;
        summary.push_str("\n\n---\n\n**Turn Context (split turn):**\n\n");
        summary.push_str(&summary_text(&response, "Turn prefix summarization")?);
        match history_usage {
            Some(u) => add_usage(u, response.usage),
            None => response.usage,
        }
    } else {
        history_usage.expect("a non-split summary has a history response")
    };
    if model.options.signal.is_cancelled() {
        return Err("Compaction cancelled".into());
    }
    p.files.append_to(&mut summary);
    if p.first_kept_entry_id.is_empty() {
        return Err("First kept entry has no UUID - session may need migration".into());
    }
    Ok(Compaction {
        summary,
        first_kept_entry_id: p.first_kept_entry_id.into(),
        tokens_before: p.tokens_before,
        usage,
        details: p.files,
    })
}
