use crate::{Result, registry::Registry};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

impl Registry {
    pub(crate) fn legacy_rows(
        &self,
        registered: &[Value],
        session_dir: Option<&Path>,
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
        for dir in directories {
            let Ok(dir) = owner.assert_owns_path(&dir) else {
                continue;
            };
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for e in entries.flatten() {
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
                if h["type"] != "session"
                    || !matches!(h["version"].as_u64(), Some(1..=3))
                    || felan_session::assert_valid_session_id(id).is_err()
                    || id.len() > felan_protocol::limits::ID_BYTES
                    || !Path::new(cwd).is_absolute()
                {
                    continue;
                }
                let cwd = owner
                    .target()
                    .canonical_cwd(Path::new(cwd))
                    .unwrap_or_else(|_| cwd.into());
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
pub(super) fn summary(
    path: &Path,
    id: &str,
    uid: u32,
    read_title: bool,
) -> Option<(String, String)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    crate::native_ownership::assert_owned_file(&file.metadata().ok()?, uid).ok()?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    if reader.by_ref().take(65536).read_line(&mut line).ok()? == 65536 && !line.ends_with('\n') {
        return None;
    }
    let header = felan_json::parse(&line).ok()?;
    if header["type"] != "session" || header["id"] != id {
        return None;
    }
    let mut title = String::new();
    let mut preview = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        if !(read_title && line.contains("\"session_info\"")
            || preview.is_empty() && line.contains("\"user\""))
        {
            continue;
        }
        let Ok(e) = felan_json::parse(&line) else {
            continue;
        };
        if read_title && e["type"] == "session_info" {
            title = crate::commands::snippet(e["name"].as_str().unwrap_or(""));
        }
        if preview.is_empty() {
            preview = crate::commands::preview(std::iter::once(&e));
            if !read_title && !preview.is_empty() {
                break;
            }
        }
    }
    Some((title, preview))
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
