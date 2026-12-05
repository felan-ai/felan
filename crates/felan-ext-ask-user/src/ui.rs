use crate::data::{ASK_USER_FORM_HINT, actions, decode_answer, fields};
use crate::{AskUserExecution, AskUserHost, AskUserQuestion, AskUserRequest};
use async_trait::async_trait;
use felan_extension::ui::{CancelReason, ExtensionUi, RequestOptions, UiRequestResult};
use felan_protocol::wire;
use serde_json::{Value, json};
use std::fmt::Write;
use std::sync::Arc;

pub struct UiAskUserHost(pub Arc<dyn ExtensionUi>);

#[async_trait]
impl AskUserHost for UiAskUserHost {
    async fn ask(&self, req: &AskUserRequest, ctx: AskUserExecution<'_>) -> Result<Value, String> {
        let aborted = || json!({"status":"cancelled","reason":"abort"});
        if ctx.signal.is_cancelled() {
            return Ok(aborted());
        }
        let form = create_form(&req.questions)?;
        let result = self
            .0
            .request(
                serde_json::from_value(form.clone()).map_err(|e| e.to_string())?,
                RequestOptions {
                    signal: Some(ctx.signal.clone()),
                    deferrable: Some(true),
                    timeout_ms: req
                        .hints
                        .get("timeout")
                        .and_then(Value::as_f64)
                        .map(|n| n as u64),
                    ..Default::default()
                },
            )
            .await?;
        if ctx.signal.is_cancelled() {
            return Ok(aborted());
        }
        match result {
            UiRequestResult::Deferred { interaction_id } => {
                Ok(json!({"status":"deferred","interactionId":interaction_id}))
            }
            UiRequestResult::Cancelled { reason } => Ok(match reason {
                CancelReason::Unsupported => json!({"status":"cancelled","reason":"unavailable"}),
                CancelReason::Drain | CancelReason::Restart => {
                    json!({"status":"cancelled","reason":"abort","message":format!("Ask-user prompt interrupted by host {}.",reason.as_str())})
                }
                _ => json!({"status":"cancelled","reason":reason.as_str()}),
            }),
            UiRequestResult::Answered { answer } => {
                let a = wire::validate_ui_form_answer(&form, &json!(answer))
                    .map_err(|e| e.to_string())?;
                let answers = decode_answer(&req.questions, &a)?;
                if answers.is_null() {
                    Ok(json!({"status":"cancelled","reason":"user"}))
                } else {
                    Ok(json!({"status":"answered","answers":answers}))
                }
            }
        }
    }
}

fn markdown_text(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{9f}' => {
                write!(&mut out, "\\\\u{:04x}", c as u32).expect("write to string")
            }
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if "\\`*_{}[]()#+.!|~-".contains(c) => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

pub fn create_form(questions: &[AskUserQuestion]) -> Result<Value, String> {
    let wizard = questions.len() > 1;
    let mut sections = Vec::new();
    for (i, q) in questions.iter().enumerate() {
        sections.push(format!(
            "## Question {}: {}",
            i + 1,
            markdown_text(&q.header)
        ));
        sections.push(markdown_text(&q.question));
        if let Some(context) = &q.context {
            sections.push(markdown_text(context));
        }
        if !q.options.is_empty() {
            sections.push(
                q.options
                    .iter()
                    .map(|o| {
                        let mut line = format!("- {}", markdown_text(&o.title));
                        if let Some(d) = &o.description {
                            line.push_str(": ");
                            line.push_str(&markdown_text(d));
                        }
                        line
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            sections.push(
                if q.allow_multiple {
                    "Select one or more listed options."
                } else {
                    "Select exactly one listed option."
                }
                .into(),
            );
            if q.allow_freeform {
                sections.push("Choose listed options or write an answer, not both. Comments apply only to listed options.".into());
            }
        }
        if wizard {
            sections.push("Choose an answer type. Leave other answer fields empty; skipping requires all fields for this question to be empty.".into());
        }
    }
    let mut hint = json!(ASK_USER_FORM_HINT);
    hint["data"] = json!({"questions":questions});
    let (title, fallback) = if wizard {
        (
            format!("Answer {} questions", questions.len()),
            "Answer the questions or explicitly skip individual questions. At least one answer is required.",
        )
    } else {
        ("Answer question".into(), "Answer the question or cancel.")
    };
    wire::parse_ui_form(&json!({
        "hint": hint, "title": title, "markdown": sections.join("\n\n"), "fallback": fallback,
        "input": { "fields": fields(questions) }, "actions": actions(),
    }))
    .map_err(|_| {
        "Ask-user content cannot be represented within generic form limits (128 KiB hint data)."
            .into()
    })
}
