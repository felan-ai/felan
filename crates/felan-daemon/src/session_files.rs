mod render;
use crate::{Error, Result, ownership::DaemonOwnership, registry::Registry};
use felan_session::{SessionOptions, SystemSources, Transcript};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

fn invalid(s: impl ToString) -> Error {
    Error::new("invalid_request", s.to_string())
}
pub(crate) fn prepare_import(owner: &DaemonOwnership, path: &Path) -> Result<Vec<u8>> {
    owner.assert_current()?;
    let actual = owner.target().canonical(path)?;
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(actual)
        .map_err(invalid)?;
    if !f.metadata()?.is_file() {
        return Err(invalid("Import source is not a session transcript."));
    }
    let mut data = Vec::new();
    f.read_to_end(&mut data).map_err(invalid)?;
    let header = data
        .split(|b| *b == b'\n')
        .next()
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|s| felan_json::parse(s).ok());
    if !header.is_some_and(|h| h["type"] == "session") {
        return Err(invalid("Import source is not a session transcript."));
    }
    Ok(data)
}
struct TempFile {
    file: File,
    path: PathBuf,
}
impl TempFile {
    fn create(dir: &Path, kind: &str) -> Result<Self> {
        let path = dir.join(format!(".felan-{kind}-{}.tmp", uuid::Uuid::new_v4()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(&path)?;
        Ok(Self { file, path })
    }
    fn check(&self) -> Result<()> {
        let m = self.file.metadata()?;
        let n = self.path.symlink_metadata()?;
        if !m.is_file() || m.nlink() != 1 || (m.dev(), m.ino()) != (n.dev(), n.ino()) {
            return Err(Error::new("ownership_lost", "File identity changed."));
        }
        Ok(())
    }
}
impl Drop for TempFile {
    fn drop(&mut self) {
        if self.check().is_ok() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
pub(crate) fn import(
    owner: &DaemonOwnership,
    dir: &Path,
    cwd: &Path,
    data: &[u8],
) -> Result<Transcript> {
    let staging = felan_store::prepare_control_directory(owner, &dir.join(".felan-import"))?;
    let guard = felan_store::guard_owned_paths(owner, &[&staging, dir])?;
    let mut tmp = TempFile::create(&staging, "import")?;
    tmp.file.write_all(data)?;
    tmp.file.sync_all()?;
    tmp.check()?;
    guard()?;
    felan_store::sync_owned_directory(owner, &staging)?;
    if !data.iter().take(65536).any(|b| *b == b'\n') && data.len() >= 65536 {
        return Err(invalid("Session header exceeds the 64 KiB limit"));
    }
    let header = data
        .split(|b| *b == b'\n')
        .next()
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|s| felan_json::parse(s).ok())
        .unwrap_or_default();
    if !header["id"]
        .as_str()
        .is_some_and(|id| !id.is_empty() && id.len() <= 128)
        || !header["cwd"]
            .as_str()
            .is_some_and(|p| Path::new(p).is_absolute())
    {
        return Err(invalid("Invalid session header"));
    }
    let t = Transcript::fork_from(
        &tmp.path,
        cwd,
        dir,
        SessionOptions::default(),
        Box::new(SystemSources),
    )?;
    guard()?;
    drop(tmp);
    felan_store::sync_owned_directory(owner, &staging)?;
    Ok(t)
}
impl Registry {
    pub(crate) fn export_destination(&self, path: &str) -> Result<PathBuf> {
        let owner = &self.input.owner;
        owner.assert_current()?;
        if matches!(
            path.trim_end_matches('/').rsplit('/').next(),
            None | Some("" | "." | "..")
        ) {
            return Err(invalid("Export requires an explicit file name."));
        }
        let p = owner.target().canonical_leaf(Path::new(path))?;
        let resolved = owner.target().canonical(&p)?;
        if !p.parent().is_some_and(Path::is_dir) {
            return Err(invalid("Export directory does not exist."));
        }
        let s = self.input.store.lock().unwrap();
        let protected = |root: &Path| p.starts_with(root) || resolved.starts_with(root);
        if protected(s.directory())
            || protected(owner.target().runtime_directory())
            || s.session_metadatas()?
                .iter()
                .filter_map(|r| r["piPath"].as_str())
                .any(|path| protected(Path::new(path)))
        {
            return Err(Error::new(
                "forbidden",
                "Export cannot overwrite files managed by the session daemon.",
            ));
        }
        Ok(p)
    }
    pub(crate) fn publish_export(&self, id: &str, path: &Path, format: &str) -> Result<()> {
        let e = self.entry(id)?;
        let dir = path.parent().unwrap();
        let dir_pin = crate::target::PathIdentity::read(dir)?;
        let mut tmp = TempFile::create(dir, "export")?;
        let mut writer = BufWriter::new(&mut tmp.file);
        if format == "html" {
            render::html(&mut writer, &e.engine)?;
        } else {
            e.engine
                .read_transcript(|t| render::jsonl(&mut writer, t))?;
        }
        writer.flush()?;
        drop(writer);
        match fs::metadata(path) {
            Ok(m) => tmp
                .file
                .set_permissions(fs::Permissions::from_mode(m.mode() & 0o777))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        };
        tmp.file.sync_all()?;
        dir_pin.check()?;
        tmp.check()?;
        self.export_destination(path.to_str().unwrap())?;
        fs::rename(&tmp.path, path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support;
    use std::os::unix::fs::symlink;

    #[test]
    fn import_keeps_source_bytes_and_removes_staged_copy() -> Result<()> {
        let Some(f) = test_support::isolated(
            "session_files::tests::import_keeps_source_bytes_and_removes_staged_copy",
        ) else {
            return Ok(());
        };
        let owner = f.owner()?;
        let path = f.0.join("source.jsonl");
        let header = serde_json::json!({"type":"session","version":3,"id":"old","cwd":f.0});
        let bytes = format!("{}\n", felan_json::to_string(&header));
        fs::write(&path, &bytes)?;
        let copy = prepare_import(&owner, &path)?;
        let sessions = owner.target().agent_dir().join("sessions");
        let t = import(&owner, &sessions, &f.0, &copy)?;
        assert_ne!(t.session_id(), "old");
        let parent = Path::new(t.header().unwrap()["parentSession"].as_str().unwrap());
        assert_eq!(parent.parent().unwrap(), sessions.join(".felan-import"));
        assert!(!parent.exists());
        assert_eq!(fs::read(path)?, bytes.as_bytes());
        owner.release()
    }

    #[test]
    fn temp_cleanup_does_not_unlink_a_replacement() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let temp = TempFile::create(dir.path(), "export")?;
        fs::remove_file(&temp.path)?;
        let other = dir.path().join("other");
        fs::write(&other, b"kept")?;
        symlink(&other, &temp.path)?;
        let name = temp.path.clone();
        assert!(temp.check().is_err());
        drop(temp);
        assert!(name.is_symlink());
        assert_eq!(fs::read(name)?, b"kept");
        Ok(())
    }
}
