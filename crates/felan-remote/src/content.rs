use crate::{Error, Result, commands::copy_optional};
use felan_json::write_string;
use felan_protocol::{publication_limits as limits, wire};
use regex::Regex;
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock};
static MASK: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
    (r"(?i)\bBearer\s+[^\s,;]+","Bearer [redacted]"),
    (r"(?i)\b([a-z][a-z0-9+.\-]*://)[^\s/?#@:]+:[^\s/?#@]*@","${1}[redacted]@"),
    (r"(?i)([?&](?:code|state|token|access_token|refresh_token|client_secret|key|api[_-]?key)=)[^&#\s]*","${1}[redacted]"),
    (r#"(?i)(["']?\b[\w-]*(?:api[_-]?key|token|secret|password|authorization|credential)[\w-]*["']?\s*[:=]\s*)("[^"]*"|'[^']*'|[^\s,;}&]+)"#,"${1}[redacted]"),
    (r"(?-u:\b)(?:(?:fln_pat_|bzy_team_)[A-Za-z0-9_-]+|(?:(?:sk|pk|rk)-|gh[pousr]_|github_pat_|xox[abpr]-|AKIA|dtn_)[A-Za-z0-9_-]{8,}|AIza[0-9A-Za-z_-]{20,}|eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+)","[redacted]")].into_iter().map(|(r,s)|(Regex::new(r).unwrap(),s)).collect()
});
pub fn redact(s: &str) -> String {
    let mut result = s.to_owned();
    for (r, mask) in MASK.iter() {
        if let std::borrow::Cow::Owned(next) = r.replace_all(&result, *mask) {
            result = next;
        }
    }
    result
}
fn bound(s: &str, bytes: usize) -> &str {
    &s[..s.floor_char_boundary(s.len().min(bytes))]
}
macro_rules! schema {
    ($file:literal) => {
        LazyLock::new(|| {
            felan_json::parse(include_str!(concat!(
                "../../../contract/protocol-v1/schema/",
                $file,
                ".json"
            )))
            .unwrap()
        })
    };
}
static CHANGE: LazyLock<Value> = schema!("KnownSessionChangeSchema");
static SESSION: LazyLock<Value> = schema!("PublishedSessionSchema");
static DETAIL: LazyLock<Value> = schema!("PublishedTaskDetailSchema");
fn matches(schema: &Value, v: &Value) -> bool {
    schema.get("const").is_none_or(|c| c == v)
        && schema["enum"].as_array().is_none_or(|a| a.contains(v))
        && schema["required"].as_array().is_none_or(|a| {
            a.iter()
                .all(|k| k.as_str().is_some_and(|k| v.get(k).is_some()))
        })
        && match schema["type"].as_str() {
            Some("object") => {
                v.is_object()
                    && schema["properties"].as_object().is_none_or(|o| {
                        o.iter()
                            .all(|(k, f)| v.get(k).is_none_or(|val| matches(f, val)))
                    })
            }
            Some("array") => v.is_array(),
            Some("string") => v.is_string(),
            Some("integer" | "number") => v.is_number(),
            Some("boolean") => v.is_boolean(),
            _ => true,
        }
}
fn branch<'a>(s: &'a Value, v: &Value) -> &'a Value {
    s["anyOf"]
        .as_array()
        .and_then(|a| a.iter().find(|f| matches(f, v)))
        .unwrap_or(s)
}
fn child_schema<'a>(schema: &'a Value, key: &str) -> &'a Value {
    schema["properties"]
        .get(key)
        .or_else(|| {
            schema["patternProperties"]
                .as_object()?
                .iter()
                .find_map(|(pattern, value)| {
                    Regex::new(pattern).ok()?.is_match(key).then_some(value)
                })
        })
        .or_else(|| {
            schema["additionalProperties"]
                .is_object()
                .then_some(&schema["additionalProperties"])
        })
        .unwrap_or(schema)
}
fn sanitize(schema: &Value, v: &Value, key: &str, free: bool) -> Value {
    let s = branch(schema, v);
    let free = free || s["x-jsonValue"] == true;
    match v {
        Value::String(raw) => {
            let text = raw.replace('\0', "\u{fffd}");
            let identity = matches!(
                key,
                "id" | "entryId"
                    | "parentEntryId"
                    | "session"
                    | "root"
                    | "parent"
                    | "message"
                    | "turnId"
                    | "toolCallId"
                    | "optionId"
                    | "choices"
                    | "responder"
                    | "attachment"
                    | "user"
                    | "command"
                    | "source"
                    | "actionId"
                    | "dependency"
            );
            let clean = if !free
                && (s.get("const").is_some()
                    || s.get("enum").is_some()
                    || identity && s["x-maxBytes"] == 128)
            {
                text
            } else {
                let lower = key.to_ascii_lowercase();
                if [
                    "apikey",
                    "api_key",
                    "api-key",
                    "token",
                    "secret",
                    "password",
                    "authorization",
                    "credential",
                ]
                .iter()
                .any(|k| lower.contains(k))
                {
                    "[redacted]".into()
                } else {
                    redact(&text)
                }
            };
            let prefix = bound(
                &clean,
                s["x-maxBytes"].as_u64().unwrap_or(u64::MAX) as usize,
            );
            json!(if let Some(max) = s["maxLength"].as_u64() {
                prefix
                    .chars()
                    .scan(0, |n, ch| {
                        *n += ch.len_utf16();
                        (*n <= max as usize).then_some(ch)
                    })
                    .collect()
            } else {
                prefix.to_owned()
            })
        }
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|v| sanitize(s.get("items").unwrap_or(s), v, key, free))
                .collect(),
        ),
        Value::Object(o) => {
            if v["type"] == "image" && v["data"].is_string() {
                return json!({"type":"text","text":"[image omitted]"});
            }
            Value::Object(
                o.iter()
                    .map(|(k, v)| {
                        (
                            k.replace('\0', "\u{fffd}"),
                            sanitize(child_schema(s, k), v, k, free),
                        )
                    })
                    .collect(),
            )
        }
        other => other.clone(),
    }
}
fn encoded_len(s: &str, scratch: &mut String) -> usize {
    scratch.clear();
    write_string(scratch, s);
    scratch.len()
}

fn text_leaves<'a>(
    schema: &Value,
    value: &'a mut Value,
    free: bool,
    out: &mut Vec<(&'a mut String, usize)>,
) {
    let node = branch(schema, value);
    let free = free || node["x-jsonValue"] == true;
    let mut visit = |field, child: &'a mut Value| {
        let selected = branch(field, child);
        if let Value::String(s) = child {
            if free
                || (selected.get("const").is_none()
                    && selected.get("enum").is_none()
                    && selected.get("x-maxBytes").is_none())
            {
                out.push((
                    s,
                    if free {
                        0
                    } else {
                        selected["minLength"].as_u64().unwrap_or(0) as usize
                    },
                ));
            }
        } else {
            text_leaves(field, child, free, out);
        }
    };
    match value {
        Value::Array(values) => values
            .iter_mut()
            .for_each(|child| visit(node.get("items").unwrap_or(node), child)),
        Value::Object(values) => values
            .iter_mut()
            .for_each(|(key, child)| visit(child_schema(node, key), child)),
        _ => {}
    }
}

fn fit(change: &mut Value) -> Result<()> {
    let mut bytes = felan_json::to_string(change).len();
    if bytes <= limits::CHANGE_BYTES {
        return Ok(());
    }
    felan_json::order_keys(change);
    let mut leaves = Vec::new();
    text_leaves(&CHANGE, change, false, &mut leaves);
    let mut scratch = String::new();
    let mut leaves: Vec<_> = leaves
        .into_iter()
        .map(|(s, min)| {
            let size = encoded_len(s, &mut scratch);
            (s, min, size)
        })
        .collect();
    leaves.sort_by_key(|(_, _, bytes)| std::cmp::Reverse(*bytes));
    for (s, min, size) in leaves {
        let minimum = s.char_indices().nth(min).map_or(s.len(), |(i, _)| i);
        let budget = encoded_len(&s[..minimum], &mut scratch)
            .max(size.saturating_sub(bytes - limits::CHANGE_BYTES));
        let (mut low, mut high) = (minimum, s.len());
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            if encoded_len(&s[..s.floor_char_boundary(middle)], &mut scratch) <= budget {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        s.truncate(s.floor_char_boundary(low));
        bytes -= size - encoded_len(s, &mut scratch);
        if bytes <= limits::CHANGE_BYTES {
            return Ok(());
        }
    }
    Err(Error::msg(
        "Published change has too much non-text structure to fit the publication limit.",
    ))
}
pub fn publishable_change(change: &Value) -> Result<Option<Value>> {
    if !felan_protocol::is_published_change_type(change["type"].as_str().unwrap_or_default()) {
        return Ok(None);
    }
    let mut c = sanitize(&CHANGE, change, "", false);
    if c["type"] == "tool.updated"
        && let Some(output) = c["tool"]["output"].as_str()
        && let Some((cut, _)) = output.char_indices().nth(4096)
    {
        c["tool"]["output"] = json!(&output[..cut]);
        c["tool"]["truncated"] = json!(true);
    }
    fit(&mut c)?;
    let mut e = published_event(
        "00000000-0000-0000-0000-000000000000",
        &json!({"seq":1,"rev":1,"occurredAt":0,"change":c}),
    )?;
    Ok(Some(e["change"].take()))
}
pub fn published_event(id: &str, e: &Value) -> Result<Value> {
    let encoded = felan_json::to_string(&e["change"]);
    let change = if encoded.contains("\\u0000") {
        sanitize(&CHANGE, &e["change"], "", false)
    } else {
        e["change"].clone()
    };
    if felan_json::to_string(&change).len() > limits::CHANGE_BYTES {
        return Err(Error::msg("Published change exceeds its byte limit."));
    }
    Ok(wire::parse_published_event(
        &json!({"schemaVersion":1,"session":id,"seq":e["seq"],"rev":e["rev"],"occurredAt":e["occurredAt"],"change":change}),
    )?)
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn published_session(v: &Value) -> Result<Value> {
    let cwd = Path::new(text(&v["cwd"]));
    let mut r = json!({"schemaVersion":1,"session":v["session"]});
    copy_optional(&mut r, v, &["parent"]);
    r["directory"] = json!(bound(
        &redact(cwd.file_name().and_then(|s| s.to_str()).unwrap_or_default()),
        256
    ));
    r["shared"] = v["shared"].clone();
    r["title"] = json!(bound(&redact(text(&v["title"])), 1024));
    r["state"] = v["state"].clone();
    r["runState"] = v["run"]["state"].clone();
    copy_optional(&mut r, v, &["lastActivity"]);
    if let Some(skills) = v["skills"].as_array() {
        let home = v["home"].as_str().map(Path::new);
        r["skills"] = Value::Array(
            skills
                .iter()
                .take(256)
                .map(|s| published_skill(s, cwd, home))
                .collect(),
        );
    }
    if let Some(processes) = v["processes"].as_array() {
        let mut list = processes
            .iter()
            .filter(|p| p["session"] == v["session"])
            .collect::<Vec<_>>();
        list.sort_by_key(|p| std::cmp::Reverse((p["state"] == "running", p["startedAt"].as_i64())));
        r["processes"] = Value::Array(
            list.into_iter()
                .take(256)
                .map(|p| {
                    let mut row = json!({});
                    copy_optional(
                        &mut row,
                        p,
                        &["id", "command", "kind", "state", "startedAt", "exitCode"],
                    );
                    row
                })
                .collect(),
        );
    }
    if r["shared"] == true
        && let Some(tasks) = v["tasks"].as_array()
    {
        r["tasks"] = Value::Array(tasks.iter().take(256).map(task_summary).collect());
    }
    Ok(wire::parse_published_session(&sanitize(
        &SESSION, &r, "", false,
    ))?)
}
fn task_summary(t: &Value) -> Value {
    let mut task = json!({"id":t["id"],"title":t["title"],"status":t["status"],"blockedBy":t["blockedBy"].as_array().map(|a|&a[..a.len().min(32)])});
    if t["priority"].as_u64().is_some_and(|n| n <= 4) {
        task["priority"] = t["priority"].clone();
    }
    if t["ownerSessionId"].as_str().is_some_and(|s| !s.is_empty()) {
        task["ownerSessionId"] = t["ownerSessionId"].clone();
    }
    for k in ["createdAt", "updatedAt", "claimedAt", "completedAt"] {
        if t[k].is_string()
            && let Some(ts) = crate::platform::timestamp(&t[k])
        {
            task[k] = json!(ts);
        }
    }
    task
}
pub fn published_task_details(tasks: &Value) -> Result<Vec<Value>> {
    tasks
        .as_array()
        .ok_or_else(|| Error::msg("Invalid tasks."))?
        .iter()
        .take(256)
        .map(|t| {
            let mut r = json!({"id":t["id"]});
            for k in [
                "description",
                "acceptanceCriteria",
                "notes",
                "result",
                "blockedReason",
            ] {
                if t[k].as_str().is_some_and(|s| !s.is_empty()) {
                    r[k] = t[k].clone();
                }
            }
            Ok(felan_protocol::parse_named(
                "PublishedTaskDetailSchema",
                &sanitize(&DETAIL, &r, "", false),
            )?)
        })
        .collect()
}
pub fn publication_batches(session: &Value, events: &[Value]) -> Result<Vec<Vec<Value>>> {
    for e in events {
        if e["session"] != session["session"]
            || felan_json::to_string(&e["change"]).len() > limits::CHANGE_BYTES
        {
            return Err(Error::msg("Invalid publication event."));
        }
    }
    let mut result = batches(json!({"p_session":session,"p_events":[]}), events, 500)?;
    if result.is_empty() {
        result.push(Vec::new());
    }
    Ok(result)
}
pub fn task_detail_batches(session: &str, tasks: &[Value]) -> Result<Vec<Vec<Value>>> {
    batches(json!({"p_session":session,"p_tasks":[]}), tasks, 256)
}
fn batches(base: Value, items: &[Value], count: usize) -> Result<Vec<Vec<Value>>> {
    let overhead = felan_json::to_string(&base).len();
    let mut size = overhead;
    let mut result = Vec::new();
    let mut batch = Vec::new();
    if overhead > limits::BATCH_BYTES {
        return Err(Error::msg(
            "Publication session exceeds the batch byte limit.",
        ));
    }
    for item in items {
        let n = felan_json::to_string(item).len();
        if overhead + n > limits::BATCH_BYTES {
            return Err(Error::msg("Publication event exceeds the byte limit."));
        }
        if size + n + usize::from(!batch.is_empty()) > limits::BATCH_BYTES || batch.len() == count {
            result.push(std::mem::take(&mut batch));
            size = overhead;
        }
        size += n + usize::from(!batch.is_empty());
        batch.push(item.clone());
    }
    if !batch.is_empty() {
        result.push(batch);
    }
    Ok(result)
}

fn published_skill(s: &Value, cwd: &Path, home: Option<&Path>) -> Value {
    let path = Path::new(text(&s["filePath"]));
    let relative = |base: &Path| {
        path.strip_prefix(base)
            .ok()
            .filter(|p| {
                p.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                    && p.components().count() > 0
            })
            .map(|p| p.to_string_lossy().replace('\\', "/"))
    };
    let public = relative(cwd)
        .or_else(|| home.and_then(relative).map(|p| format!("~/{p}")))
        .unwrap_or_else(|| {
            path.components()
                .rev()
                .take(2)
                .filter_map(|c| match c {
                    std::path::Component::Normal(s) => s.to_str(),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("/")
        });
    json!({"name":s["name"],"description":s["description"],"path":public,"scope":s["scope"]})
}
