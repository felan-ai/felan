use super::{PROMPT_BYTES, error, text};
use crate::registry::Registry;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use felan_extension::services::{
    Execution, ExecutionInput, ExecutionResult, ExecutionState, ExecutionUsage, Page, PageOptions,
    SessionErrorCode as Code, SessionRef, SessionResult,
};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

pub(super) fn validate(i: &ExecutionInput) -> SessionResult<()> {
    let identifier =
        |s: &str| !s.is_empty() && s.len() <= 512 && !s.bytes().any(|b| b <= 0x1f || b == 0x7f);
    if i.prompt.trim().is_empty()
        || i.prompt.len() > PROMPT_BYTES
        || i.description.trim().is_empty()
        || i.description.len() > 512
        || i.append_system_prompt
            .as_ref()
            .is_some_and(|s| s.len() > PROMPT_BYTES)
        || i.model
            .as_ref()
            .is_some_and(|m| !identifier(&m.provider) || !identifier(&m.id))
        || i.thinking.as_ref().is_some_and(|s| {
            !matches!(
                s.as_str(),
                "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            )
        })
        || i.label
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 256)
        || i.excluded_tools
            .as_ref()
            .is_some_and(|t| t.len() > 256 || t.iter().any(|s| !identifier(s)))
        || i.max_turns.is_some_and(|n| !(1..=100).contains(&n))
        || i.timeout_ms.is_some_and(|n| !(1..=86_400_000).contains(&n))
    {
        return Err(error(Code::Invalid));
    }
    Ok(())
}

fn optional(o: &mut Value, k: &str, v: impl Into<Value>) {
    let v = v.into();
    if !v.is_null() {
        o[k] = v;
    }
}

pub(super) fn request(i: &ExecutionInput) -> Value {
    let mut row = json!({"prompt":i.prompt,"description":i.description});
    for (key, value) in [
        ("label", json!(i.label)),
        ("appendSystemPrompt", json!(i.append_system_prompt)),
        ("allowChildren", json!(i.allow_children)),
        ("notifyOnCompletion", json!(i.notify_on_completion)),
        ("model", json!(i.model)),
        ("thinking", json!(i.thinking)),
        ("maxTurns", json!(i.max_turns)),
        ("timeoutMs", json!(i.timeout_ms)),
        ("excludedTools", json!(i.excluded_tools)),
    ] {
        optional(&mut row, key, value);
    }
    row
}

pub(super) fn wire(item: &Execution) -> Value {
    let mut row = json!({"id":item.id});
    for (key, value) in [
        ("parent", json!(item.parent)),
        ("label", json!(item.label)),
        ("description", json!(item.description)),
        ("createdAt", json!(item.created_at)),
        ("completionPending", json!(item.completion_pending)),
        ("startedAt", json!(item.started_at)),
        ("completedAt", json!(item.completed_at)),
        ("model", json!(item.model)),
    ] {
        optional(&mut row, key, value);
    }
    if let Some(u) = &item.usage {
        row["usage"] = json!({"input":u.input,"output":u.output,"cacheRead":u.cache_read,"cacheWrite":u.cache_write,"cacheWrite1h":u.cache_write_1h,"cost":u.cost});
    }
    if let Some(session) = &item.session {
        row["session"] = json!({"id":session.id,"root":session.root});
        optional(&mut row["session"], "parent", json!(session.parent));
    }
    row["state"] = match item.state {
        ExecutionState::Queued => "queued",
        ExecutionState::Running => "running",
        ExecutionState::Completed => "completed",
        ExecutionState::Failed => "failed",
        ExecutionState::Cancelled => "cancelled",
    }
    .into();
    if let Some(r) = &item.result {
        row["result"] = json!({"text":r.text,"truncated":r.truncated});
        optional(&mut row["result"], "error", json!(r.error));
    }
    row
}

pub(super) fn result_text(message: &Value) -> String {
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["type"] == "text")
        .map(|part| text(&part["text"]))
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Default)]
struct Statistics {
    usage: [f64; 6],
    result: Option<String>,
}
impl Statistics {
    fn add(&mut self, entry: &Value, completed: Option<&str>) -> Option<()> {
        if entry["type"] != "message" || entry["message"]["role"] != "assistant" {
            return entry.is_object().then_some(());
        }
        let msg = &entry["message"];
        let u = &msg["usage"];
        for (total, value) in self.usage.iter_mut().zip([
            u["input"].as_f64()?,
            u["output"].as_f64()?,
            u["cacheRead"].as_f64()?,
            u["cacheWrite"].as_f64()?,
            u["cacheWrite1h"].as_f64().unwrap_or(0.0),
            u["cost"]["total"].as_f64()?,
        ]) {
            *total += value;
        }
        if msg["content"].as_array()?.iter().any(|part| {
            !part["type"].is_string() || part["type"] == "text" && !part["text"].is_string()
        }) {
            return None;
        }
        if completed.is_some_and(|when| text(&entry["timestamp"]) <= when) {
            self.result = Some(result_text(msg));
        }
        Some(())
    }
}
fn stats(registry: &Registry, row: &Value) -> Option<Statistics> {
    let id = text(&row["id"]);
    let e = &row["execution"];
    let completed = e["completedAt"]
        .as_str()
        .filter(|_| e["outcome"] == "completed");
    let mut stats = Statistics::default();
    if let Ok(entry) = registry.entry(id) {
        entry.engine.read_transcript(|t| {
            t.entries()
                .try_for_each(|entry| stats.add(entry, completed))
        })?;
        return Some(stats);
    }
    let path = registry
        .input
        .owner
        .assert_owns_path(Path::new(text(&row["piPath"])))
        .ok()?;
    const MAX: u64 = 64 * 1024 * 1024;
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX {
        return None;
    }
    let mut data = String::new();
    if f.take(MAX + 1).read_to_string(&mut data).ok()? as u64 > MAX {
        return None;
    }
    let mut lines = data.lines().filter(|s| !s.trim().is_empty());
    let header = felan_json::parse(lines.next()?).ok()?;
    if header["type"] != "session"
        || header["id"] != id
        || header["version"] != felan_session::CURRENT_SESSION_VERSION
    {
        return None;
    }
    for line in lines {
        stats.add(&felan_json::parse(line).ok()?, completed)?;
    }
    Some(stats)
}

fn prefix(s: &str, max: usize) -> &str {
    &s[..s.floor_char_boundary(max.min(s.len()))]
}

pub(super) fn view(registry: &Registry, row: &Value) -> Execution {
    let e = &row["execution"];
    let stat = stats(registry, row);
    let plain = stat.as_ref().and_then(|s| s.result.as_deref());
    let err = e
        .get("error")
        .map(|e| format!("{}: {}", text(&e["code"]), text(&e["message"])));
    let result = if plain.is_some() || err.is_some() {
        let text = plain.unwrap_or("");
        Some(ExecutionResult {
            text: prefix(text, 64 * 1024).into(),
            truncated: text.len() > 64 * 1024,
            error: err.map(|s| prefix(&s, 4096).into()),
        })
    } else {
        None
    };
    let string = |v: &Value| v.as_str().map(str::to_owned);
    Execution {
        id: text(&row["id"]).into(),
        parent: string(&row["parent"]),
        label: Some(e["request"]["label"].as_str().unwrap_or("session").into()),
        description: string(&e["request"]["description"]),
        created_at: string(&e["createdAt"]),
        started_at: string(&e["startedAt"]),
        completed_at: string(&e["completedAt"]),
        completion_pending: e["completionPending"].as_bool(),
        model: serde_json::from_value(row["model"].clone()).ok(),
        usage: stat.map(|s| {
            let [input, output, cache_read, cache_write, cache_write_1h, cost] = s.usage;
            ExecutionUsage {
                input,
                output,
                cache_read,
                cache_write,
                cache_write_1h,
                cost,
            }
        }),
        session: Some(SessionRef {
            id: text(&row["id"]).into(),
            root: text(&row["root"]).into(),
            parent: string(&row["parent"]),
        }),
        state: match e["outcome"].as_str() {
            Some("completed") => ExecutionState::Completed,
            Some("cancelled") => ExecutionState::Cancelled,
            Some(_) => ExecutionState::Failed,
            None if e.get("startedAt").is_some() => ExecutionState::Running,
            None => ExecutionState::Queued,
        },
        result,
    }
}

pub(super) fn page(
    session: &str,
    key: &[u8; 32],
    rows: Vec<Execution>,
    opts: PageOptions,
) -> SessionResult<Page<Execution>> {
    let invalid = || error(Code::Invalid);
    let limit = opts.limit.unwrap_or(256);
    if !(1..=256).contains(&limit) {
        return Err(invalid());
    }
    let docs: Vec<_> = rows
        .iter()
        .map(|r| felan_json::to_string(&wire(r)))
        .collect();
    let mut revision = Sha256::new();
    revision.update(b"[");
    for (i, doc) in docs.iter().enumerate() {
        if i > 0 {
            revision.update(b",");
        }
        revision.update(doc);
    }
    revision.update(b"]");
    let revision = hex::encode(revision.finalize());
    let sign = |body: &[u8]| {
        let mut h = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a 32-byte key");
        h.update(session.as_bytes());
        h.update(&[0]);
        h.update(body);
        h
    };
    let start = if let Some(cursor) = opts.cursor.as_deref().filter(|c| !c.is_empty()) {
        if cursor.len() > 1024 {
            return Err(invalid());
        }
        let (body, mac) = cursor.split_once('.').ok_or_else(invalid)?;
        let body = B64.decode(body).map_err(|_| invalid())?;
        let mac = B64.decode(mac).map_err(|_| invalid())?;
        sign(&body).verify_slice(&mac).map_err(|_| invalid())?;
        let raw = std::str::from_utf8(&body).map_err(|_| invalid())?;
        let cursor = felan_json::parse(raw).map_err(|_| invalid())?;
        if cursor["revision"] != revision {
            return Err(error(Code::Stale));
        }
        cursor["offset"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= rows.len())
            .ok_or_else(invalid)?
    } else {
        0
    };
    let mut bytes = 1024;
    let end = start
        + docs
            .iter()
            .skip(start)
            .take(limit as usize)
            .take_while(|doc| {
                bytes += doc.len() + 1;
                bytes <= 12 * 1024 * 1024
            })
            .count();
    if start == end && end < rows.len() {
        return Err(error(Code::Oversize));
    }
    let next_cursor = (end < rows.len()).then(|| {
        let body = felan_json::to_string(&json!({"revision":revision,"offset":end}));
        format!(
            "{}.{}",
            B64.encode(&body),
            B64.encode(sign(body.as_bytes()).finalize().into_bytes())
        )
    });
    Ok(Page {
        items: rows.into_iter().skip(start).take(end - start).collect(),
        next_cursor,
    })
}
