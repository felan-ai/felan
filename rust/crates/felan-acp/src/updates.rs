use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::rpc::{RpcError, items, js_trim, text};

#[derive(Default)]
pub(crate) struct Updates {
    messages: HashSet<String>,
    streams: IndexMap<String, Stream>,
    tools: HashMap<String, Value>,
    ids: HashMap<String, String>,
    used: HashSet<String>,
    revision: Option<u64>,
}

struct Stream {
    message: String,
    kind: &'static str,
    text: String,
}

impl Updates {
    pub(crate) fn tool_id(&mut self, id: &str) -> Result<&str, RpcError> {
        if !self.ids.contains_key(id) {
            if self.used.len() >= 100_000 {
                return Err(RpcError::internal(
                    "Session contains too many tool calls",
                    Some(json!({"maxToolCalls": 100000})),
                ));
            }
            let mut wire =
                if !id.is_empty() && id.len() <= 512 && !id.bytes().any(|b| b <= 31 || b == 127) {
                    id.to_owned()
                } else {
                    tool_hash(id)
                };
            let mut sequence = 1;
            while self.used.contains(&wire) {
                wire = tool_hash(&format!("{id}\0{sequence}"));
                sequence += 1;
            }
            self.used.insert(wire.clone());
            self.ids.insert(id.into(), wire);
        }
        Ok(&self.ids[id])
    }

    pub(crate) fn observe(
        &mut self,
        snapshot: &Value,
        cwd: &str,
        send: &mut impl FnMut(Value),
    ) -> Result<(), RpcError> {
        let revision = snapshot["revision"].as_u64();
        let entries = items(&snapshot["history"]["entries"]);
        if self.revision != revision {
            for message in entries {
                self.message(message, cwd, send)?;
            }
        }
        for stream in items(&snapshot["activeStreams"]) {
            let message = text(&stream["message"]);
            if self.messages.contains(message) {
                continue;
            }
            let next = text(&stream["text"]);
            let kind = if stream["kind"] == "assistant" {
                "agent_message_chunk"
            } else {
                "agent_thought_chunk"
            };
            let id = text(&stream["id"]);
            if let Some(previous) = self.streams.get_mut(id) {
                if let Some(delta) = next.strip_prefix(&previous.text) {
                    chunks(kind, delta, send);
                    previous.text.push_str(delta);
                }
            } else {
                chunks(kind, next, send);
                self.streams.insert(
                    id.into(),
                    Stream {
                        message: message.into(),
                        kind,
                        text: next.into(),
                    },
                );
            }
        }
        if self.revision == revision {
            return Ok(());
        }
        for tool in items(&snapshot["tools"]) {
            let id = text(&tool["id"]);
            if self.tools.get(id) == Some(tool) {
                continue;
            }
            self.tools.insert(id.into(), tool.clone());
            let args = entries
                .iter()
                .flat_map(|message| items(&message["content"]))
                .find(|part| part["type"] == "tool_call" && part["id"] == id)
                .map(|part| &part["arguments"]);
            let empty = json!({});
            let mut update = tool_update(
                "tool_call_update",
                cwd,
                self.tool_id(id)?,
                text(&tool["name"]),
                args.unwrap_or(&empty),
                match text(&tool["state"]) {
                    "running" => "in_progress",
                    "completed" => "completed",
                    _ => "failed",
                },
            );
            let output = text(&tool["output"]);
            if !output.is_empty() {
                update["content"] = tool_content(output);
            }
            send(update);
        }
        self.revision = revision;
        Ok(())
    }

    pub(crate) fn message(
        &mut self,
        message: &Value,
        cwd: &str,
        send: &mut impl FnMut(Value),
    ) -> Result<(), RpcError> {
        let id = text(&message["id"]);
        if self.messages.contains(id) {
            return Ok(());
        }
        self.messages.insert(id.into());
        let assistant = message["role"] == "assistant";
        let user = message["role"] == "user";
        let mut previous = [String::new(), String::new()];
        self.streams.retain(|_, stream| {
            if stream.message != id {
                return true;
            }
            let prefix = &mut previous[usize::from(stream.kind == "agent_thought_chunk")];
            if prefix.is_empty() {
                *prefix = std::mem::take(&mut stream.text);
            } else {
                prefix.push_str(&stream.text);
            }
            false
        });
        let mut streamed = [previous[0].as_str(), previous[1].as_str()];
        for part in items(&message["content"]) {
            match text(&part["type"]) {
                kind @ ("text" | "thinking") if assistant => {
                    let thinking = usize::from(kind == "thinking");
                    let content = text(&part["text"]);
                    let prefix = &mut streamed[thinking];
                    let count = prefix.len().min(content.len());
                    let tail = match (prefix.get(..count), content.get(..count)) {
                        (Some(a), Some(b)) if a == b => {
                            *prefix = &prefix[count..];
                            &content[count..]
                        }
                        _ => content,
                    };
                    chunks(
                        ["agent_message_chunk", "agent_thought_chunk"][thinking],
                        tail,
                        send,
                    );
                }
                "text" if user => chunks("user_message_chunk", text(&part["text"]), send),
                "resource_link" if user => {
                    let mut content = part.clone();
                    if content["name"].is_null() {
                        content["name"] = part["uri"].clone();
                    }
                    send(json!({"sessionUpdate": "user_message_chunk", "content": content}));
                }
                "tool_call" => send(tool_update(
                    "tool_call",
                    cwd,
                    self.tool_id(text(&part["id"]))?,
                    text(&part["name"]),
                    &part["arguments"],
                    "pending",
                )),
                "tool_result" => send(
                    json!({"sessionUpdate": "tool_call_update", "toolCallId": self.tool_id(text(&part["id"]))?, "status": if part["isError"] == true { "failed" } else { "completed" }, "content": tool_content(text(&part["text"]))}),
                ),
                _ => {}
            }
        }
        Ok(())
    }
}

pub(crate) fn chunks(kind: &str, text: &str, send: &mut impl FnMut(Value)) {
    let mut start = 0;
    let mut units = 0;
    for (offset, point) in text.char_indices() {
        units += point.len_utf16();
        if units >= 16_000 {
            let end = offset + point.len_utf8();
            send(text_update(kind, &text[start..end]));
            start = end;
            units = 0;
        }
    }
    if start < text.len() {
        send(text_update(kind, &text[start..]));
    }
}

pub(crate) fn text_update(kind: &str, text: &str) -> Value {
    json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}})
}

pub(crate) fn tool_content(text: &str) -> Value {
    json!([{"type": "content", "content": {"type": "text", "text": text}}])
}

fn tool_hash(value: &str) -> String {
    let hash = Sha256::digest(value.as_bytes());
    format!(
        "tool-{}",
        hash[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

fn tool_update(update: &str, cwd: &str, id: &str, name: &str, args: &Value, status: &str) -> Value {
    let safe_name = truncate(name, 1024);
    let normalized = safe_name.to_lowercase();
    let contains = |patterns: &[&str]| patterns.iter().any(|pattern| normalized.contains(pattern));
    let (kind, verb, keys) =
        if matches!(normalized.as_str(), "read" | "ls") || normalized.contains("read_file") {
            ("read", "Read", &[][..])
        } else if normalized == "rm" || normalized.contains("delete") {
            ("delete", "Delete", &[][..])
        } else if contains(&["move", "rename"]) {
            ("move", "Move", &[][..])
        } else if matches!(normalized.as_str(), "edit" | "write") || normalized.contains("patch") {
            ("edit", "Edit", &[][..])
        } else if contains(&["grep", "find", "search"]) {
            ("search", "Search", &["pattern", "query"][..])
        } else if contains(&["bash", "process", "terminal", "exec"]) {
            ("execute", "Run", &["command", "cmd"][..])
        } else if contains(&["fetch", "browser", "web"]) {
            ("fetch", "Fetch", &["url", "uri"][..])
        } else if contains(&["think", "reason"]) {
            ("think", "Reason", &[][..])
        } else if normalized.contains("mode") {
            ("switch_mode", "", &[][..])
        } else {
            ("other", "", &[][..])
        };
    let paths = path_values(&normalized, args);
    let mut locations = Vec::new();
    let mut seen = HashSet::new();
    let line = args["line"]
        .as_f64()
        .or_else(|| args["offset"].as_f64())
        .filter(|n| n.fract() == 0. && *n > 0. && *n <= 9_007_199_254_740_991.);
    for path in &paths {
        if locations.len() >= 8 {
            break;
        }
        if path.len() > 4096
            || path.contains('\0')
            || path.contains("://")
            || path.contains(['*', '?', '{', '}', '[', ']'])
        {
            continue;
        }
        let path = resolve(cwd, path);
        if path.len() <= 4096 && seen.insert(path.clone()) {
            locations.push(if let Some(line) = line {
                json!({"path": path, "line": line})
            } else {
                json!({"path": path})
            });
        }
    }
    let subject = if keys.is_empty() {
        locations
            .first()
            .and_then(|location| location["path"].as_str())
    } else {
        first_string(args, keys)
    };
    let title_case = title_case(&safe_name);
    let title = subject
        .map(|subject| sanitize_title(&truncate(subject, 2048)))
        .filter(|s| !s.is_empty())
        .map_or_else(
            || title_case.clone(),
            |subject| {
                format!(
                    "{} {subject}",
                    if verb.is_empty() { &title_case } else { verb }
                )
            },
        );
    let mut value = json!({"sessionUpdate": update, "toolCallId": id, "title": truncate(&title, 512), "kind": kind});
    if !locations.is_empty() {
        value["locations"] = json!(locations);
    }
    let sensitive = paths
        .iter()
        .any(|p| p.len() <= 4096 && !p.contains('\0') && sensitive_path(&resolve(cwd, p)));
    let mut raw = bound_value(args, 0, "", &mut 65_536, sensitive);
    felan_json::order_keys(&mut raw);
    let encoded = felan_json::to_string(&raw);
    value["rawInput"] = if encoded.len() <= 65_536 {
        raw
    } else {
        json!({"_felanTruncated": true, "preview": truncate(&encoded, 32_768)})
    };
    value["status"] = status.into();
    value
}

fn first_string<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|key| args[*key].as_str())
        .find(|s| !js_trim(s).is_empty())
}

const PATH_FIELDS: &[&str] = &["path", "file_path", "source", "destination", "target"];
fn path_values<'a>(name: &str, args: &'a Value) -> Vec<&'a str> {
    let mut paths: Vec<_> = PATH_FIELDS
        .iter()
        .filter_map(|key| args[*key].as_str())
        .chain(items(&args["paths"]).iter().filter_map(Value::as_str))
        .collect();
    if name.contains("patch")
        && let Some(patch) = first_string(args, &["input", "patch", "patchText"])
    {
        for line in patch.lines() {
            for prefix in [
                "*** Add File: ",
                "*** Delete File: ",
                "*** Update File: ",
                "*** Move to: ",
            ] {
                if let Some(path) = line.strip_prefix(prefix) {
                    paths.push(path);
                    break;
                }
            }
        }
    }
    paths
}

pub(crate) fn resolve(cwd: &str, path: &str) -> String {
    let mut result = PathBuf::new();
    for component in Path::new(cwd).join(path).components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other),
        }
    }
    result.to_string_lossy().into_owned()
}

fn title_case(name: &str) -> String {
    let name = name.replace(['_', '-'], " ");
    let mut chars = js_trim(&name).chars();
    chars
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_else(|| "Tool".into())
}

fn bound_value(
    value: &Value,
    depth: usize,
    key: &str,
    remaining: &mut usize,
    sensitive_path: bool,
) -> Value {
    if sensitive_key(key) {
        return json!("[redacted]");
    }
    if depth == 1
        && sensitive_path
        && !PATH_FIELDS.contains(&key)
        && !matches!(key, "line" | "offset" | "paths")
    {
        return json!("[redacted sensitive file content]");
    }
    match value {
        Value::String(value) => {
            let value = truncate(&redact(value), (*remaining).min(20 * 1024)).into_owned();
            *remaining -= value.len();
            Value::String(value)
        }
        Value::Array(_) | Value::Object(_) if depth >= 8 => json!("[maximum depth reached]"),
        Value::Array(items) => {
            let mut result: Vec<_> = items
                .iter()
                .take(100)
                .map(|item| {
                    if *remaining == 0 {
                        json!("[truncated]")
                    } else {
                        bound_value(item, depth + 1, "", remaining, sensitive_path)
                    }
                })
                .collect();
            if items.len() > 100 {
                result.push(json!(format!("[{} items omitted]", items.len() - 100)));
            }
            Value::Array(result)
        }
        Value::Object(map) => {
            let mut result = Map::new();
            for (key, entry) in map.iter().take(100) {
                if *remaining == 0 {
                    result.insert("_felanTruncated".into(), true.into());
                    break;
                }
                result.insert(
                    truncate(key, 512).into_owned(),
                    bound_value(entry, depth + 1, key, remaining, sensitive_path),
                );
            }
            if map.len() > 100 {
                result.insert("_felanOmittedFields".into(), true.into());
            }
            Value::Object(result)
        }
        value => value.clone(),
    }
}

fn sensitive_key(key: &str) -> bool {
    let normalized = key.to_ascii_lowercase();
    let name: String = normalized
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    matches!(
        name.as_str(),
        "authorization" | "cookie" | "password" | "token"
    ) || ["apikey", "cookie", "password", "token"]
        .iter()
        .any(|s| name.ends_with(s))
        || name.contains("secret")
        || name.contains("privatekey")
}

fn sensitive_path(path: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[/\\])(?:\.aws|\.docker|\.git-credentials|\.netrc|\.npmrc|\.pypirc|\.ssh|\.env|auth|credentials?|id_(?:dsa|ecdsa|ed25519|rsa)|secrets?|[^/\\]+\.(?:key|pem))(?:[./\\]|$)").expect("Valid sensitive path pattern")
    });
    PATTERN.is_match(path)
}

fn truncate(value: &str, limit: usize) -> Cow<'_, str> {
    if value.len() <= limit {
        return Cow::Borrowed(value);
    }
    let marker = "\n… [truncated]";
    let marker = if marker.len() < limit { marker } else { "" };
    let end = value.floor_char_boundary(limit - marker.len());
    let prefix = value[..end]
        .strip_suffix('\u{fffd}')
        .unwrap_or(&value[..end]);
    Cow::Owned(format!("{prefix}{marker}"))
}

pub(crate) fn sanitize_error(value: &str) -> String {
    let redacted = redact(&truncate(value, 65_536));
    let result = truncate(&redacted, 4096)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if result.is_empty() {
        "Operation failed".into()
    } else {
        result
    }
}

fn sanitize_title(value: &str) -> String {
    redact(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn redact(value: &str) -> String {
    static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
        (r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*?-----END [^-]*PRIVATE KEY-----", "[REDACTED_PRIVATE_KEY]"),
        (r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*$", "[REDACTED_PRIVATE_KEY]"),
        (r"(?-u:\b)(?:sk-[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{12,})(?-u:\b)", "[REDACTED_TOKEN]"),
        (r"(?-u:\b)AKIA[A-Z0-9]{16}(?-u:\b)", "[REDACTED_ACCESS_KEY]"),
        (r"(?i)(Bearer\s+)[A-Za-z0-9._~+/=-]+", "${1}[REDACTED_TOKEN]"),
        (r"(?i)(Basic\s+)[A-Za-z0-9+/=]+", "${1}[REDACTED_CREDENTIAL]"),
        (r"(?i)((?:Set-)?Cookie\s*:)[^\r\n]*", "${1} [REDACTED_COOKIE]"),
        (r"(?i)(_authToken\s*=\s*)[^\s]+", "${1}[REDACTED_TOKEN]"),
        (r"(?i)(\b[A-Z0-9_]{0,128}(?:API_KEY|SECRET_ACCESS_KEY|ACCESS_TOKEN|REFRESH_TOKEN|SESSION_TOKEN|PASSWORD|CLIENT_SECRET)\s*=\s*)[^\s]+", "${1}[REDACTED_SECRET]"),
        (r#"(?i)(["']?(?:api[_-]?key|access[_-]?token|refresh[_-]?token|password|secret|authorization)["']?\s*[:=]\s*["']?)[^"'\s,}]+"#, "${1}[REDACTED_SECRET]"),
        (r"(?i)((?:--)?(?:api[-_]?key|access[-_]?token|refresh[-_]?token|password|secret|authorization)\s+)[^\s]+", "${1}[REDACTED_SECRET]"),
        (r"(?i)([?&](?:code|state|token|access_token|refresh_token|client_secret)=)[^&#\s]*", "${1}[REDACTED_SECRET]"),
        (r"[\x00-\x08\x0b-\x1f\x7f]", ""),
    ].into_iter().map(|(pattern, replacement)| (Regex::new(pattern).expect("Valid redaction pattern"), replacement)).collect()
    });
    static HTTP_URL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)https?://[^\s)]+").expect("Valid URL pattern"));
    let mut redacted = Cow::Borrowed(value);
    for (pattern, replacement) in &*RULES {
        if let Cow::Owned(result) = pattern.replace_all(&redacted, *replacement) {
            redacted = Cow::Owned(result);
        }
    }
    HTTP_URL
        .replace_all(&redacted, |capture: &regex::Captures<'_>| {
            let Ok(mut url) = Url::parse(&capture[0]) else {
                return "[redacted URL]".into();
            };
            if !url.username().is_empty() {
                let _ = url.set_username("[redacted]");
            }
            if url.password().is_some_and(|p| !p.is_empty()) {
                let _ = url.set_password(Some("[redacted]"));
            }
            url.set_query(None);
            url.set_fragment(None);
            String::from(url)
        })
        .into_owned()
}
