#[path = "legacy_summary_cache.rs"]
mod summary_cache;

use crate::{Result, registry::Registry};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
    time::UNIX_EPOCH,
};

use felan_runtime::CancellationToken;
use summary_cache::{Cache, file_version};

type SessionStore = Mutex<felan_store::ControlStore>;
type SummaryCaches = Vec<(Weak<SessionStore>, Arc<Mutex<Cache>>)>;
static CACHES: LazyLock<Mutex<SummaryCaches>> = LazyLock::new(Mutex::default);

impl Registry {
    fn legacy_cache(&self) -> Arc<Mutex<Cache>> {
        let store = Arc::downgrade(&self.input.store);
        let mut caches = CACHES.lock().unwrap();
        caches.retain(|(owner, _)| owner.strong_count() > 0);
        if let Some((_, cache)) = caches.iter().find(|(owner, _)| owner.ptr_eq(&store)) {
            return cache.clone();
        }
        let cache = Arc::new(Mutex::new(Cache::default()));
        caches.push((store, cache.clone()));
        cache
    }

    pub(crate) async fn warm_legacy(self: Arc<Self>, signal: CancellationToken) -> Result<()> {
        tokio::task::spawn_blocking(move || {
            if signal.is_cancelled() {
                return Ok(());
            }
            let registered = self.input.store.lock().unwrap().session_metadatas()?;
            for row in self.discover_legacy(&registered, None, Some(&signal), None)? {
                if signal.is_cancelled() {
                    return Ok(());
                }
                if let (Some(path), Some(id)) = (row["piPath"].as_str(), row["id"].as_str()) {
                    self.legacy_summary_with_signal(Path::new(path), id, Some(&signal));
                }
            }
            self.legacy_cache()
                .lock()
                .unwrap()
                .save(&self.input.owner, &signal);
            Ok(())
        })
        .await
        .map_err(|error| crate::Error::new("unavailable", error.to_string()))?
    }

    pub(crate) fn legacy_summary(&self, path: &Path, id: &str) -> Option<(String, String)> {
        self.legacy_summary_with_signal(path, id, None)
    }

    fn legacy_summary_with_signal(
        &self,
        path: &Path,
        id: &str,
        signal: Option<&CancellationToken>,
    ) -> Option<(String, String)> {
        let owner = &self.input.owner;
        let path = owner.assert_owns_path(path).ok()?;
        let metadata = path.symlink_metadata().ok()?;
        crate::native_ownership::assert_owned_file(&metadata, owner.target().uid()).ok()?;
        let version = file_version(&metadata);
        let cache = self.legacy_cache();
        if let Some(value) = cache.lock().unwrap().get(owner, &path, &version, id) {
            return Some(value);
        }
        let (seen_id, summary) =
            read_summary(open_transcript(&path, owner.target().uid())?, true, signal)?;
        if !signal.is_some_and(CancellationToken::is_cancelled)
            && path
                .metadata()
                .is_ok_and(|after| file_version(&after) == version)
        {
            cache
                .lock()
                .unwrap()
                .set(&path, &version, &seen_id, &summary);
        }
        (seen_id == id).then_some(summary)
    }

    pub(crate) fn legacy_rows(
        &self,
        registered: &[Value],
        session_dir: Option<&Path>,
    ) -> Result<Vec<Value>> {
        self.discover_legacy(registered, session_dir, None, None)
    }

    pub(crate) fn legacy_row(&self, id: &str, session_dir: Option<&Path>) -> Result<Option<Value>> {
        Ok(self
            .discover_legacy(&[], session_dir, None, Some(id))?
            .into_iter()
            .next())
    }

    fn discover_legacy(
        &self,
        registered: &[Value],
        session_dir: Option<&Path>,
        signal: Option<&CancellationToken>,
        wanted: Option<&str>,
    ) -> Result<Vec<Value>> {
        let owner = &self.input.owner;
        owner.assert_current()?;
        let agent = owner.target().agent_dir();
        let sessions = agent.join("sessions");
        let mut directories = Vec::new();
        if let Some(dir) = session_dir {
            directories.push(owner.assert_owns_path(dir)?);
        } else {
            directories.push(sessions.clone());
            if let Ok(entries) = fs::read_dir(owner.assert_owns_path(&sessions)?) {
                for e in entries.flatten() {
                    let name = e.file_name();
                    let name = name.to_string_lossy();
                    if name.len() > 4 && name.starts_with("--") && name.ends_with("--") {
                        directories.push(e.path());
                    }
                }
            }
            directories.extend(
                owner
                    .roots()
                    .into_iter()
                    .filter(|d| d != agent && d != &sessions),
            );
        }
        let mut paths: HashSet<PathBuf> = registered
            .iter()
            .filter_map(|r| r["piPath"].as_str().map(Into::into))
            .collect();
        let mut files = vec![];
        let mut working_directories = HashMap::new();
        for dir in directories {
            let Ok(dir) = owner.assert_owns_path(&dir) else {
                continue;
            };
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for e in entries.flatten() {
                if signal.is_some_and(CancellationToken::is_cancelled) {
                    return Ok(Vec::new());
                }
                let path = e.path();
                if path.extension().is_none_or(|ext| ext != "jsonl") {
                    continue;
                }
                let Ok(path) = owner.assert_owns_path(&path) else {
                    continue;
                };
                if !paths.insert(path.clone()) {
                    continue;
                }
                let Ok(f) = OpenOptions::new()
                    .read(true)
                    .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW)
                    .open(&path)
                else {
                    continue;
                };
                let Ok(meta) = f.metadata() else { continue };
                if crate::native_ownership::assert_owned_file(&meta, owner.target().uid()).is_err()
                {
                    continue;
                }
                let mut line = String::new();
                if BufReader::new(f).take(65536).read_line(&mut line).is_err()
                    || line.len() == 65536 && !line.ends_with('\n')
                {
                    continue;
                }
                let Ok(h) = felan_json::parse(&line) else {
                    continue;
                };
                let (Some(id), Some(cwd)) = (h["id"].as_str(), h["cwd"].as_str()) else {
                    continue;
                };
                if wanted.is_some_and(|wanted| wanted != id)
                    || h["type"] != "session"
                    || !matches!(h["version"].as_u64(), Some(1..=3))
                    || felan_session::assert_valid_session_id(id).is_err()
                    || id.len() > felan_protocol::limits::ID_BYTES
                    || !Path::new(cwd).is_absolute()
                {
                    continue;
                }
                if wanted.is_some()
                    && self
                        .input
                        .store
                        .lock()
                        .unwrap()
                        .has_session_transcript(&path)?
                {
                    continue;
                }
                let cwd = working_directories
                    .entry(cwd.to_owned())
                    .or_insert_with(|| {
                        owner
                            .target()
                            .canonical_cwd(Path::new(cwd))
                            .unwrap_or_else(|_| cwd.into())
                    })
                    .clone();
                let Ok(mtime) = meta
                    .modified()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).map_err(std::io::Error::other))
                else {
                    continue;
                };
                files.push((mtime, path, cwd, id.to_owned()));
            }
        }
        files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut ids: HashSet<_> = registered
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect();
        Ok(files.into_iter().filter(|(_, _, _, id)| ids.insert(id.clone())).map(|(at,path,cwd,id)| {
            json!({
                "id":id,"root":id,"cwd":cwd,"revision":0,"state":"open","residency":"evicted","title":"",
                "activityAt":at.as_millis() as u64,"run":{"state":"idle"},"policy":{"effective":"host-default","generation":0},
                "piPath":path,"legacy":true
            })
        }).collect())
    }
}
fn open_transcript(path: &Path, uid: u32) -> Option<fs::File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    crate::native_ownership::assert_owned_file(&file.metadata().ok()?, uid).ok()?;
    Some(file)
}

pub(super) fn summary(
    path: &Path,
    id: &str,
    uid: u32,
    read_title: bool,
) -> Option<(String, String)> {
    let (seen_id, summary) = read_summary(open_transcript(path, uid)?, read_title, None)?;
    (seen_id == id).then_some(summary)
}

fn read_summary(
    file: fs::File,
    read_title: bool,
    signal: Option<&CancellationToken>,
) -> Option<(String, (String, String))> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    if reader
        .by_ref()
        .take(65536)
        .read_until(b'\n', &mut line)
        .ok()?
        == 65536
        && !line.ends_with(b"\n")
    {
        return None;
    }
    let header = felan_json::parse(&String::from_utf8_lossy(&line)).ok()?;
    let id = header["id"].as_str()?;
    if header["type"] != "session" {
        return None;
    }
    let mut title = String::new();
    let mut first_message = None;
    while read_line(&mut reader, &mut line, signal)? {
        let line = String::from_utf8_lossy(&line);
        if !(read_title && line.contains("\"session_info\"")
            || first_message.is_none() && line.contains("\"user\""))
        {
            continue;
        }
        let Ok(e) = felan_json::parse(&line) else {
            continue;
        };
        if read_title && e["type"] == "session_info" {
            title = crate::commands::snippet(e["name"].as_str().unwrap_or(""));
        } else if first_message.is_none()
            && e["type"] == "message"
            && e["message"]["role"] == "user"
        {
            let content = &e["message"]["content"];
            let text = content.as_str().map(str::to_owned).or_else(|| {
                Some(
                    content
                        .as_array()?
                        .iter()
                        .map(|part| {
                            part["text"]
                                .as_str()
                                .filter(|_| part["type"] == "text")
                                .unwrap_or("")
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                )
            });
            if let Some(text) = text.filter(|text| !text.trim_matches(js_space).is_empty()) {
                first_message = Some(crate::commands::snippet(&text));
                if !read_title {
                    break;
                }
            }
        }
    }
    Some((id.into(), (title, first_message.unwrap_or_default())))
}

fn read_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
    signal: Option<&CancellationToken>,
) -> Option<bool> {
    line.clear();
    loop {
        if signal.is_some_and(CancellationToken::is_cancelled) {
            return None;
        }
        let buffer = reader.fill_buf().ok()?;
        if buffer.is_empty() {
            return Some(!line.is_empty());
        }
        let end = buffer.iter().position(|&b| b == b'\n');
        let length = end.map_or(buffer.len(), |i| i + 1);
        line.extend_from_slice(&buffer[..length]);
        reader.consume(length);
        if end.is_some() {
            return Some(true);
        }
    }
}

fn js_space(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reads_the_latest_title_but_keeps_the_first_user_preview() {
        use std::io::Write;
        let mut f = tempfile::NamedTempFile::new().unwrap();
        for row in [
            json!({"type":"session","id":"legacy"}),
            json!({"type":"session_info","name":"Old name"}),
            json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"First"},{"type":"text","text":"prompt"}]}}),
            json!({"type":"message","message":{"role":"user","content":"Next prompt"}}),
            json!({"type":"session_info","name":"New\nname"}),
        ] {
            writeln!(f, "{}", felan_json::to_string(&row)).unwrap();
        }
        let uid = crate::native_ownership::account_uid().unwrap();
        assert_eq!(
            summary(f.path(), "legacy", uid, true),
            Some(("New name".into(), "First prompt".into()))
        );
        assert_eq!(summary(f.path(), "other", uid, true), None);
    }
}
