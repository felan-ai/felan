use crate::{array, prompts::*, text, units};
use serde::Serialize;
use serde_json::Value;
use std::{borrow::Cow, collections::HashSet};

#[derive(Default)]
pub(crate) struct FileOps<'a> {
    read: HashSet<&'a str>,
    modified: HashSet<&'a str>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileLists {
    pub read_files: Vec<String>,
    pub modified_files: Vec<String>,
}

impl<'a> FileOps<'a> {
    pub fn inherit(&mut self, entry: &'a Value) {
        if entry["fromHook"] == true {
            return;
        }
        let details = &entry["details"];
        self.read.extend(
            array(&details["readFiles"])
                .iter()
                .filter_map(Value::as_str),
        );
        self.modified.extend(
            array(&details["modifiedFiles"])
                .iter()
                .filter_map(Value::as_str),
        );
    }
    pub fn record(&mut self, message: &'a Value) {
        let calls = match text(message, "role") {
            "assistant" => array(&message["content"]),
            "toolResult" => array(&message["nestedCalls"]["calls"]),
            _ => return,
        };
        for call in calls {
            if message["role"] == "assistant" && call["type"] != "toolCall" {
                continue;
            }
            let Some(path) = call["arguments"]["path"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            match text(call, "name") {
                "read" => {
                    self.read.insert(path);
                }
                "edit" | "write" => {
                    self.modified.insert(path);
                }
                _ => {}
            }
        }
    }
    pub fn lists(self) -> FileLists {
        fn sorted<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
            let mut out: Vec<String> = paths.map(str::to_owned).collect();
            out.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out
        }
        FileLists {
            read_files: sorted(self.read.difference(&self.modified).copied()),
            modified_files: sorted(self.modified.into_iter()),
        }
    }
}

impl FileLists {
    pub(crate) fn append_to(&self, summary: &mut String) {
        for (tag, files) in [
            ("read-files", &self.read_files),
            ("modified-files", &self.modified_files),
        ] {
            if !files.is_empty() {
                summary.push_str(&format!("\n\n<{tag}>\n{}\n</{tag}>", files.join("\n")));
            }
        }
    }
}

pub(crate) fn content_text<'a>(content: &'a Value, separator: &str) -> Cow<'a, str> {
    if let Some(s) = content.as_str() {
        return Cow::Borrowed(s);
    }
    let mut parts = array(content)
        .iter()
        .filter(|b| b["type"] == "text")
        .map(|b| text(b, "text"));
    let first = parts.next().unwrap_or_default();
    let Some(second) = parts.next() else {
        return Cow::Borrowed(first);
    };
    let mut result = String::from(first);
    for s in std::iter::once(second).chain(parts) {
        result.push_str(separator);
        result.push_str(s);
    }
    Cow::Owned(result)
}

fn bash(m: &Value) -> String {
    let mut result = format!("Ran `{}`\n", text(m, "command"));
    let output = text(m, "output");
    if output.is_empty() {
        result.push_str("(no output)")
    } else {
        result.push_str(&format!("```\n{output}\n```"))
    }
    if m["cancelled"] == true {
        result.push_str("\n\n(command cancelled)")
    } else if let Some(code) = m["exitCode"].as_i64().filter(|n| *n != 0) {
        result.push_str(&format!("\n\nCommand exited with code {code}"))
    }
    if m["truncated"] == true {
        result.push_str("\n\n[Output truncated");
        let path = text(m, "fullOutputPath");
        let error = text(m, "fullOutputError");
        if !path.is_empty() {
            result.push_str(&format!(". Full output: {path}"))
        } else if !error.is_empty() {
            result.push_str(&format!(". Could not save the full output: {error}"))
        }
        result.push(']');
    }
    result
}

pub(crate) fn serialize_conversation<'a>(messages: impl IntoIterator<Item = &'a Value>) -> String {
    let mut parts = Vec::new();
    for m in messages {
        let c = &m["content"];
        match text(m, "role") {
            "custom" | "user" => {
                let s = content_text(c, "");
                if !s.is_empty() {
                    parts.push(format!("[User]: {s}"))
                }
            }
            "assistant" => {
                if array(c).iter().any(|b| b["type"] == "text") {
                    parts.push(format!("[Assistant]: {}", content_text(c, "\n")))
                }
                let calls: Vec<_> = array(c)
                    .iter()
                    .filter(|b| b["type"] == "toolCall")
                    .map(|call| {
                        let args = call["arguments"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .map(|(k, v)| format!("{k}={}", felan_json::to_string(v)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("{}({args})", text(call, "name"))
                    })
                    .collect();
                if !calls.is_empty() {
                    parts.push(format!("[Assistant tool calls]: {}", calls.join("; ")))
                }
            }
            "toolResult" => {
                let s = content_text(c, "");
                let n = units(&s);
                if n > 2000 {
                    let mut count = 0;
                    let head = s
                        .char_indices()
                        .find(|(_, ch)| {
                            count += ch.len_utf16();
                            count > 2000
                        })
                        .map_or(s.len(), |(i, _)| i);
                    parts.push(format!(
                        "[Tool result]: {}\n\n[... {} more characters truncated]",
                        &s[..head],
                        n - 2000
                    ))
                } else if n > 0 {
                    parts.push(format!("[Tool result]: {s}"))
                }
            }
            "bashExecution" if m["excludeFromContext"] != true => {
                parts.push(format!("[User]: {}", bash(m)))
            }
            "branchSummary" => parts.push(format!(
                "[User]: {BRANCH_SUMMARY_PREFIX}{}{BRANCH_SUMMARY_SUFFIX}",
                text(m, "summary")
            )),
            "compactionSummary" => parts.push(format!(
                "[User]: {COMPACTION_SUMMARY_PREFIX}{}{COMPACTION_SUMMARY_SUFFIX}",
                text(m, "summary")
            )),
            _ => {}
        }
    }
    parts.join("\n\n")
}
