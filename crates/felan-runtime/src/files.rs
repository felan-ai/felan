use crate::*;
use nix::{
    errno::Errno,
    libc,
    sys::{
        stat::{UtimensatFlags, utimensat},
        time::{TimeSpec, TimeValLike},
    },
};
use regex::Regex;
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, VecDeque},
    ffi::OsString,
    fs::{self as stdfs, Metadata, Permissions},
    io::{ErrorKind, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering as AtomicOrdering},
    time::UNIX_EPOCH,
};
use tokio::{
    fs::{self, OpenOptions},
    io::{AsyncReadExt, AsyncWriteExt},
};

pub(crate) trait FileResult<T> {
    fn at(self, operation: &str, path: &Path) -> Result<T>;
}
impl<T> FileResult<T> for std::io::Result<T> {
    fn at(self, operation: &str, path: &Path) -> Result<T> {
        self.map_err(|e| {
            let Some(n) = e.raw_os_error() else {
                return Error::Io(e);
            };
            let errno = Errno::from_raw(n);
            let description = match errno {
                Errno::EEXIST => "file already exists".into(),
                Errno::EISDIR => "illegal operation on a directory".into(),
                Errno::ENOTDIR => "not a directory".into(),
                Errno::ENOTEMPTY => "directory not empty".into(),
                Errno::EXDEV => "cross-device link not permitted".into(),
                Errno::ENOSPC => "no space left on device".into(),
                Errno::ELOOP => "too many symbolic links encountered".into(),
                _ => errno.desc().to_ascii_lowercase(),
            };
            let code = format!("{errno:?}");
            let mut message = format!("{code}: {description}, {operation}");
            if !path.as_os_str().is_empty() {
                message.push_str(&format!(" '{}'", path.display()));
            }
            Error::System { code, message }
        })
    }
}
pub(crate) const MAX_SAFE: u64 = 9_007_199_254_740_991;
pub(crate) fn bound(name: &str, value: Option<usize>) -> Result<()> {
    if value.is_some_and(|n| n as u64 > MAX_SAFE) {
        return Err(Error::message(format!(
            "{name} must be a non-negative safe integer"
        )));
    }
    Ok(())
}
pub(crate) fn absolute(base: &Path, path: &Path, message: &str) -> Result<PathBuf> {
    if path.as_os_str().as_bytes().contains(&0) {
        return Err(Error::message(message));
    }
    let mut result = PathBuf::new();
    for c in base.join(path).components() {
        match c {
            Component::CurDir => (),
            Component::ParentDir => {
                result.pop();
            }
            c => result.push(c.as_os_str()),
        }
    }
    Ok(result)
}
pub(crate) fn resolve(base: &Path, path: &Path) -> Result<PathBuf> {
    absolute(base, path, "Paths cannot contain NUL bytes")
}
fn assert_contained(
    root: &Path,
    path: &Path,
    allow_root: bool,
    excluded: Option<&Path>,
) -> Result<()> {
    if !path.starts_with(root) {
        return Err(Error::message(format!(
            "Path escapes runtime root: {}",
            path.display()
        )));
    }
    if !allow_root && path == root {
        return Err(Error::message("The runtime root cannot be removed"));
    }
    if excluded.is_some_and(|p| path.starts_with(p)) {
        return Err(Error::message(format!(
            "Path is inside agent storage: {}",
            path.display()
        )));
    }
    Ok(())
}
fn segments(root: &Path, path: &Path) -> impl Iterator<Item = OsString> {
    path.components()
        .skip(root.components().count())
        .map(|c| c.as_os_str().to_owned())
}
pub(crate) async fn contained(
    root: &Path,
    path: &Path,
    allow_root: bool,
    excluded: Option<&Path>,
) -> Result<PathBuf> {
    contained_paths(root, path, allow_root, excluded)
        .await
        .map(|(path, _)| path)
}
async fn contained_paths(
    root: &Path,
    path: &Path,
    allow_root: bool,
    excluded: Option<&Path>,
) -> Result<(PathBuf, PathBuf)> {
    let normalized;
    let root = if root.is_absolute() {
        root
    } else {
        normalized = resolve(&std::env::current_dir()?, root)?;
        &normalized
    };
    let path = resolve(root, path)?;
    assert_contained(root, &path, allow_root, excluded)?;
    let real = fs::canonicalize(root).await.at("realpath", root)?;
    let excluded = match excluded {
        Some(p) => Some(fs::canonicalize(p).await.at("realpath", p)?),
        None => None,
    };
    let mut current = real.clone();
    let mut links = 0;
    let mut rest: VecDeque<_> = segments(root, &path).collect();
    while let Some(segment) = rest.pop_front() {
        let candidate = current.join(segment);
        match fs::symlink_metadata(&candidate).await {
            Ok(m) if m.is_symlink() => {
                links += 1;
                if links > 40 {
                    return Err(Error::message(format!(
                        "Too many symbolic links: {}",
                        candidate.display()
                    )));
                }
                let target = resolve(
                    &current,
                    &fs::read_link(&candidate).await.at("readlink", &candidate)?,
                )?;
                assert_contained(&real, &target, allow_root, excluded.as_deref())?;
                rest = segments(&real, &target).chain(rest).collect();
                current = real.clone();
            }
            Ok(_) => current = candidate,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                current = candidate;
                current.extend(rest);
                break;
            }
            Err(e) => return Err(e).at("lstat", &candidate),
        }
    }
    assert_contained(&real, &current, allow_root, excluded.as_deref())?;
    Ok((path, current))
}
pub(crate) async fn read(path: &Path, opt: &FileReadOptions) -> Result<Vec<u8>> {
    bound("maxBytes", opt.max_bytes)?;
    let mut file = fs::File::open(path).await.at("open", path)?;
    let mut out = Vec::new();
    if let Some(max) = opt.max_bytes {
        file.take(max as u64 + 1)
            .read_to_end(&mut out)
            .await
            .at("read", Path::new(""))?;
        if out.len() > max {
            return Err(Error::message(format!(
                "File exceeds maximum size of {max} bytes"
            )));
        }
    } else {
        file.read_to_end(&mut out).await.at("read", Path::new(""))?;
    }
    Ok(out)
}
pub(crate) async fn mkdir(path: &Path, recursive: bool) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(recursive)
        .create(path)
        .await
        .at("mkdir", path)
}
pub(crate) async fn remove(path: &Path, recursive: bool) -> Result<()> {
    if fs::symlink_metadata(path).await.at("lstat", path)?.is_dir() {
        if !recursive {
            return Err(Error::System {
                code: "ERR_FS_EISDIR".into(),
                message: format!(
                    "Path is a directory: rm returned EISDIR (is a directory) {}",
                    path.display()
                ),
            });
        }
        fs::remove_dir_all(path).await.at("rm", path)?
    } else {
        fs::remove_file(path).await.at("unlink", path)?
    }
    Ok(())
}
const NO_FOLLOW: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK;
pub(crate) async fn write(path: &Path, content: &[u8], opt: &FileWriteOptions) -> Result<()> {
    let protected = opt.no_follow || opt.read_only;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create(true)
        .create_new(opt.exclusive)
        .truncate(!protected);
    if protected {
        options
            .custom_flags(NO_FOLLOW)
            .mode(if opt.read_only { 0o400 } else { 0o600 });
    }
    let mut f = options.open(path).await.at("open", path)?;
    if protected {
        if !f.metadata().await?.is_file() {
            return Err(Error::message("Expected a regular file"));
        }
        f.set_len(0).await?;
    }
    f.write_all(content).await?;
    Ok(f.flush().await?)
}

struct TemporaryFile(PathBuf);
impl TemporaryFile {
    fn create(target: &Path, prefix: &str, mode: u32) -> Result<(Self, stdfs::File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = target.parent().unwrap_or(target);
        loop {
            let id = NEXT.fetch_add(1, AtomicOrdering::Relaxed);
            let path = parent.join(format!("{prefix}.{}.{id}.tmp", std::process::id()));
            if path == target {
                continue;
            }
            match stdfs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&path)
            {
                Ok(file) => return Ok((Self(path), file)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e).at("open", &path),
            }
        }
    }
}
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = stdfs::remove_file(&self.0);
        }
    }
}

pub(crate) async fn replace(root: &Path, path: &Path, content: &[u8], prefix: &str) -> Result<()> {
    if prefix.contains(['/', '\0'])
        || !matches!(
            Path::new(prefix).components().next(),
            Some(Component::Normal(_))
        )
    {
        return Err(Error::message("Temporary file prefix must be a filename"));
    }
    let (_, target) = contained_paths(root, path, true, None).await?;
    let content = content.to_vec();
    let prefix = prefix.to_owned();
    tokio::task::spawn_blocking(move || {
        let permissions = match stdfs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_file() || metadata.is_dir() => {
                let existing = stdfs::OpenOptions::new()
                    .write(true)
                    .custom_flags(NO_FOLLOW)
                    .open(&target)
                    .at("open", &target)?;
                let metadata = existing.metadata().at("fstat", &target)?;
                if !metadata.is_file() {
                    return Err(Error::message("Expected a regular file"));
                }
                metadata.permissions()
            }
            Ok(_) => return Err(Error::message("Expected a regular file")),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                // An empty probe gets the normal creation mode without changing the process umask.
                let (probe, file) = TemporaryFile::create(&target, &prefix, 0o666)?;
                file.metadata().at("fstat", &probe.0)?.permissions()
            }
            Err(e) => return Err(e).at("lstat", &target),
        };
        let (mut temporary, mut file) = TemporaryFile::create(&target, &prefix, 0o600)?;
        file.write_all(&content).at("write", &temporary.0)?;
        file.set_permissions(permissions)
            .at("chmod", &temporary.0)?;
        stdfs::rename(&temporary.0, &target).at("rename", &target)?;
        temporary.0.clear();
        Ok(())
    })
    .await
    .map_err(|error| Error::message(error.to_string()))?
}
fn utf16_chars(s: &str) -> String {
    s.encode_utf16()
        .map(|u| {
            char::from_u32(if (0xd800..=0xdfff).contains(&u) {
                0x10000 + u as u32
            } else {
                u as u32
            })
            .unwrap_or('\u{fffd}')
        })
        .collect()
}
fn glob(p: &str) -> Result<Regex> {
    let pat = utf16_chars(p);
    let mut c = pat.chars().peekable();
    let mut re = String::from("(?s)\\A");
    while let Some(ch) = c.next() {
        match ch {
            '*' if c.next_if_eq(&'*').is_some() => {
                if c.next_if_eq(&'/').is_some() {
                    re.push_str("(?:.*/)?")
                } else {
                    re.push_str(".*")
                }
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            _ => re.push_str(&regex::escape(&ch.to_string())),
        }
    }
    re.push_str("\\z");
    Regex::new(&re).map_err(|e| Error::message(e.to_string()))
}
#[derive(Eq, PartialEq)]
struct Entry(PathBuf);
impl Ord for Entry {
    fn cmp(&self, b: &Self) -> Ordering {
        self.0
            .to_string_lossy()
            .encode_utf16()
            .cmp(b.0.to_string_lossy().encode_utf16())
    }
}
impl PartialOrd for Entry {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}
struct Listing<'a> {
    opt: &'a ListFilesOptions,
    matcher: Option<Regex>,
    ignore: Vec<Regex>,
    found: BinaryHeap<Entry>,
    depth: usize,
    limit: usize,
}
impl Listing<'_> {
    async fn visit(&mut self, root: &Path, relative: &Path, depth: usize) -> Result<()> {
        let dir = if relative.as_os_str().is_empty() {
            root.to_owned()
        } else {
            root.join(relative)
        };
        if !relative.as_os_str().is_empty() && !fs::symlink_metadata(&dir).await?.is_dir() {
            return Ok(());
        }
        let mut entries = fs::read_dir(&dir).await.at("opendir", &dir)?;
        while let Some(e) = entries.next_entry().await? {
            check_signal(self.opt)?;
            let t = e.file_type().await?;
            if !(t.is_dir() || t.is_file() || self.opt.include_other) {
                continue;
            }
            let path = relative.join(e.file_name());
            let name = utf16_chars(&path.to_string_lossy().replace('\\', "/"));
            if self
                .ignore
                .iter()
                .any(|r| r.is_match(&name) || t.is_dir() && r.is_match(&format!("{name}/")))
            {
                continue;
            }
            if (!t.is_dir() || self.opt.include_directories)
                && self.matcher.as_ref().is_none_or(|r| r.is_match(&name))
            {
                let entry = Entry(path.clone());
                if self.found.len() < self.limit {
                    self.found.push(entry)
                } else if let Some(mut worst) = self.found.peek_mut()
                    && entry < *worst
                {
                    *worst = entry
                }
            }
            if t.is_dir() && self.opt.recursive && depth < self.depth {
                Box::pin(self.visit(root, &path, depth + 1)).await?;
            }
        }
        Ok(())
    }
}
fn check_signal(opt: &ListFilesOptions) -> Result<()> {
    if opt
        .signal
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        return Err(Error::message("Operation aborted"));
    }
    Ok(())
}
pub(crate) async fn list(root: &Path, opt: &ListFilesOptions) -> Result<Vec<PathBuf>> {
    check_signal(opt)?;
    bound("maxDepth", opt.max_depth)?;
    bound("limit", opt.limit)?;
    let depth = opt
        .max_depth
        .unwrap_or(if opt.recursive { usize::MAX } else { 1 });
    let limit = opt.limit.unwrap_or(usize::MAX);
    if depth == 0 || limit == 0 {
        drop(fs::read_dir(root).await.at("opendir", root)?);
        return Ok(vec![]);
    }
    let mut l = Listing {
        opt,
        depth,
        limit,
        matcher: opt.pattern.as_deref().map(glob).transpose()?,
        ignore: opt.ignore.iter().map(|p| glob(p)).collect::<Result<_>>()?,
        found: BinaryHeap::new(),
    };
    l.visit(root, Path::new(""), 1).await?;
    Ok(l.found.into_sorted_vec().into_iter().map(|e| e.0).collect())
}
fn info(m: &Metadata) -> RuntimeFileInfo {
    let birth = m
        .created()
        .ok()
        .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |t| {
            t.as_secs() as f64 * 1000.0 + t.subsec_nanos() as f64 / 1e6
        });
    RuntimeFileInfo {
        kind: if m.is_file() {
            FileKind::File
        } else if m.is_dir() {
            FileKind::Directory
        } else if m.is_symlink() {
            FileKind::Symlink
        } else {
            FileKind::Other
        },
        identity: format!(
            "{}:{}:{}",
            felan_json::number_to_string(m.dev() as f64),
            felan_json::number_to_string(m.ino() as f64),
            felan_json::number_to_string(birth)
        ),
        size: m.len(),
        modified_at: m.mtime() as f64 * 1000.0 + m.mtime_nsec() as f64 / 1e6,
    }
}
#[async_trait::async_trait]
impl RuntimeFiles for HostAgentRuntime {
    async fn inspect(&self, p: &Path) -> Result<RuntimeFileInfo> {
        let p = self.file_path(p, true).await?;
        Ok(info(&fs::symlink_metadata(&p).await.at("lstat", &p)?))
    }
    async fn canonical_path(&self, p: &Path) -> Result<PathBuf> {
        let p = self.file_path(p, true).await?;
        fs::canonicalize(&p).await.at("realpath", &p)
    }
    async fn move_file(&self, s: &Path, t: &Path) -> Result<()> {
        let s = self.file_path(s, false).await?;
        let t = self.file_path(t, false).await?;
        fs::rename(&s, &t)
            .await
            .at("rename", &s)
            .map_err(|e| match e {
                Error::System { code, message } => Error::System {
                    code,
                    message: format!("{message} -> '{}'", t.display()),
                },
                e => e,
            })
    }
    async fn remove_empty_directory(&self, p: &Path) -> Result<()> {
        let p = self.file_path(p, false).await?;
        fs::remove_dir(&p).await.at("rmdir", &p)
    }
    async fn touch(&self, p: &Path, modified_at: f64) -> Result<()> {
        let p = self.file_path(p, true).await?;
        let ts = TimeSpec::microseconds((modified_at * 1000.0) as i64);
        utimensat(
            nix::fcntl::AT_FDCWD,
            &p,
            &ts,
            &ts,
            UtimensatFlags::FollowSymlink,
        )
        .map_err(|e| Error::Io(e.into()))
    }
    async fn ensure_private_directory(&self, p: &Path, recursive: bool) -> Result<()> {
        let p = self.file_path(p, true).await?;
        fs::DirBuilder::new()
            .recursive(recursive)
            .mode(0o700)
            .create(&p)
            .await
            .at("mkdir", &p)?;
        if !fs::symlink_metadata(&p).await?.is_dir() {
            return Err(Error::message("Expected a private directory"));
        }
        Ok(fs::set_permissions(p, Permissions::from_mode(0o700)).await?)
    }
    async fn snapshot(&self, p: &Path, max: usize) -> Result<RuntimeFileSnapshot> {
        if max as u64 > MAX_SAFE {
            return Err(Error::message("Invalid snapshot byte limit"));
        }
        let p = self.file_path(p, true).await?;
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(NO_FOLLOW)
            .open(&p)
            .await
            .at("open", &p)?;
        let before = info(&f.metadata().await?);
        if before.kind != FileKind::File {
            return Err(Error::message("Expected a regular file"));
        }
        let n = before.size.min(max as u64);
        let mut content = Vec::new();
        f.take(n).read_to_end(&mut content).await?;
        if info(&fs::symlink_metadata(&p).await?) != before || content.len() as u64 != n {
            return Err(Error::message(FILE_CHANGED_WHILE_READING));
        }
        Ok(RuntimeFileSnapshot {
            truncated: before.size > max as u64,
            content,
            info: before,
        })
    }
    async fn append(
        &self,
        p: &Path,
        content: &[u8],
        expected: Option<&RuntimeFileInfo>,
    ) -> Result<()> {
        let p = self.file_path(p, true).await?;
        let mut f = OpenOptions::new()
            .append(true)
            .create(expected.is_none())
            .custom_flags(NO_FOLLOW)
            .mode(0o600)
            .open(&p)
            .await
            .at("open", &p)?;
        let now = info(&f.metadata().await?);
        if now.kind != FileKind::File
            || expected.is_some_and(|i| {
                i.identity != now.identity || i.modified_at != now.modified_at || i.size != now.size
            })
        {
            return Err(Error::message("File changed before append"));
        }
        f.write_all(content).await?;
        Ok(f.flush().await?)
    }
}
#[async_trait::async_trait]
impl AgentRuntimePrivateRuntime for HostAgentRuntime {
    async fn ensure_directory(&self, namespace: &str) -> Result<PathBuf> {
        let n = namespace.as_bytes();
        if n.is_empty()
            || n.len() > 128
            || !n[0].is_ascii_alphanumeric()
            || !n
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return Err(Error::message(
                "Private runtime namespace must be a simple name",
            ));
        }
        let tmp = Path::new("/tmp");
        let st = fs::symlink_metadata(fs::canonicalize(tmp).await?).await?;
        if !st.is_dir() || st.uid() != 0 || st.mode() & 0o1777 != 0o1777 {
            return Err(Error::message(
                "POSIX temporary directory is not a trusted sticky directory",
            ));
        }
        let p = tmp.join(namespace);
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&p).await
            && e.raw_os_error() != Some(Errno::EEXIST as i32)
        {
            return Err(e.into());
        }
        let st = fs::symlink_metadata(&p).await?;
        if !st.is_dir() {
            return Err(Error::message(format!(
                "Private runtime path is not a directory: {}",
                p.display()
            )));
        }
        if st.uid() != nix::unistd::getuid().as_raw() || st.mode() & 0o7777 != 0o700 {
            return Err(Error::message(format!(
                "Private runtime directory has unsafe ownership or mode: {}",
                p.display()
            )));
        }
        Ok(p)
    }
}
