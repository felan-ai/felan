use crate::{
    FileEntry,
    context::content_text,
    js_trim,
    source::{iso, millis},
    text,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    cmp::Reverse,
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

pub(crate) fn normalize(path: &Path) -> io::Result<PathBuf> {
    if let Some(s) = path.to_str() {
        if s == "~" || s.starts_with("~/") || cfg!(windows) && s.starts_with("~\\") {
            if let Some(home) = env::home_dir() {
                return Ok(if s == "~" { home } else { home.join(&s[2..]) });
            }
        } else if s.starts_with("file://") {
            return url::Url::parse(s)
                .map_err(io::Error::other)?
                .to_file_path()
                .map_err(|_| io::Error::other("Invalid file URL path"));
        }
        #[cfg(windows)]
        if !s.contains('\\') && s.starts_with('/') && !s.starts_with("//") {
            let rest = s
                .strip_prefix("/mnt/")
                .or_else(|| s.strip_prefix("/cygdrive/"))
                .unwrap_or(&s[1..]);
            let (drive, tail) = rest.split_once('/').unwrap_or((rest, ""));
            if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() {
                return Ok(format!(
                    "{}:\\{}",
                    drive.to_ascii_uppercase(),
                    tail.replace('/', "\\")
                )
                .into());
            }
        }
    }
    Ok(path.to_owned())
}

pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if result.file_name().is_some() => {
                result.pop();
            }
            Component::ParentDir if path.has_root() => {}
            _ => result.push(component),
        }
    }
    if result.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        result
    }
}

pub(crate) fn resolve(path: &Path) -> io::Result<PathBuf> {
    let normalized = normalize(path)?;
    let path = if normalized.as_os_str().is_empty() {
        env::current_dir()?
    } else {
        std::path::absolute(normalized)?
    };
    Ok(lexical(&path))
}

fn matches_cwd(header_cwd: &str, cwd: &Path) -> bool {
    if header_cwd.is_empty() {
        return false;
    }
    let (Ok(a), Ok(b)) = (resolve(Path::new(header_cwd)), resolve(cwd)) else {
        return false;
    };
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

pub(crate) fn default_session_dir_path(cwd: &Path, agent_dir: &Path) -> io::Result<PathBuf> {
    let cwd = resolve(cwd)?;
    let s = cwd.to_string_lossy();
    let safe = s
        .strip_prefix(['/', '\\'])
        .unwrap_or(&s)
        .replace(['/', '\\', ':'], "-");
    Ok(resolve(agent_dir)?
        .join("sessions")
        .join(format!("--{safe}--")))
}

pub fn default_session_dir(cwd: &Path, agent_dir: &Path) -> io::Result<PathBuf> {
    let dir = default_session_dir_path(cwd, agent_dir)?;
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.),
        _ => true,
    }
}
fn parse_line(bytes: &[u8]) -> Option<Value> {
    felan_json::parse(&String::from_utf8_lossy(bytes))
        .ok()
        .filter(truthy)
}

pub fn parse_session_entries(content: &str) -> Vec<FileEntry> {
    js_trim(content)
        .split('\n')
        .filter_map(|s| felan_json::parse(s).ok())
        .collect()
}

fn scan(reader: impl BufRead, mut visit: impl FnMut(Value) -> bool) -> io::Result<bool> {
    let mut reader = reader;
    let mut buf = Vec::new();
    let mut pending = false;
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        pending = !buf.ends_with(b"\n");
        if let Some(v) = parse_line(&buf)
            && !visit(v)
        {
            break;
        }
    }
    Ok(pending)
}

pub fn load_entries_from_file(path: &Path) -> io::Result<Vec<FileEntry>> {
    let path = normalize(path)?;
    let file = match File::open(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut entries = Vec::new();
    let pending = scan(BufReader::new(file), |v| {
        entries.push(v);
        true
    })?;
    if entries
        .first()
        .is_none_or(|v| v["type"] != "session" || !v["id"].is_string())
    {
        return Ok(Vec::new());
    }
    if pending {
        OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(b"\n")?;
    }
    Ok(entries)
}

const HEADER_LIMIT: u64 = 1024 * 1024;
fn discover_header(path: &Path) -> Option<Value> {
    let mut limited = BufReader::new(File::open(path).ok()?.take(HEADER_LIMIT + 1));
    let mut buf = Vec::new();
    let mut scanned = 0;
    loop {
        buf.clear();
        let len = limited.read_until(b'\n', &mut buf).ok()?;
        scanned += len as u64;
        if len == 0 || scanned > HEADER_LIMIT {
            return None;
        }
        if let Some(v) = parse_line(&buf) {
            return (v["type"] == "session" && v["id"].is_string()).then_some(v);
        }
    }
}

fn paths(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(normalize(dir)?)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().ends_with(".jsonl") {
            files.push(lexical(&entry.path()));
        }
    }
    files.sort();
    Ok(files)
}

pub fn find_by_id(dir: &Path, id: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    paths(dir).ok()?.into_iter().find(|p| {
        discover_header(p)
            .is_some_and(|h| h["id"] == id && cwd.is_none_or(|c| matches_cwd(text(&h, "cwd"), c)))
    })
}

pub fn find_most_recent_session(dir: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
    let mut files = paths(dir)
        .ok()?
        .into_iter()
        .map(|p| {
            let t = fs::metadata(&p)?.modified()?;
            Ok((p, t))
        })
        .collect::<io::Result<Vec<_>>>()
        .ok()?;
    files.sort_by_key(|(_, t)| Reverse(*t));
    files.into_iter().find_map(|(p, _)| {
        discover_header(&p)
            .filter(|h| cwd.is_none_or(|c| matches_cwd(text(h, "cwd"), c)))
            .map(|_| p)
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub path: PathBuf,
    pub id: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_path: Option<String>,
    pub created: Option<String>,
    pub modified: String,
    pub message_count: usize,
    pub first_message: String,
    pub all_messages_text: String,
}
fn info(path: PathBuf) -> Option<SessionInfo> {
    let file = File::open(&path).ok()?;
    let mtime = file.metadata().ok()?.modified().ok()?;
    let mut header = None;
    let mut name = None;
    let mut count = 0;
    let mut first = String::new();
    let mut messages = Vec::new();
    let mut activity = 0;
    let mut valid = true;
    scan(BufReader::new(file), |v| {
        if header.is_none() {
            valid = v["type"] == "session";
            header = Some(v);
            return valid;
        }
        match text(&v, "type") {
            "session_info" => {
                name = v["name"]
                    .as_str()
                    .map(js_trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            "message" => {
                count += 1;
                let m = &v["message"];
                if !m.is_object() {
                    valid = false;
                    return false;
                }
                if matches!(text(m, "role"), "user" | "assistant") && m.get("content").is_some() {
                    if let Some(t) = m["timestamp"]
                        .as_f64()
                        .map(|n| n as i64)
                        .or_else(|| millis(text(&v, "timestamp")))
                    {
                        activity = activity.max(t);
                    }
                    let Some(s) = content_text(&m["content"], " ") else {
                        valid = false;
                        return false;
                    };
                    if !s.is_empty() {
                        if first.is_empty() && m["role"] == "user" {
                            first = s.clone();
                        }
                        messages.push(s);
                    }
                }
            }
            _ => {}
        };
        true
    })
    .ok()?;
    if !valid {
        return None;
    }
    let h = header?;
    let created = millis(text(&h, "timestamp"));
    let modified = if activity > 0 {
        activity
    } else {
        created.unwrap_or_else(|| match mtime.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_millis() as i64,
            Err(e) => -(e.duration().as_millis() as i64),
        })
    };
    Some(SessionInfo {
        path,
        id: text(&h, "id").into(),
        cwd: text(&h, "cwd").into(),
        name,
        parent_session_path: h["parentSession"].as_str().map(str::to_owned),
        created: created.and_then(|t| iso(t).ok()),
        modified: iso(modified).ok()?,
        message_count: count,
        first_message: if first.is_empty() {
            "(no messages)".into()
        } else {
            first
        },
        all_messages_text: messages.join(" "),
    })
}

pub fn list_sessions(dir: &Path, cwd: Option<&Path>) -> Vec<SessionInfo> {
    let mut sessions: Vec<_> = paths(dir)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter_map(info)
        .filter(|s| cwd.is_none_or(|c| matches_cwd(&s.cwd, c)))
        .collect();
    sessions.sort_by_cached_key(|s| Reverse(millis(&s.modified)));
    sessions
}

/// Scan the per-project directories below the supplied sessions directory.
pub fn list_all_sessions(sessions_dir: &Path) -> Vec<SessionInfo> {
    let Ok(dirs) = fs::read_dir(sessions_dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for dir in dirs.flatten() {
        if let Ok(ty) = dir.file_type()
            && (ty.is_dir() || ty.is_symlink())
            && let Ok(project) = paths(&dir.path())
        {
            files.extend(project.into_iter().map(|p| {
                let time = fs::metadata(&p).and_then(|s| s.modified()).ok();
                (p, time)
            }));
        }
    }
    files.sort_by(|(a, ta), (b, tb)| tb.cmp(ta).then_with(|| b.file_name().cmp(&a.file_name())));
    let mut sessions: Vec<_> = files.into_iter().filter_map(|(p, _)| info(p)).collect();
    sessions.sort_by_cached_key(|s| Reverse(millis(&s.modified)));
    sessions
}
