use super::{PROMPT_BYTES, error, text};
use crate::registry::Registry;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use felan_extension::services::{
    Execution, ExecutionInput, ExecutionResult, ExecutionState, ExecutionUsage, Page, PageOptions,
    SessionErrorCode as Code, SessionRef, SessionResult,
};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const MAX_TRANSCRIPT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RESULT_BYTES: usize = 64 * 1024;

#[cfg(test)]
#[path = "../../tests/executions/records.rs"]
mod tests;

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
    result: Option<(String, bool)>,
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
            let result = result_text(msg);
            let truncated = result.len() > MAX_RESULT_BYTES;
            self.result = Some((
                if truncated {
                    prefix(&result, MAX_RESULT_BYTES).to_owned()
                } else {
                    result
                },
                truncated,
            ));
        }
        Some(())
    }
}
#[derive(PartialEq, Eq)]
struct FileVersion {
    size: u64,
    modified: (i64, i64),
    identity: (u64, u64),
}
impl FileVersion {
    fn read(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        Self::from_metadata(&meta)
    }
    fn from_metadata(meta: &fs::Metadata) -> Option<Self> {
        (meta.is_file() && meta.len() <= MAX_TRANSCRIPT_BYTES).then(|| Self {
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            identity: (meta.dev(), meta.ino()),
        })
    }
}

struct Cached {
    path: PathBuf,
    version: FileVersion,
    outcome: Option<String>,
    completed: Option<String>,
    stats: Option<Arc<Statistics>>,
}

#[derive(Default)]
pub(super) struct Summaries {
    cache: Mutex<HashMap<String, Cached>>,
    #[cfg(test)]
    opens: std::sync::atomic::AtomicUsize,
}
impl Summaries {
    #[cfg(test)]
    pub(super) fn opens(&self) -> usize {
        self.opens.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn retained(&self, row: &Value, path: Option<PathBuf>) -> Option<Arc<Statistics>> {
        let id = text(&row["id"]);
        let e = &row["execution"];
        let outcome = e["outcome"].as_str();
        let completed = e["completedAt"].as_str();
        let mut cache = self.cache.lock().unwrap();
        let Some((path, version)) = path.and_then(|path| {
            let version = FileVersion::read(&path)?;
            Some((path, version))
        }) else {
            cache.remove(id);
            return None;
        };
        if let Some(hit) = cache.get(id)
            && hit.path == path
            && hit.version == version
            && hit.outcome.as_deref() == outcome
            && hit.completed.as_deref() == completed
        {
            return hit.stats.clone();
        }
        #[cfg(test)]
        self.opens
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stats = read_statistics(&path, &version, id, result_time(e)).map(Arc::new);
        cache.insert(
            id.to_owned(),
            Cached {
                path,
                version,
                outcome: outcome.map(str::to_owned),
                completed: completed.map(str::to_owned),
                stats: stats.clone(),
            },
        );
        stats
    }
}

fn result_time(execution: &Value) -> Option<&str> {
    execution["completedAt"]
        .as_str()
        .filter(|_| execution["outcome"] == "completed")
}

fn stats(registry: &Registry, row: &Value) -> Option<Arc<Statistics>> {
    let id = text(&row["id"]);
    if let Ok(entry) = registry.entry(id) {
        let mut stats = Statistics::default();
        let completed = result_time(&row["execution"]);
        entry.engine.read_transcript(|t| {
            t.entries()
                .try_for_each(|entry| stats.add(entry, completed))
        })?;
        return Some(Arc::new(stats));
    }
    let path = registry
        .input
        .owner
        .assert_owns_path(Path::new(text(&row["piPath"])))
        .ok();
    registry.executions.summaries.retained(row, path)
}

fn read_statistics(
    path: &Path,
    version: &FileVersion,
    id: &str,
    completed: Option<&str>,
) -> Option<Statistics> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if FileVersion::from_metadata(&f.metadata().ok()?).as_ref() != Some(version) {
        return None;
    }
    let mut data = String::new();
    if (&f)
        .take(MAX_TRANSCRIPT_BYTES + 1)
        .read_to_string(&mut data)
        .ok()? as u64
        > MAX_TRANSCRIPT_BYTES
        || FileVersion::from_metadata(&f.metadata().ok()?).as_ref() != Some(version)
    {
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
    let mut stats = Statistics::default();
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
    let plain = stat.as_ref().and_then(|s| s.result.as_ref());
    let err = e
        .get("error")
        .map(|e| format!("{}: {}", text(&e["code"]), text(&e["message"])));
    let result = if plain.is_some() || err.is_some() {
        Some(ExecutionResult {
            text: plain.map_or_else(String::new, |(text, _)| text.clone()),
            truncated: plain.is_some_and(|(_, truncated)| *truncated),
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
    descendants: bool,
    rows: &[Value],
    opts: PageOptions,
    mut view: impl FnMut(&Value) -> Execution,
) -> SessionResult<Page<Execution>> {
    let invalid = || error(Code::Invalid);
    let limit = opts.limit.unwrap_or(256);
    if !(1..=256).contains(&limit) {
        return Err(invalid());
    }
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
        if cursor["descendants"].as_bool() != Some(descendants) {
            return Err(invalid());
        }
        let after = cursor["after"].as_str().ok_or_else(invalid)?;
        rows.iter()
            .position(|row| row["id"] == after)
            .ok_or_else(|| error(Code::Stale))?
            + 1
    } else {
        0
    };
    let mut bytes = 1024;
    let mut items = Vec::new();
    for row in rows.iter().skip(start).take(limit as usize) {
        let item = view(row);
        bytes += felan_json::to_string(&wire(&item)).len() + 1;
        if bytes > 12 * 1024 * 1024 {
            break;
        }
        items.push(item);
    }
    let end = start + items.len();
    if items.is_empty() && end < rows.len() {
        return Err(error(Code::Oversize));
    }
    let next_cursor = (end < rows.len()).then(|| {
        let body =
            felan_json::to_string(&json!({"after":rows[end - 1]["id"],"descendants":descendants}));
        format!(
            "{}.{}",
            B64.encode(&body),
            B64.encode(sign(body.as_bytes()).finalize().into_bytes())
        )
    });
    Ok(Page { items, next_cursor })
}
