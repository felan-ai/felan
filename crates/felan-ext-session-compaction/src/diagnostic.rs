use crate::summary::sanitize;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub(crate) const CUSTOM_TYPE: &str = "felan-session-compaction-fallback";
pub(crate) const WARNING: &str = "Felan compaction failed; native compaction will take over.";
pub(crate) fn redact(s: &str, bytes: usize) -> String {
    static PATTERNS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        let ws = r"\x09-\x0d \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
        [
            format!(r"(?i)(?-u:\b)Bearer[{ws}]+[^{ws},;]+"),
            format!(r"(?i)([?&](?:code|state|token|access_token|refresh_token|client_secret)=)[^&#{ws}]*"),
            format!(r"(?i)((?-u:\b)(?:api[_-]?key|secret|password|token)[{ws}]*[=:][{ws}]*)[^{ws},;]+"),
        ]
        .map(|p| Regex::new(&p).expect("fixed redaction pattern"))
    });
    let text = sanitize(s, bytes * 2);
    let text = PATTERNS[0].replace_all(&text, "Bearer [redacted]");
    let text = PATTERNS[1].replace_all(&text, "${1}[redacted]");
    sanitize(&PATTERNS[2].replace_all(&text, "${1}[redacted]"), bytes)
}
pub(crate) fn build(input: &Value) -> Value {
    let get = |key: &str| input[key].as_str().unwrap_or("");
    let mut out = json!({
        "customType": CUSTOM_TYPE, "schemaVersion": 1,
        "reason": input["reason"], "sessionId": redact(get("sessionId"),512),
        "trigger": input["trigger"], "willRetry": input["willRetry"],
        "requestedModel": redact(get("requestedModel"),512)
    });
    for key in [
        "attemptId",
        "selectedModel",
        "errorMessage",
        "stopReason",
        "detail",
    ] {
        let value = redact(get(key), if key == "errorMessage" { 1024 } else { 512 });
        if !value.is_empty() {
            out[key] = value.into();
        }
    }
    if let Some(p) = input.get("prune") {
        out["prune"] = match p["status"].as_str() {
            Some("ran") => {
                json!({"status":"ran","kept":p["kept"],"shortened":p["shortened"],"dropped":p["dropped"]})
            }
            Some("skipped") => {
                json!({"status":"skipped","reason":redact(p["reason"].as_str().unwrap_or(""),512)})
            }
            _ => json!({"status":"off"}),
        };
    }
    out
}
