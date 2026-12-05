use super::report::{s, tokens};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::LazyLock};

#[derive(Default)]
pub(super) struct History {
    pub messages: usize,
    pub other: usize,
    pub summary: usize,
    pub index: usize,
    pub schema: usize,
    pub recalls: usize,
}
impl History {
    pub fn memory(&self) -> usize {
        self.summary + self.index + self.schema + self.recalls
    }
    fn initial(&mut self, content: &Value) {
        let joined;
        let text = if let Some(s) = content.as_str() {
            s
        } else {
            joined = text_parts(content).collect::<Vec<_>>().join("\n");
            &joined
        };
        let section = |start: &str, end: &str| {
            text.split_once(start).map_or("", |(_, rest)| {
                rest.split_once(end).map_or(rest, |(v, _)| v)
            })
        };
        self.summary += tokens(section("Summary:\n", "\n\nIndex:\n"));
        self.index += tokens(section("Index:\n", "\n\nSchema:\n"));
        self.schema += text
            .split_once("Schema:\n")
            .map_or(0, |(_, rest)| tokens(rest));
    }
    fn message(&mut self, m: &Value, ids: &HashSet<&str>) {
        let content = &m["content"];
        match s(m, "role") {
            "system" => {}
            "user" | "custom" => self.messages += content_tokens(content),
            "assistant" => {
                for p in array(content) {
                    match s(p, "type") {
                        "text" if p["text"].is_string() => self.messages += tokens(s(p, "text")),
                        "thinking" if p["thinking"].is_string() => {
                            self.messages += tokens(s(p, "thinking"))
                        }
                        "toolCall" if is_call(p) => {
                            let n = tokens(&felan_json::to_string_pretty(
                                &json!({"name":p["name"],"arguments":p["arguments"]}),
                            ));
                            if ids.contains(s(p, "id")) {
                                self.recalls += n
                            } else {
                                self.messages += n
                            }
                        }
                        _ => self.other += tokens(&felan_json::to_string_pretty(p)),
                    }
                }
            }
            "toolResult" => {
                let n = content_tokens(content);
                if ids.contains(s(m, "toolCallId")) {
                    self.recalls += n
                } else {
                    self.messages += n
                }
            }
            "bashExecution" => {
                if m["excludeFromContext"] != true {
                    self.messages += tokens(&format!("{}\n{}", s(m, "command"), s(m, "output")))
                }
            }
            "branchSummary" | "compactionSummary" => self.other += tokens(s(m, "summary")),
            _ => self.other += tokens(&felan_json::to_string_pretty(m)),
        }
    }
    pub(super) fn project<'a>(
        messages: &[Value],
        entries: impl Iterator<Item = (&'a Value, &'a [Value])>,
    ) -> Self {
        let ids = messages
            .iter()
            .filter(|m| m["role"] == "assistant")
            .flat_map(|m| array(&m["content"]))
            .filter(|p| is_call(p) && memory_call(s(p, "name"), &p["arguments"]))
            .map(|p| s(p, "id"))
            .collect();
        let mut h = Self::default();
        for (src, messages) in entries {
            match s(src, "type") {
                "message" | "custom_message" => {
                    for m in messages {
                        if src["type"] == "custom_message"
                            && src["customType"] == "felan-memory-context"
                            && m["role"] == "custom"
                            && m["customType"] == src["customType"]
                        {
                            h.initial(&m["content"])
                        } else {
                            h.message(m, &ids)
                        }
                    }
                }
                "branch_summary" | "compaction" => h.other += tokens(s(src, "summary")),
                _ => {}
            }
        }
        h
    }
}
fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text_parts(v: &Value) -> impl Iterator<Item = &str> {
    array(v)
        .iter()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
}
fn content_tokens(v: &Value) -> usize {
    v.as_str()
        .map(tokens)
        .unwrap_or_else(|| text_parts(v).map(tokens).sum())
}
fn is_call(p: &Value) -> bool {
    p["type"] == "toolCall"
        && p["id"].is_string()
        && p["name"].is_string()
        && p.get("arguments").is_some()
}
fn memory_path(path: &str) -> bool {
    static PATH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:^|[\\/\t-\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff"'=])\.memory(?:[\\/]|$)|(?i:(?:^|[\\/])memory[\\/]v1[\\/]projects[\\/][a-f0-9]{64}[\\/]current(?:[\\/]|$))"#).unwrap()
    });
    PATH.is_match(path.strip_prefix('@').unwrap_or(path))
}
fn field<'a>(v: &'a Value, a: &str, b: &str) -> &'a str {
    v[a].as_str().or_else(|| v[b].as_str()).unwrap_or_default()
}
fn memory_call(name: &str, args: &Value) -> bool {
    let name = name.to_lowercase();
    if matches!(name.as_str(), "read" | "read_file" | "grep" | "find" | "ls") {
        return memory_path(field(args, "path", "file_path"));
    }
    if name != "bash" && !name.contains("exec_command") {
        return false;
    }
    let cmd = field(args, "cmd", "command");
    static NON_LITERAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"`|\$\(|\$\{|\$[A-Za-z_]|[<>]\(").unwrap());
    if !memory_path(cmd) || NON_LITERAL.is_match(cmd) {
        return false;
    }
    let mut read = false;
    for seg in cmd.split([';', '&', '|', '\n']) {
        let Some(name) = seg
            .split(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
            .find(|s| !s.is_empty())
        else {
            continue;
        };
        match name.to_ascii_lowercase().as_str() {
            "cat" | "find" | "grep" | "head" | "ls" | "rg" | "sed" | "stat" | "tail" | "wc" => {
                read = true
            }
            "cd" | "echo" | "printf" | "pwd" | "test" | "true" | "false" => {}
            _ => return false,
        }
    }
    read
}
