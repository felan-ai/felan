use crate::*;
use regex::Regex;
use std::{sync::LazyLock, time::Duration};
fn pattern(input: &str) -> Regex {
    Regex::new(&input.lines().collect::<Vec<_>>().join("|")).expect("fixed provider error pattern")
}
fn retryable(m: &Value) -> bool {
    static TRANSIENT: LazyLock<Regex> =
        LazyLock::new(|| pattern(include_str!("retry/retryable_provider_error_pattern.txt")));
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        pattern(include_str!(
            "retry/non_retryable_provider_limit_error_pattern.txt"
        ))
    });
    static OVER: LazyLock<Regex> =
        LazyLock::new(|| pattern(include_str!("retry/overflow_patterns.txt")));
    static NON_OVER: LazyLock<Regex> =
        LazyLock::new(|| pattern(include_str!("retry/non_overflow_patterns.txt")));
    let Some(e) = m["errorMessage"].as_str() else {
        return false;
    };
    if m["stopReason"] != "error" {
        return false;
    }
    let error = e.to_ascii_lowercase();
    (!OVER.is_match(&error) || NON_OVER.is_match(&error))
        && !LIMIT.is_match(&error)
        && TRANSIENT.is_match(&error)
}
impl AgentSession {
    pub(crate) fn will_retry(&self, m: &Value) -> bool {
        let s = self.settings.lock().unwrap();
        let policy = &s["retry"];
        policy["enabled"] != false
            && !self.aborted.load(Ordering::Acquire)
            && self.attempt.load(Ordering::Acquire) < policy["maxRetries"].as_u64().unwrap_or(3)
            && retryable(m)
    }
    pub(crate) fn end_retry(&self, error: Option<&Value>) {
        let attempt = self.attempt.swap(0, Ordering::AcqRel);
        if attempt == 0 {
            return;
        }
        let mut event =
            json!({"type":"auto_retry_end","success":error.is_none(),"attempt":attempt});
        if let Some(e) = error {
            event["finalError"] = e.clone();
        }
        self.emit(event);
    }
    pub(crate) async fn retry(&self, m: &Value, id: &str) -> Result<bool> {
        if !self.will_retry(m) {
            if m["stopReason"] == "error" {
                self.end_retry(m.get("errorMessage"));
            }
            return Ok(false);
        }
        let attempt = self.attempt.fetch_add(1, Ordering::AcqRel) + 1;
        let settings = self.settings();
        let p = &settings["retry"];
        let max = p["maxRetries"].as_u64().unwrap_or(3);
        let delay = p["baseDelayMs"]
            .as_u64()
            .unwrap_or(2000)
            .saturating_mul(2u64.saturating_pow((attempt - 1).min(63) as u32))
            .min(9007199254740991)
            .min(p["maxAgentDelayMs"].as_u64().unwrap_or(60000));
        let mut abort = self.retry_cancel.subscribe();
        self.emit(json!({"type":"auto_retry_start","attempt":attempt,"maxAttempts":max,"delayMs":delay,"errorMessage":m["errorMessage"].as_str().filter(|s|!s.is_empty()).unwrap_or("Unknown error")}));
        self.omit_attempt(m, id)?;
        if !self.aborted.load(Ordering::Acquire) {
            tokio::select! {_ = abort.changed()=>(),_ = tokio::time::sleep(Duration::from_millis(delay))=>return Ok(true)}
        }
        self.end_retry(Some(&json!("Retry cancelled")));
        Ok(false)
    }
    pub(crate) fn omit_attempt(&self, m: &Value, id: &str) -> Result<()> {
        let edits = {
            let mut t = self.transcript.lock().unwrap();
            let projection = t.build_session_projection();
            let calls = m["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| b["type"] == "toolCall")
                .map(|b| &b["id"])
                .collect::<Vec<_>>();
            let mut targets = vec![id.to_owned()];
            for e in projection
                .entries
                .iter()
                .skip_while(|e| e.source_entry["id"] != id)
                .skip(1)
            {
                if e.messages.iter().any(|m| m["role"] == "assistant") {
                    break;
                }
                if e.messages
                    .iter()
                    .any(|m| m["role"] == "toolResult" && calls.contains(&&m["toolCallId"]))
                    && let Some(s) = e.source_entry["id"].as_str()
                {
                    targets.push(s.into());
                }
            }
            let mut edits = vec![];
            for id in targets {
                let edit = t.append_context_edit(&id, Value::Null).map_err(err)?;
                edits.extend(t.entry(&edit).cloned());
            }
            edits
        };
        for entry in edits {
            self.emit(json!({"type":"entry_appended","entry":entry}));
        }
        self.agent
            .set_messages(self.read_transcript(|t| t.build_session_context().messages));
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn retry_classification_matches_pi() {
    let cases = felan_json::parse(include_str!("../tests/retry.json")).unwrap();
    for case in cases.as_array().unwrap() {
        assert_eq!(
            retryable(&case["message"]),
            case["retry"].as_bool().unwrap(),
            "{case}"
        );
    }
}
