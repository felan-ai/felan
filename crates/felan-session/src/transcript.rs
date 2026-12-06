use crate::{
    files::{default_session_dir_path, lexical, normalize, resolve},
    source::{generate_id, iso, millis},
    *,
};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default)]
pub struct SessionOptions {
    pub id: Option<String>,
    pub parent_session: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTreeNode {
    pub entry: SessionEntry,
    pub children: Vec<Self>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_timestamp: Option<String>,
}
impl Drop for SessionTreeNode {
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.children);
        while let Some(mut node) = pending.pop() {
            pending.append(&mut node.children);
        }
    }
}

pub fn assert_valid_session_id(id: &str) -> io::Result<()> {
    let bytes = id.as_bytes();
    if bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        Ok(())
    } else {
        Err(io::Error::other(
            "Session id must be non-empty, contain only alphanumeric characters, '-', '_', and '.', and start and end with an alphanumeric character",
        ))
    }
}

pub fn migrate_session_entries(entries: &mut [FileEntry], sources: &mut dyn Sources) -> bool {
    let version = entries
        .iter()
        .find(|e| e["type"] == "session")
        .and_then(|e| e["version"].as_f64())
        .unwrap_or(1.0);
    if version >= f64::from(CURRENT_SESSION_VERSION) {
        return false;
    }
    if version < 2.0 {
        let mut prev = None;
        for i in 0..entries.len() {
            if entries[i]["type"] == "session" {
                entries[i]["version"] = json!(2);
                continue;
            }
            if !entries[i].is_object() {
                continue;
            }
            // Pi's v1 migration never inserts the generated IDs into its collision set.
            let id = generate_id(sources, |_| false);
            entries[i]["id"] = json!(id);
            entries[i]["parentId"] = json!(prev);
            prev = Some(id);
            if entries[i]["type"] == "compaction"
                && let Some(n) = entries[i]["firstKeptEntryIndex"].as_f64()
            {
                if n >= 0.0
                    && n.fract() == 0.0
                    && let Some(target) = entries.get(n as usize).filter(|e| e["type"] != "session")
                {
                    let value = target.get("id").cloned();
                    if let Some(value) = value {
                        entries[i]["firstKeptEntryId"] = value;
                    } else if let Some(obj) = entries[i].as_object_mut() {
                        obj.shift_remove("firstKeptEntryId");
                    }
                }
                if let Some(obj) = entries[i].as_object_mut() {
                    obj.shift_remove("firstKeptEntryIndex");
                }
            }
        }
    }
    for e in entries {
        if e["type"] == "session" {
            e["version"] = json!(3);
        } else if e["type"] == "message" && e["message"]["role"] == "hookMessage" {
            e["message"]["role"] = json!("custom");
        }
    }
    true
}

pub struct Transcript {
    cwd: PathBuf,
    dir: PathBuf,
    file: Option<PathBuf>,
    persist: bool,
    flushed: bool,
    file_entries: Vec<Arc<FileEntry>>,
    entries: Arc<Vec<Arc<SessionEntry>>>,
    by_id: IndexMap<String, usize>,
    labels: IndexMap<String, (String, Option<String>)>,
    leaf: Option<String>,
    pub(crate) sources: Box<dyn Sources>,
}

fn file_name(header: &Value) -> String {
    format!(
        "{}_{}.jsonl",
        text(header, "timestamp").replace([':', '.'], "-"),
        text(header, "id")
    )
}

fn same_directory(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

impl Transcript {
    fn empty(cwd: &Path, dir: &Path, persist: bool, sources: Box<dyn Sources>) -> io::Result<Self> {
        let dir = normalize(dir)?;
        Ok(Self {
            cwd: resolve(cwd)?,
            dir,
            file: None,
            persist,
            flushed: false,
            file_entries: vec![],
            entries: Arc::default(),
            by_id: IndexMap::new(),
            labels: IndexMap::new(),
            leaf: None,
            sources,
        })
    }
    pub fn create(cwd: &Path, dir: &Path) -> io::Result<Self> {
        Self::create_with(cwd, dir, SessionOptions::default(), Box::new(SystemSources))
    }
    pub fn create_with(
        cwd: &Path,
        dir: &Path,
        options: SessionOptions,
        sources: Box<dyn Sources>,
    ) -> io::Result<Self> {
        let mut m = Self::empty(cwd, dir, true, sources)?;
        m.new_session(options)?;
        Ok(m)
    }
    pub fn in_memory(cwd: &Path) -> io::Result<Self> {
        Self::in_memory_with(
            cwd,
            SessionOptions::default(),
            vec![],
            Box::new(SystemSources),
        )
    }
    pub fn in_memory_with(
        cwd: &Path,
        options: SessionOptions,
        entries: Vec<FileEntry>,
        sources: Box<dyn Sources>,
    ) -> io::Result<Self> {
        let mut m = Self::empty(cwd, Path::new(""), false, sources)?;
        m.load(entries, options)?;
        Ok(m)
    }
    pub fn open(path: &Path, agent_dir: &Path) -> io::Result<Self> {
        Self::open_with(path, None, None, agent_dir, Box::new(SystemSources))
    }
    pub fn open_with(
        path: &Path,
        dir: Option<&Path>,
        cwd: Option<&Path>,
        agent_dir: &Path,
        sources: Box<dyn Sources>,
    ) -> io::Result<Self> {
        let path = resolve(path)?;
        let entries = load_entries_from_file(&path)?;
        let cwd = cwd
            .or_else(|| entries.first()?.get("cwd")?.as_str().map(Path::new))
            .unwrap_or(Path::new("."));
        let default = default_session_dir_path(cwd, agent_dir)?;
        let dir = match dir.filter(|dir| !dir.as_os_str().is_empty()) {
            Some(dir) if !same_directory(&resolve(dir)?, &default) => dir,
            _ => &default,
        };
        let mut m = Self::empty(cwd, dir, true, sources)?;
        m.set_file(path, entries)?;
        Ok(m)
    }
    pub fn continue_recent(cwd: &Path, dir: &Path) -> io::Result<Self> {
        let Some(path) = find_most_recent_session(dir, Some(cwd)) else {
            return Self::create(cwd, dir);
        };
        let mut m = Self::empty(cwd, dir, true, Box::new(SystemSources))?;
        m.set_session_file(&path)?;
        Ok(m)
    }
    pub fn set_session_file(&mut self, path: &Path) -> io::Result<()> {
        let p = resolve(path)?;
        let entries = load_entries_from_file(&p)?;
        self.set_file(p, entries)
    }
    fn set_file(&mut self, path: PathBuf, entries: Vec<FileEntry>) -> io::Result<()> {
        let exists = path.try_exists()?;
        self.file = Some(path.clone());
        if entries.is_empty() {
            if exists && fs::metadata(&path)?.len() > 0 {
                return Err(io::Error::other(format!(
                    "Session file is not a valid pi session: {}",
                    path.display()
                )));
            }
            self.new_session(SessionOptions::default())?;
            self.file = Some(path);
            if exists {
                self.rewrite_file()?;
                self.flushed = true;
            }
        } else {
            self.load(entries, SessionOptions::default())?;
            self.flushed = true;
        }
        Ok(())
    }
    fn make_header(&mut self, options: SessionOptions) -> io::Result<Value> {
        let id = match options.id {
            Some(id) => id,
            None => self.sources.session_id()?,
        };
        assert_valid_session_id(&id)?;
        let mut h = json!({"type":"session","version":CURRENT_SESSION_VERSION,"id":id,"timestamp":iso(self.sources.now_ms())?,"cwd":self.cwd});
        if let Some(p) = options.parent_session {
            h["parentSession"] = json!(p);
        }
        Ok(h)
    }
    pub fn new_session(&mut self, options: SessionOptions) -> io::Result<Option<&Path>> {
        let h = self.make_header(options)?;
        self.file = self.persist.then(|| lexical(&self.dir.join(file_name(&h))));
        self.file_entries = vec![Arc::new(h)];
        self.entries = Arc::default();
        self.by_id.clear();
        self.labels.clear();
        self.leaf = None;
        self.flushed = false;
        Ok(self.file.as_deref())
    }
    fn load(&mut self, mut entries: Vec<FileEntry>, options: SessionOptions) -> io::Result<()> {
        if entries.iter().any(|e| e["type"] == "session") {
            let changed = migrate_session_entries(&mut entries, self.sources.as_mut());
            self.file_entries = entries.into_iter().map(Arc::new).collect();
            if changed {
                self.rewrite_file()?;
            }
        } else {
            self.new_session(options)?;
            self.file_entries.extend(entries.into_iter().map(Arc::new));
        }
        self.reindex();
        Ok(())
    }
    fn reindex(&mut self) {
        self.by_id.clear();
        self.labels.clear();
        self.leaf = None;
        let mut entries = Vec::with_capacity(self.file_entries.len().saturating_sub(1));
        for (i, e) in self
            .file_entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e["type"] != "session")
        {
            entries.push(e.clone());
            let id = text(e, "id");
            self.by_id.insert(id.into(), i);
            self.leaf = Some(id.into());
            if e["type"] == "label" {
                Self::apply_label(&mut self.labels, e);
            }
        }
        self.entries = Arc::new(entries);
    }
    fn apply_label(labels: &mut IndexMap<String, (String, Option<String>)>, e: &Value) {
        let target = text(e, "targetId");
        if let Some(l) = e["label"].as_str().filter(|s| !s.is_empty()) {
            labels.insert(
                target.into(),
                (l.into(), e["timestamp"].as_str().map(str::to_owned)),
            );
        } else {
            labels.shift_remove(target);
        }
    }
    pub fn write_to(&self, mut writer: impl Write) -> io::Result<()> {
        for e in &self.file_entries {
            writeln!(writer, "{}", felan_json::to_string(e))?;
        }
        writer.flush()
    }
    fn create_parent(path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        Ok(())
    }
    fn rewrite_file(&self) -> io::Result<()> {
        if self.persist
            && let Some(p) = &self.file
        {
            Self::create_parent(p)?;
            self.write_to(BufWriter::new(File::create(p)?))?;
        }
        Ok(())
    }
    fn has_conversation(&self) -> bool {
        self.file_entries.iter().any(|e| {
            e["type"] == "message" && matches!(text(&e["message"], "role"), "assistant" | "user")
        })
    }
    fn persist_last(&mut self) -> io::Result<()> {
        if !self.persist {
            return Ok(());
        }
        let Some(p) = &self.file else { return Ok(()) };
        if self.flushed {
            if let Some(e) = self.file_entries.last() {
                let bytes = format!("{}\n", felan_json::to_string(e));
                OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(p)?
                    .write_all(bytes.as_bytes())?;
            }
        } else if self.has_conversation() {
            Self::create_parent(p)?;
            self.write_to(BufWriter::new(File::create_new(p)?))?;
            self.flushed = true;
        }
        Ok(())
    }
    pub(crate) fn append_entry(&mut self, mut e: Value) -> io::Result<String> {
        felan_json::order_keys(&mut e);
        let id = text(&e, "id").to_owned();
        self.file_entries.push(Arc::new(e));
        if let Err(err) = self.persist_last() {
            self.file_entries.pop();
            return Err(err);
        }
        let i = self.file_entries.len() - 1;
        let e = &self.file_entries[i];
        if e["type"] != "session" {
            Arc::make_mut(&mut self.entries).push(e.clone());
        }
        self.by_id.insert(id.clone(), i);
        self.leaf = Some(id.clone());
        if e["type"] == "label" {
            Self::apply_label(&mut self.labels, e);
        }
        Ok(id)
    }
    pub(crate) fn next_id(&mut self) -> String {
        generate_id(self.sources.as_mut(), |id| self.by_id.contains_key(id))
    }
    pub fn is_persisted(&self) -> bool {
        self.persist
    }
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }
    pub fn uses_default_session_dir(&self, agent_dir: &Path) -> io::Result<bool> {
        let a = resolve(&self.dir)?;
        let b = default_session_dir_path(&self.cwd, agent_dir)?;
        Ok(same_directory(&a, &b))
    }
    pub fn session_dir(&self) -> &Path {
        &self.dir
    }
    pub fn session_file(&self) -> Option<&Path> {
        self.file.as_deref()
    }
    pub fn session_id(&self) -> &str {
        self.header().map(|h| text(h, "id")).unwrap_or("")
    }
    pub fn header(&self) -> Option<&Value> {
        self.file_entries
            .iter()
            .map(Arc::as_ref)
            .find(|e| e["type"] == "session")
    }
    pub fn file_entries(&self) -> &[Arc<FileEntry>] {
        &self.file_entries
    }
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &SessionEntry> {
        self.entries.iter().map(Arc::as_ref)
    }
    pub fn shared_entries(&self) -> Arc<Vec<Arc<SessionEntry>>> {
        self.entries.clone()
    }
    pub fn entry_count(&self) -> usize {
        self.by_id.len()
    }
    pub fn entry(&self, id: &str) -> Option<&SessionEntry> {
        self.by_id.get(id).map(|i| self.file_entries[*i].as_ref())
    }
    pub fn leaf_id(&self) -> Option<&str> {
        self.leaf.as_deref()
    }
    pub fn leaf_entry(&self) -> Option<&SessionEntry> {
        self.leaf_id().and_then(|id| self.entry(id))
    }
    pub fn children(&self, parent_id: &str) -> Vec<&SessionEntry> {
        self.by_id
            .values()
            .map(|i| self.file_entries[*i].as_ref())
            .filter(|e| e["parentId"] == parent_id)
            .collect()
    }
    pub fn label(&self, id: &str) -> Option<&str> {
        self.labels.get(id).map(|(s, _)| s.as_str())
    }
    pub fn session_name(&self) -> Option<&str> {
        self.entries()
            .rfind(|e| e["type"] == "session_info")
            .and_then(|e| e["name"].as_str())
            .map(js_trim)
            .filter(|s| !s.is_empty())
    }
    pub fn get_branch(&self, from_id: Option<&str>) -> Vec<&SessionEntry> {
        walk(
            from_id.or(self.leaf_id()).and_then(|id| self.entry(id)),
            |id| self.entry(id),
        )
    }
    pub fn build_context_entries(&self) -> Vec<&SessionEntry> {
        context_path(&self.get_branch(None))
    }
    pub fn build_session_projection(&self) -> SessionProjection {
        project_path(&self.get_branch(None))
    }
    pub fn build_session_context(&self) -> SessionContext {
        crate::context::project_context(&self.get_branch(None))
    }
    pub(crate) fn require_entry(&self, id: &str) -> io::Result<&SessionEntry> {
        self.entry(id)
            .ok_or_else(|| io::Error::other(format!("Entry {id} not found")))
    }
    pub fn branch(&mut self, id: &str) -> io::Result<()> {
        self.require_entry(id)?;
        self.leaf = Some(id.into());
        Ok(())
    }
    pub fn reset_leaf(&mut self) {
        self.leaf = None;
    }
    pub fn get_tree(&self) -> Vec<SessionTreeNode> {
        let mut roots = Vec::new();
        let mut children = vec![Vec::new(); self.file_entries.len()];
        for (i, e) in self
            .file_entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e["type"] != "session")
        {
            if let Some(&j) = e["parentId"].as_str().and_then(|p| self.by_id.get(p))
                && i != j
            {
                children[j].push(i);
            } else {
                roots.push(i);
            }
        }
        let mut order = Vec::new();
        let mut stack = roots.clone();
        while let Some(i) = stack.pop() {
            order.push(i);
            let child = &mut children[i];
            if child.len() > 1 {
                let stamp = |i: &usize| millis(text(&self.file_entries[*i], "timestamp"));
                // An invalid timestamp is unordered in Pi. Keep its position without giving the sorter a non-transitive comparator.
                for run in child.split_mut(|i| stamp(i).is_none()) {
                    run.sort_by_cached_key(stamp);
                }
            }
            stack.extend(child.iter().copied());
        }
        let mut nodes: Vec<_> = (0..children.len()).map(|_| None).collect();
        for i in order.into_iter().rev() {
            let entry = &self.file_entries[i];
            let label = self.labels.get(text(entry, "id"));
            nodes[i] = Some(SessionTreeNode {
                entry: entry.as_ref().clone(),
                children: children[i]
                    .iter()
                    .filter_map(|&j| nodes[j].take())
                    .collect(),
                label: label.map(|l| l.0.clone()),
                label_timestamp: label.and_then(|l| l.1.clone()),
            });
        }
        roots.into_iter().filter_map(|i| nodes[i].take()).collect()
    }
    pub fn create_branched_session(&mut self, leaf_id: &str) -> io::Result<Option<&Path>> {
        self.require_entry(leaf_id)?;
        let mut kept = Vec::new();
        let mut parent = Value::Null;
        let mut pending = Vec::new();
        let mut replacements = HashMap::new();
        for e in self.get_branch(Some(leaf_id)) {
            let id = text(e, "id");
            if e["type"] == "label" {
                pending.push(id);
                continue;
            }
            for label in pending.drain(..) {
                replacements.insert(label, id);
            }
            let replacement = (e["type"] == "compaction" && e["firstKeptEntryId"] != id)
                .then(|| replacements.get(text(e, "firstKeptEntryId")))
                .flatten();
            let entry = if e.get("parentId") == Some(&parent) && replacement.is_none() {
                self.file_entries[self.by_id[id]].clone()
            } else {
                let mut e = e.clone();
                e["parentId"] = parent;
                if let Some(target) = replacement {
                    e["firstKeptEntryId"] = json!(target);
                }
                Arc::new(e)
            };
            parent = json!(id);
            kept.push(entry);
        }
        let header = self.make_header(SessionOptions {
            id: None,
            parent_session: self
                .file
                .as_ref()
                .filter(|_| self.persist)
                .map(|p| p.to_string_lossy().into_owned()),
        })?;
        let mut ids: HashSet<_> = kept.iter().map(|e| text(e, "id").to_owned()).collect();
        let labels: Vec<_> = self
            .labels
            .iter()
            .filter(|(k, _)| ids.contains(*k))
            .collect();
        for (target, (label, timestamp)) in labels {
            let id = generate_id(self.sources.as_mut(), |id| ids.contains(id));
            ids.insert(id.clone());
            let mut e = json!({"type":"label","id":id,"parentId":parent});
            if let Some(t) = timestamp {
                e["timestamp"] = json!(t);
            }
            e["targetId"] = json!(target);
            e["label"] = json!(label);
            kept.push(Arc::new(e));
            parent = json!(id);
        }
        self.file = self
            .persist
            .then(|| lexical(&self.dir.join(file_name(&header))));
        self.file_entries = vec![Arc::new(header)];
        self.file_entries.extend(kept);
        self.reindex();
        self.flushed = false;
        if self.persist && self.has_conversation() {
            self.rewrite_file()?;
            self.flushed = true;
        }
        Ok(self.file.as_deref())
    }
    pub fn fork_from(
        source: &Path,
        cwd: &Path,
        dir: &Path,
        options: SessionOptions,
        sources: Box<dyn Sources>,
    ) -> io::Result<Self> {
        let source = resolve(source)?;
        let entries = load_entries_from_file(&source)?;
        Self::fork_loaded(&source, entries, cwd, dir, options, sources)
    }
    fn fork_loaded(
        source: &Path,
        entries: Vec<FileEntry>,
        cwd: &Path,
        dir: &Path,
        options: SessionOptions,
        sources: Box<dyn Sources>,
    ) -> io::Result<Self> {
        if entries.is_empty() {
            return Err(io::Error::other(format!(
                "Cannot fork: source session file is empty or invalid: {}",
                source.display()
            )));
        }
        let mut m = Self::create_with(
            cwd,
            dir,
            SessionOptions {
                id: options.id,
                parent_session: Some(source.to_string_lossy().into_owned()),
            },
            sources,
        )?;
        m.file_entries.extend(
            entries
                .into_iter()
                .filter(|e| e["type"] != "session")
                .map(Arc::new),
        );
        let file = m.file.as_ref().expect("persisted session has a path");
        Self::create_parent(file)?;
        m.write_to(BufWriter::new(File::create_new(file)?))?;
        m.file = m.file.as_deref().map(resolve).transpose()?;
        m.reindex();
        m.flushed = true;
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_entries_keep_their_contents_across_appends() -> io::Result<()> {
        let scratch = tempfile::tempdir()?;
        let mut transcript = Transcript::in_memory(scratch.path())?;
        let first = transcript.append_thinking_level_change("off")?;
        let before = transcript.shared_entries();
        let second = transcript.append_thinking_level_change("low")?;
        let after = transcript.shared_entries();
        assert_eq!(before.len(), 1);
        assert_eq!(after.len(), 2);
        assert_eq!(before[0]["id"], first);
        assert_eq!(after[1]["parentId"], first);
        assert_eq!(after[1]["id"], second);
        assert!(Arc::ptr_eq(&before[0], &after[0]));
        Ok(())
    }

    #[test]
    fn replay_cross_project_fork_bytes() {
        struct Header(Value);
        impl Sources for Header {
            fn now_ms(&mut self) -> i64 {
                millis(text(&self.0, "timestamp")).unwrap()
            }
            fn session_id(&mut self) -> io::Result<String> {
                Ok(text(&self.0, "id").into())
            }
            fn entry_uuid(&mut self) -> String {
                panic!("full-history fork allocated a new entry ID")
            }
        }
        let script =
            felan_json::parse(include_str!("../tests/fixtures/cross-project.json")).unwrap();
        let source = Path::new(text(&script, "source"));
        let cwd = Path::new(text(&script, "cwd"));
        let scratch = tempfile::tempdir().unwrap();
        // Pi stores the absolute source name in the header. Replay that name without touching the old temporary directory.
        let m = Transcript::fork_loaded(
            source,
            parse_session_entries(include_str!("../tests/fixtures/main.jsonl")),
            cwd,
            scratch.path(),
            SessionOptions::default(),
            Box::new(Header(script.clone())),
        )
        .unwrap();
        assert_eq!(
            fs::read(m.session_file().unwrap()).unwrap(),
            include_bytes!("../tests/fixtures/cross.jsonl")
        );
    }
}
