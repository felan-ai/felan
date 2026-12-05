use crate::{diagnostic, expiry::Expiry, prompt, prune, selection, summary};
use felan_extension::{
    ExtensionApi, ExtensionContext, Init, LoggerLevel, Result, hooks::*, ui::PresentationChange,
};
use felan_models::{
    ContentBlock, Context, InputContent, Message, Model, StopReason, StreamOptions, Usage,
    UserMessage, clamp_thinking_level,
};
use felan_protocol::UiStatusSeverity;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    sync::{Arc, LazyLock, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

use uuid::Uuid;

fn configured<'a>(api: &'a ExtensionApi, key: &str, default: &'a str) -> &'a str {
    api.config
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
}
fn reference(m: &Model) -> String {
    format!("{}/{}", m.provider, m.id)
}
pub(crate) async fn can_compact(ctx: &ExtensionContext, api: &ExtensionApi) -> bool {
    (configured(api, "method", "summary") == "classifier" && api.runtime.classifier().is_some())
        || selection::resolve(ctx, configured(api, "model", "inherit"))
            .await
            .ok()
            .flatten()
            .is_some()
}
struct Pending {
    id: String,
    session: String,
    reason: CompactReason,
    retry: bool,
    first: String,
}
type Attempt = Arc<Mutex<Option<Pending>>>;
pub(crate) fn register(init: &mut Init<'_>, expiry: Arc<Expiry>) -> Result<()> {
    let reg = &init.api.registration;
    let pending = Attempt::default();
    let api = init.api.clone();
    reg.on::<SessionBeforeCompact>({
        let pending = pending.clone();
        move |e, ctx| {
            let api = api.clone();
            let pending = pending.clone();
            let from_expiry = expiry.take_trigger();
            Box::pin(async move {
                pending.lock().unwrap().take();
                let mut a = Run {
                    e,
                    ctx,
                    api: &api,
                    from_expiry,
                    prune: json!({"status":"off"}),
                };
                let result = match a.before().await {
                    Err(err) if from_expiry => {
                        a.decline("prompt-preparation-failed", None, None, Some(&err), None)
                    }
                    r => r,
                }?;
                if let Some(compaction) = result.as_ref().and_then(|r| r.compaction.as_ref())
                    && let Some(details) = &compaction.details
                {
                    *pending.lock().unwrap() = Some(Pending {
                        id: details["attemptId"].as_str().unwrap_or("").into(),
                        session: ctx.session_id.clone(),
                        reason: e.reason,
                        retry: e.will_retry,
                        first: e.preparation.first_kept_entry_id.clone(),
                    });
                }
                Ok(result)
            })
        }
    })?;
    reg.on::<SessionCompact>({
        let pending = pending.clone();
        move |e, ctx| {
            let p = pending.lock().unwrap().take();
            Box::pin(async move {
                if let Some(p) = p
                    && e.from_extension
                {
                    let d = &e.compaction_entry["details"];
                    if d["namespace"] == "felan.session-compaction"
                        && d["schemaVersion"] == 1
                        && d["attemptId"] == p.id
                        && d["sessionId"] == p.session
                        && d["reason"] == json!(p.reason)
                        && d["willRetry"] == p.retry
                    {
                        let _persisted_on_branch = ctx.read_transcript(|t| {
                            t.get_branch(None)
                                .iter()
                                .any(|entry| entry["id"] == e.compaction_entry["id"])
                        })? && e.compaction_entry["firstKeptEntryId"]
                            == p.first;
                    }
                }
                Ok(None)
            })
        }
    })?;
    macro_rules! clear {($($event:ty),*)=>{$(reg.on::<$event>({let p=pending.clone(); move |_,_| {p.lock().unwrap().take();Box::pin(async{Ok(None)})}})?;)*};}
    clear!(
        SessionCompactFailed,
        SessionStart,
        SessionShutdown,
        SessionBeforeSwitch,
        SessionBeforeFork,
        SessionBeforeTree
    );
    Ok(())
}
struct Run<'a> {
    e: &'a SessionBeforeCompact,
    ctx: &'a ExtensionContext,
    api: &'a ExtensionApi,
    from_expiry: bool,
    prune: Value,
}
type Reply = Result<Option<CompactReply>>;
fn cancel() -> Reply {
    Ok(Some(CompactReply {
        cancel: Some(true),
        ..Default::default()
    }))
}
impl Run<'_> {
    fn log(&self, level: LoggerLevel, fields: Value, msg: &str) {
        self.api
            .runtime
            .logger()
            .child(
                json!({"component":"session-compaction"})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .emit(level, fields.as_object().unwrap().clone(), Some(msg));
    }
    fn decline(
        &self,
        reason: &str,
        model: Option<&Model>,
        stop: Option<&str>,
        error: Option<&str>,
        detail: Option<&str>,
    ) -> Reply {
        if self.from_expiry {
            let mut fields = json!({"sessionId":summary::sanitize(&self.ctx.session_id,256),"trigger":"cache-expiry","reason":reason});
            if let Some(v) = error
                .map(|v| diagnostic::redact(v, 1024))
                .filter(|v| !v.is_empty())
            {
                fields["errorMessage"] = v.into();
            }
            self.log(
                LoggerLevel::Info,
                fields,
                "session compaction cache expiry cancelled",
            );
            return cancel();
        }
        if self.e.signal.is_cancelled() {
            return Ok(None);
        }
        let diagnostic = diagnostic::build(&json!({
            "reason": reason, "sessionId": self.ctx.session_id, "attemptId": Uuid::now_v7().to_string(),
            "trigger": self.e.reason, "willRetry": self.e.will_retry,
            "requestedModel":configured(self.api, "model", "inherit"), "selectedModel": model.map(reference),
            "errorMessage": error, "stopReason": stop, "detail": detail, "prune": self.prune
        }));
        if let Ok(s) = self.ctx.session() {
            let _ = s.append_entry(diagnostic::CUSTOM_TYPE, Some(diagnostic));
        }
        if let Some(ui) = &self.ctx.ui {
            let _ = ui.present(PresentationChange::Notify(
                UiStatusSeverity::Warning,
                diagnostic::WARNING,
            ));
        }
        Ok(None)
    }
    fn accept(
        &self,
        text: String,
        continuity: Value,
        selection: Value,
        files: &Value,
        id: String,
        usage: Option<Usage>,
    ) -> Reply {
        let mut details = json!({"namespace":"felan.session-compaction","schemaVersion":1,"continuity":continuity,"attemptId":id,"sessionId":self.ctx.session_id,"reason":self.e.reason,"willRetry":self.e.will_retry});
        details
            .as_object_mut()
            .unwrap()
            .extend(selection.as_object().unwrap().clone());
        details["prune"] = self.prune.clone();
        for k in ["readFiles", "modifiedFiles"] {
            if files[k].as_array().is_some_and(|v| !v.is_empty()) {
                details[k] = files[k].clone();
            }
        }
        if self.from_expiry {
            details["trigger"] = "cache-expiry".into();
        }
        Ok(Some(CompactReply {
            cancel: None,
            compaction: Some(Compaction {
                summary: text,
                first_kept_entry_id: self.e.preparation.first_kept_entry_id.clone(),
                tokens_before: self.e.preparation.tokens_before,
                estimated_tokens_after: None,
                details: Some(details),
                usage,
            }),
        }))
    }
    fn request_log(
        &self,
        m: &Model,
        latency: u128,
        outcome: &str,
        reason: Option<&str>,
        usage: Option<&Usage>,
    ) {
        let trigger = if self.from_expiry {
            json!("cache-expiry")
        } else {
            json!(self.e.reason)
        };
        let mut fields = json!({
            "sessionId": summary::sanitize(&self.ctx.session_id,256), "method":"summary", "trigger":trigger,
            "model": summary::sanitize(&reference(m),256), "latencyMs":latency as u64, "outcome":outcome
        });
        if let Some(r) = reason {
            fields["reason"] = summary::sanitize(&diagnostic::redact(r, 1024), 256).into();
        }
        if let Some(u) = usage {
            fields["usage"] = json!({"input":u.input,"cacheRead":u.cache_read,"cacheWrite":u.cache_write,"output":u.output,"cost":u.cost.total});
            let total = u.input + u.cache_read + u.cache_write;
            if total > 0. {
                fields["cacheShare"] = json!((u.cache_read / total * 1000.).round() / 1000.);
            }
        }
        self.log(LoggerLevel::Info, fields, "session compaction request");
    }
    async fn before(&mut self) -> Reply {
        let e = self.e;
        let ctx = self.ctx;
        if e.signal.is_cancelled() {
            return cancel();
        }
        let files = summary::file_lists(e);
        let requested = configured(self.api, "model", "inherit");
        let mut prepared = None;
        if configured(self.api, "method", "summary") == "classifier"
            && let Some(classifier) = self.api.runtime.classifier()
        {
            let span = summary::prepare_span(e);
            let evidence = summary::extract_evidence(&span);
            let pruned = prune::prune(&evidence, &span.metadata, classifier, e).await;
            if e.signal.is_cancelled() {
                return cancel();
            }
            let failure = match pruned {
                Ok(v) => {
                    self.prune = v["report"].clone();
                    let mut fields = json!({"sessionId":ctx.session_id});
                    if let Some(debug) = v["debug"].as_object() {
                        fields.as_object_mut().unwrap().extend(debug.clone());
                        if let Some(error) = v["debug"]["error"].as_str() {
                            fields["error"] = diagnostic::redact(error, 1024).into();
                        }
                    }
                    self.log(LoggerLevel::Debug, fields, "session compaction prune");
                    if self.prune["status"] != "skipped"
                        || self.prune["reason"] != "classifier-failed"
                    {
                        let Some(text) = prompt::build(e, &span, &v["evidence"], None, true) else {
                            return self.decline(
                                "prompt-preparation-failed",
                                None,
                                None,
                                None,
                                None,
                            );
                        };
                        let classifier = &self.prune["classifier"];
                        let model = match (
                            classifier["provider"].as_str(),
                            classifier["model"].as_str(),
                        ) {
                            (Some(p), Some(m)) if !p.is_empty() && !m.is_empty() => {
                                format!("{p}/{m}")
                            }
                            _ => "classifier".into(),
                        };
                        return self.accept(
                            summary::strip_file_lists(&text) + &summary::format_file_lists(&files),
                            summary::merge_continuity(None, &v["evidence"]),
                            json!({"requestedModel":"inherit","selectedModel":model,"method":"classifier"}),
                            &files, Uuid::now_v7().to_string(), None,
                        );
                    }
                    v["debug"]["error"].as_str().unwrap_or("").to_owned()
                }
                Err(error) => {
                    self.prune = json!({"status":"skipped","reason":"classifier-failed"});
                    error
                }
            };
            let mut fields = json!({"sessionId":ctx.session_id});
            let err = diagnostic::redact(&failure, 1024);
            if !err.is_empty() {
                fields["errorMessage"] = err.into();
            }
            self.log(
                LoggerLevel::Warn,
                fields,
                "session compaction classifier failed; trying verified summary",
            );
            prepared = Some((span, evidence));
        }
        let Some((model, fallback)) = selection::resolve(ctx, requested).await? else {
            return self.decline("model-unavailable", None, None, None, None);
        };
        let (span, evidence) = prepared.unwrap_or_else(|| {
            let span = summary::prepare_span(e);
            let evidence = summary::extract_evidence(&span);
            (span, evidence)
        });
        let prior = summary::latest_continuity(&e.branch_entries);
        let max_tokens = (0.8 * e.preparation.settings.reserve_tokens.max(1.))
            .floor()
            .min(if model.max_tokens == 0. {
                f64::INFINITY
            } else {
                model.max_tokens
            });
        let Some(text) = prompt::build(e, &span, &evidence, prior.as_ref(), false).filter(|p| {
            !(model.context_window > 0.
                && p.len().div_ceil(4) as f64 + max_tokens > model.context_window)
        }) else {
            return self.decline("prompt-budget-exceeded", Some(&model), None, None, None);
        };
        let id = Uuid::now_v7().to_string();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let context = Context {
            system_prompt: Some(prompt::SYSTEM.into()),
            messages: vec![Message::User(UserMessage {
                role: Default::default(),
                content: InputContent::Blocks(vec![ContentBlock::Text {
                    text,
                    text_signature: None,
                }]),
                timestamp,
            })],
            tools: None,
        };
        let timeout = ctx
            .session()
            .and_then(|s| s.settings())
            .ok()
            .and_then(|settings| {
                settings
                    .pointer("/retry/provider/timeoutMs")
                    .filter(|v| !v.is_null())
                    .or_else(|| settings.get("httpIdleTimeoutMs").filter(|v| !v.is_null()))
                    .map_or(Some(300000.), Value::as_f64)
            })
            .filter(|n| n.is_finite() && *n > 0.)
            .map(|n| n as u64);
        let options = StreamOptions {
            signal: e.signal.clone(),
            max_tokens: Some(max_tokens),
            timeout_ms: timeout,
            max_retries: Some(0),
            cache_retention: Some("none".into()),
            session_id: Some(id.clone()),
            reasoning: ctx
                .thinking_level
                .as_deref()
                .filter(|l| model.reasoning && *l != "off")
                .map(|l| clamp_thinking_level(&model, l).into()),
            ..Default::default()
        };
        let started = Instant::now();
        let response = match &ctx.model_registry {
            Some(reg) => reg.complete(&model, &context, options).await,
            None => Err("Model registry is unavailable".into()),
        };
        let latency = started.elapsed().as_millis();
        let response = match response {
            Ok(r) => r,
            Err(err) => {
                let aborted = e.signal.is_cancelled();
                self.request_log(
                    &model,
                    latency,
                    "failed",
                    Some(if aborted { "aborted" } else { &err }),
                    None,
                );
                if aborted {
                    return cancel();
                }
                return self.decline("model-request-failed", Some(&model), None, Some(&err), None);
            }
        };
        let log = |outcome: &str, reason: Option<&str>| {
            self.request_log(&model, latency, outcome, reason, Some(&response.usage))
        };
        if e.signal.is_cancelled() {
            log("failed", Some("aborted"));
            return cancel();
        }
        if response.stop_reason != StopReason::Stop {
            let stop = json!(response.stop_reason);
            let stop = stop.as_str().unwrap();
            log(
                if matches!(
                    response.stop_reason,
                    StopReason::Error | StopReason::Aborted
                ) {
                    "failed"
                } else {
                    "rejected"
                },
                Some(&format!("response-{stop}")),
            );
            return self.decline(
                "model-response-invalid",
                Some(&model),
                Some(stop),
                response.error_message.as_deref(),
                None,
            );
        }
        if response
            .content
            .iter()
            .any(|p| matches!(p, ContentBlock::ToolCall { .. }))
        {
            log("rejected", Some("response-tool-call"));
            return self.decline(
                "model-response-invalid",
                Some(&model),
                Some("toolUse"),
                None,
                Some("model returned a tool call"),
            );
        }
        let text = response
            .content
            .iter()
            .filter_map(|p| {
                if let ContentBlock::Text { text, .. } = p {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let text = text.trim_matches(crate::recall::space);
        if text.is_empty() {
            log("rejected", Some("response-empty"));
            return self.decline(
                "model-response-invalid",
                Some(&model),
                None,
                None,
                Some("empty summary"),
            );
        }
        static CLAIM: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?-u:\b)(?:tests?|verification|deployment|publication|published|completed)(?-u:\b)[^\r\n\x{2028}\x{2029}]{0,40}(?-u:\b)(?:passed|successful|complete|completed|deployed|published)(?-u:\b)").unwrap()
        });
        if CLAIM.is_match(text)
            && !evidence["items"].as_array().into_iter().flatten().any(|i| {
                matches!(i["kind"].as_str(), Some("test" | "command" | "file"))
                    && matches!(i["status"].as_str(), Some("succeeded" | "completed"))
            })
        {
            log("rejected", Some("unsupported-claim"));
            return self.decline(
                "model-response-unsupported",
                Some(&model),
                None,
                None,
                Some("unsupported completion claim"),
            );
        }
        let continuity = summary::merge_continuity(prior.as_ref(), &evidence);
        let rendered = summary::render_continuity(&continuity);
        let mut text = summary::strip_file_lists(text);
        if !rendered.is_empty() {
            text.push_str("\n\n## Protected Continuity\n");
            text.push_str(&rendered);
        }
        text.push_str(&summary::format_file_lists(&files));
        let mut selection = json!({"requestedModel":requested,"selectedModel":reference(&model)});
        if fallback {
            selection["modelFallback"] = "inherit".into();
        }
        selection["method"] = "summary".into();
        log("accepted", None);
        self.accept(
            text,
            continuity,
            selection,
            &files,
            id,
            Some(response.usage),
        )
    }
}
