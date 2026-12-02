use crate::review::{self, cut, len, string};
use felan_extension::{
    Result,
    config::Config,
    services::{ModelCallOptions, ModelsService},
};
use felan_models::{
    CancellationToken, ContentBlock, Context, InputContent, Message, ModelReference, StopReason,
    UserMessage,
};
use futures::{StreamExt, stream};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, LazyLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
static REDACT: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"(?i)Bearer\s+[^\s,;]+", "Bearer [redacted]"),
        (
            r"(?-u:\b)(?:sk-[A-Za-z0-9_-]{8,}|xox[baprs]-[A-Za-z0-9-]{8,})(?-u:\b)",
            "[redacted]",
        ),
        (
            r"(?i)(?-u:\b)(api[-_ ]?key|access[-_ ]?token|secret|authorization)\s*[:=]\s*[^\s,;]+",
            "$1=[redacted]",
        ),
        (r"(?i)https?://[^\s)]+", "[provider URL]"),
    ]
    .into_iter()
    .map(|(p, r)| (Regex::new(p).unwrap(), r))
    .collect()
});
pub(super) fn safe(err: &str, limit: usize) -> String {
    let mut msg = err.to_owned();
    for (re, replacement) in REDACT.iter() {
        if re.is_match(&msg) {
            msg = re.replace_all(&msg, *replacement).into_owned();
        }
    }
    cut(&msg, limit)
}
pub(super) struct Choice {
    pub reference: String,
    pub label: String,
    max_tokens: f64,
}
pub(super) struct Models {
    pub service: Arc<dyn ModelsService>,
    pub config: Arc<Config>,
}
impl Models {
    pub async fn catalogue(&self, signal: &CancellationToken) -> Result<Vec<Choice>> {
        let found = tokio::select! {biased;_=signal.cancelled()=>return Err("Fusion was cancelled.".into()),r=self.service.get_available(None,Some(signal))=>r?};
        if found.len() > 10000 {
            return Err(
                "Fusion supports at most 10000 available models. No models were omitted.".into(),
            );
        }
        let mut seen = HashSet::new();
        let mut list = vec![];
        for m in found {
            let reference = format!("{}/{}", m.provider, m.id);
            let label = format!("{} ({reference})", m.name);
            if m.provider.is_empty()
                || m.id.is_empty()
                || reference.len() > 300
                || reference.chars().any(char::is_whitespace)
                || !seen.insert(reference.clone())
                || label.len() > 4096
            {
                return Err("Invalid Fusion model catalogue.".into());
            }
            if m.input.iter().any(|s| s == "text") {
                list.push(Choice {
                    reference,
                    label,
                    max_tokens: m.max_tokens,
                });
            }
        }
        Ok(list)
    }
    pub async fn request(
        &self,
        reference: &str,
        prompt: &str,
        parent: &CancellationToken,
    ) -> Result<Value> {
        let signal = parent.child_token();
        let timeout = self.config["timeoutSeconds"].as_u64().unwrap_or(120);
        let limit = self.config["maxOutputChars"].as_u64().unwrap_or(12000) as usize;
        let task = async {
            let found = self.catalogue(&signal).await?;
            let m = found
                .iter()
                .find(|c| c.reference == reference)
                .ok_or_else(|| format!("Fusion model is no longer available: {reference}"))?;
            let (provider, id) = reference
                .split_once('/')
                .ok_or("Invalid Fusion model catalogue.")?;
            let start = tokio::time::Instant::now();
            let ctx=Context{system_prompt:Some("Answer only the user's prompt. Do not use tools or claim to have executed actions.".into()),messages:vec![Message::User(UserMessage{role:Default::default(),content:InputContent::Text(prompt.into()),timestamp:now()})],tools:None};
            let estimate = 256_f64.max((limit as f64 / 3.).ceil());
            let msg = self
                .service
                .complete_simple(
                    &ModelReference {
                        provider: provider.into(),
                        id: id.into(),
                    },
                    ctx,
                    ModelCallOptions {
                        signal: Some(signal.clone()),
                        max_tokens: Some(if m.max_tokens > 0. {
                            estimate.min(m.max_tokens)
                        } else {
                            estimate
                        }),
                        reasoning: self.config["thinking"]
                            .as_str()
                            .filter(|s| *s != "off")
                            .map(String::from),
                        ..Default::default()
                    },
                )
                .await?;
            let text = msg
                .content
                .iter()
                .filter_map(|b| {
                    if let ContentBlock::Text { text, .. } = b {
                        Some(text.as_str())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let text = text.trim();
            if matches!(msg.stop_reason, StopReason::Error | StopReason::Aborted) || text.is_empty()
            {
                return Err("Fusion model returned no usable text.".into());
            }
            let mut r = json!({"text":cut(text,limit),"model":format!("{}/{}",msg.provider,msg.model),"durationMs":start.elapsed().as_millis() as u64});
            let u = msg.usage;
            if [u.input, u.output, u.total_tokens, u.cost.total]
                .iter()
                .all(|n| n.is_finite() && *n >= 0.)
            {
                r["usage"] = json!({"input":u.input,"output":u.output,"totalTokens":u.total_tokens,"estimatedCost":u.cost.total});
            }
            if len(text) > limit {
                r["truncated"] = true.into();
            }
            Ok(r)
        };
        tokio::select! {biased;_=parent.cancelled()=>{signal.cancel();Err("Fusion was cancelled.".into())},res=tokio::time::timeout(Duration::from_secs(timeout),task)=>res.unwrap_or_else(|_|{signal.cancel();Err(format!("Request timed out after {timeout} seconds."))})}
    }
    pub async fn panel(
        &self,
        review: &mut Value,
        targets: &[String],
        signal: &CancellationToken,
    ) -> Result<()> {
        let prompt = string(&review["prompt"]).to_owned();
        let mut jobs = Vec::new();
        for reference in targets {
            let p = &prompt;
            jobs.push(async move { (reference, self.request(reference, p, signal).await) });
        }
        let tasks = stream::iter(jobs);
        let mut work =
            tasks.buffer_unordered(self.config["concurrency"].as_u64().unwrap_or(4) as usize);
        let mut failures = vec![];
        while let Some((id, r)) = work.next().await {
            if signal.is_cancelled() {
                return Err("Fusion was cancelled.".into());
            }
            match r {
                Ok(mut answer) => {
                    if answer["model"] != *id {
                        answer["actualModel"] = answer["model"].clone();
                        answer["model"] = id.as_str().into();
                    }
                    review["answers"].as_array_mut().unwrap().push(answer);
                }
                Err(e) => failures.push(json!({"model":id,"message":safe(&e,300)})),
            }
        }
        let obj = review.as_object_mut().unwrap();
        obj.shift_remove("failures");
        obj.shift_remove("updatedAt");
        if !failures.is_empty() {
            obj.insert("failures".into(), failures.into());
        }
        review["updatedAt"] = now().into();
        let ids = review["participants"].as_array().unwrap().clone();
        let answers = review["answers"].as_array_mut().unwrap();
        if answers.len() < 2 {
            return Err(format!(
                "Fusion needs at least two successful model answers; received {} of {}.",
                answers.len(),
                ids.len()
            ));
        }
        answers.sort_by_key(|a| ids.iter().position(|v| v == &a["model"]));
        self.compare(review, signal)
            .await
            .map_err(|e| format!("Fusion comparison failed: {}", safe(&e, 300)))
    }
    pub async fn compare(&self, r: &mut Value, signal: &CancellationToken) -> Result<()> {
        let p = review::compare(string(&r["prompt"]), r["answers"].as_array().unwrap());
        r["comparison"] = self.request(string(&r["fusionModel"]), &p, signal).await?;
        r["updatedAt"] = now().into();
        Ok(())
    }
}
