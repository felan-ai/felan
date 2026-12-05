use crate::{state::mutation, trim};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::LazyLock};

pub(crate) fn prefix(text: &str, limit: usize) -> (&str, bool) {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > limit {
            return (&text[..i], true);
        }
    }
    (text, false)
}
pub(crate) fn truncate(text: &str, limit: usize) -> String {
    let (s, cut) = prefix(text, limit);
    if cut { format!("{s}…") } else { s.into() }
}
pub(crate) fn content_text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.into();
    }
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn safe(s: &str, bytes: usize) -> String {
    static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"\r\n?", "\n"),
            (r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f\u202a-\u202e\u2066-\u2069]",""),
            (r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*?(?:-----END [^-]*PRIVATE KEY-----|$)","[REDACTED_PRIVATE_KEY]"),
            (r"(?-u:\b)(?:sk-[A-Za-z0-9_-]+|ghp_[A-Za-z0-9]+|github_pat_[A-Za-z0-9_]+|xox[baprs]-[A-Za-z0-9-]+)(?-u:\b)","[REDACTED_TOKEN]"),
            (r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]+","${1}[REDACTED_TOKEN]"),
            (r#"(?i)(["']?(?:api[_-]?key|access[_-]?token|refresh[_-]?token|password|secret|authorization)["']?\s*[:=]\s*["']?)[^"'\s,}]+"#,"${1}[REDACTED_SECRET]"),
        ]
        .into_iter()
        .map(|(pattern, replacement)| (Regex::new(pattern).unwrap(), replacement))
        .collect()
    });
    let mut text = prefix(s, 512.max(bytes * 8)).0.to_owned();
    for (r, t) in RULES.iter() {
        if let std::borrow::Cow::Owned(changed) = r.replace_all(&text, *t) {
            text = changed;
        }
    }
    let s = trim(&text);
    trim(&s[..s.floor_char_boundary(s.len().min(bytes))]).into()
}
fn exit_code(m: &Value) -> Option<f64> {
    if let Some(c) = m["details"]["exitCode"]
        .as_f64()
        .filter(|c| c.fract() == 0. && c.abs() <= 9007199254740991.)
    {
        return Some(c);
    }
    static CODE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)Exit(?: code)?:\s*([0-9]+)").unwrap());
    CODE.captures(&safe(&content_text(&m["content"]), 256))?[1]
        .parse()
        .ok()
}
pub(crate) fn snapshot(messages: impl IntoIterator<Item = Value>) -> Value {
    let mut convo = vec![];
    let mut activity = Vec::<Value>::new();
    let mut calls = HashMap::<String, usize>::new();
    for m in messages {
        match m["role"].as_str() {
            Some("toolResult") => {
                let Some(i) = m["toolCallId"]
                    .as_str()
                    .and_then(|id| calls.get(id))
                    .copied()
                else {
                    continue;
                };
                let code = exit_code(&m);
                let a = &mut activity[i];
                a["result"] = json!(if m["isError"] == true || code.is_some_and(|c| c != 0.) {
                    "failed"
                } else {
                    "ok"
                });
                if let Some(c) = code {
                    a["exit_code"] = json!(c)
                }
                if let Some(status) = m["details"]["task"]["status"].as_str() {
                    a["task_status"] = json!(safe(status, 48));
                }
            }
            Some(role @ ("user" | "assistant" | "summary")) => {
                let text = if role == "summary" {
                    safe(m["text"].as_str().unwrap_or(""), 1200)
                } else {
                    safe(&content_text(&m["content"]), 1200)
                };
                if !text.is_empty() {
                    convo.push(json!({"role":role,"text":text}));
                }
                if role != "assistant" {
                    continue;
                }
                for p in m["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["type"] == "toolCall")
                {
                    let name = safe(p["name"].as_str().unwrap_or(""), 80);
                    if name.is_empty() {
                        continue;
                    }
                    let input = [
                        "path",
                        "file_path",
                        "command",
                        "pattern",
                        "query",
                        "description",
                        "title",
                    ]
                    .iter()
                    .find_map(|k| p["arguments"][k].as_str())
                    .unwrap_or("");
                    if let Some(id) = p["id"].as_str() {
                        calls.insert(id.into(), activity.len());
                    }
                    activity.push(json!({"tool":name,"input":safe(input,160)}));
                }
            }
            _ => {}
        }
    }
    let mut remaining = 256 * 1024 - 44;
    let mut fit = |items: Vec<Value>, n| {
        let mut out = vec![];
        for v in items.into_iter().rev() {
            if out.len() >= n {
                break;
            }
            let size = felan_json::to_string(&v).len();
            if size <= remaining {
                remaining -= size;
                out.push(v);
            }
        }
        out.reverse();
        out
    };
    let convo = fit(convo, 24);
    let mut activity = fit(activity, 4096);
    let bytes =
        felan_json::to_string(&json!({"conversation":convo,"tool_activity":activity})).len();
    if bytes > 256 * 1024 {
        let mut size = bytes;
        let mut cut = 0;
        while size > 256 * 1024 && cut < activity.len() {
            size -= felan_json::to_string(&activity[cut]).len() + 1;
            cut += 1;
        }
        activity.drain(..cut);
    }
    let last = activity
        .iter()
        .rposition(|v| mutation(v["tool"].as_str().unwrap_or("")) && v["result"] == "ok");
    static VERIFY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)\b(build|test|type-check|typecheck|verify|lint|check)\b").unwrap()
    });
    let mut latest = HashMap::new();
    let mut ok = false;
    for v in &activity[last.map_or(0, |i| i + 1)..] {
        if v["tool"] == "bash"
            && let Some(s) = v["input"].as_str()
            && VERIFY.is_match(s)
        {
            latest.insert(s, v["result"].as_str());
            ok |= v["result"] == "ok";
        }
    }
    let failed = latest.values().any(|r| *r == Some("failed"));
    let tail = activity.len().saturating_sub(40);
    json!({"conversation":convo,"tool_activity":&activity[tail..],"verification_after_last_mutation":last.is_some()&&ok,"failed_verification":failed})
}
